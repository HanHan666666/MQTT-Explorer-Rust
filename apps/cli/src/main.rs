mod mcp;

use agent_api::{Code, Decode, Error, Format, Mode, Request, Response, ipc};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const USAGE: &str = "mqtt-explorer-cli [--data-dir PATH] <command> [--json]\n\n\
    context | connections | mcp\n\
    topics --connection UUID [--prefix PATH] [--after PATH] [--limit N]\n\
    search QUERY --connection UUID [--after PATH] [--limit N]\n\
    history TOPIC --connection UUID [--since 10m|RFC3339] [--until RFC3339] [--cursor CURSOR] [--limit N] [--max-bytes N] [--decode auto|original|gzip|zstd|lz4|lz4-block]\n\
    message UUID [--decode CODEC] [--save-to PATH]\n\
    export TOPIC --connection UUID --format jsonl|csv --out PATH [--decode CODEC]\n\
    focus TOPIC --connection UUID [--window UUID]\n\
    watch FILTER --connection UUID [--count N] [--timeout 15s]\n\
    publish TOPIC --connection UUID --payload TEXT [--qos 0|1|2] [--retain]\n\
    clear-retained TOPIC --connection UUID\n\
    connect UUID | disconnect UUID\n";

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "--help" | "-h") {
        print!("{USAGE}");
        return std::process::ExitCode::SUCCESS;
    }
    if matches!(args[0].as_str(), "--version" | "-V") {
        println!("mqtt-explorer-cli {}", env!("CARGO_PKG_VERSION"));
        return std::process::ExitCode::SUCCESS;
    }
    let result = async {
        let dir = directory(&mut args)?;
        if matches!(args.as_slice(), [command] if command == "mcp") {
            mcp::run(dir)
                .await
                .map_err(|_| Error::new(Code::Io, "MCP stdio failed."))?;
            return Ok(None);
        }
        let request = parse(args)?;
        Ok::<_, Error>(Some(dispatch(&dir, request).await))
    }
    .await;
    let response = match result {
        Ok(Some(response)) => response,
        Ok(None) => return std::process::ExitCode::SUCCESS,
        Err(error) => Response::new(Mode::Offline, Err(error)),
    };
    let error = response.error.is_some();
    let printed = serde_json::to_writer(std::io::stdout().lock(), &response).is_ok();
    if printed {
        println!();
    }
    if error || !printed {
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}

fn directory(args: &mut Vec<String>) -> Result<PathBuf, Error> {
    if args.first().is_some_and(|arg| arg == "--data-dir") {
        if args.len() < 2 {
            return Err(Error::invalid("--data-dir requires a path."));
        }
        let dir = PathBuf::from(args.remove(1));
        args.remove(0);
        Ok(dir)
    } else if let Some(dir) = std::env::var_os("MQTT_EXPLORER_DATA_DIR") {
        Ok(dir.into())
    } else {
        app_core::CoreHandle::default_directory().map_err(app_core::agent::error)
    }
}

pub(crate) async fn dispatch(dir: &Path, request: Request) -> Response {
    let online = match ipc::desktop_running(dir) {
        Ok(value) => value,
        Err(_) => {
            return Response::new(
                Mode::Offline,
                Err(Error::new(
                    Code::Io,
                    "Cannot inspect the desktop instance lock.",
                )),
            );
        }
    };
    let mode = if online { Mode::Online } else { Mode::Offline };
    if let Err(error) = request.validate() {
        return Response::new(mode, Err(error));
    }
    if online {
        ipc::call(dir, &request)
            .await
            .unwrap_or_else(|error| Response::new(mode, Err(error)))
    } else {
        let dir = dir.to_owned();
        let result =
            tokio::task::spawn_blocking(move || app_core::agent::offline_read(&dir, request))
                .await
                .unwrap_or_else(|_| Err(Error::new(Code::Internal, "Offline query stopped.")));
        Response::new(mode, result)
    }
}

pub(crate) fn output_path(path: &str) -> Result<String, Error> {
    std::path::absolute(path)
        .ok()
        .and_then(|path| path.into_os_string().into_string().ok())
        .ok_or_else(|| Error::invalid("Use an absolute, UTF-8 output path."))
}

fn parse(args: Vec<String>) -> Result<Request, Error> {
    let mut args = args.into_iter();
    let command = args
        .next()
        .ok_or_else(|| Error::invalid("Specify a command. See --help."))?;
    let mut positional = None;
    let mut options = BTreeMap::new();
    while let Some(arg) = args.next() {
        if let Some(option) = arg.strip_prefix("--") {
            if option == "json" {
                continue;
            }
            let value = if option == "retain" {
                "true".into()
            } else {
                args.next()
                    .ok_or_else(|| Error::invalid(format!("--{option} requires a value.")))?
            };
            if options.insert(option.to_owned(), value).is_some() {
                return Err(Error::invalid(format!("Repeated --{option}.")));
            }
        } else if positional.replace(arg).is_some() {
            return Err(Error::invalid("Unexpected positional argument."));
        }
    }
    let mut value = json!({"command": command});
    let needs_connection = matches!(
        command.as_str(),
        "topics"
            | "search"
            | "history"
            | "export"
            | "focus"
            | "watch"
            | "publish"
            | "clear-retained"
    );
    if needs_connection {
        value["connection"] = json!(required(&mut options, "connection")?);
    }
    let positional_key = match command.as_str() {
        "context" | "connections" | "topics" => None,
        "search" => Some("query"),
        "message" => Some("message_id"),
        "watch" => Some("filter"),
        "connect" | "disconnect" => Some("connection"),
        "history" | "export" | "focus" | "publish" | "clear-retained" => Some("topic"),
        _ => return Err(Error::invalid("Unknown command. See --help.")),
    };
    if let Some(key) = positional_key {
        value[key] = json!(positional.ok_or_else(|| Error::invalid(format!("Expected {key}.")))?);
    } else if positional.is_some() {
        return Err(Error::invalid("Unexpected positional argument."));
    }
    match command.as_str() {
        "topics" | "search" => {
            value["limit"] = number(
                &mut options,
                "limit",
                if command == "topics" { 100 } else { 50 },
            )?;
            value["after"] = json!(options.remove("after"));
            if command == "topics" {
                value["prefix"] = json!(options.remove("prefix"));
            }
        }
        "history" => {
            value["limit"] = number(&mut options, "limit", 20)?;
            value["max_bytes"] = number(&mut options, "max-bytes", 4096)?;
            value["cursor"] = json!(options.remove("cursor"));
            value["since_ns"] = json!(
                options
                    .remove("since")
                    .map(|value| timestamp_arg(&value, true))
                    .transpose()?
            );
            value["until_ns"] = json!(
                options
                    .remove("until")
                    .map(|value| timestamp_arg(&value, false))
                    .transpose()?
            );
        }
        "message" => {
            value["save_to"] = json!(
                options
                    .remove("save-to")
                    .as_deref()
                    .map(output_path)
                    .transpose()?
            )
        }
        "export" => {
            let format = match required(&mut options, "format")?.as_str() {
                "jsonl" => Format::Jsonl,
                "csv" => Format::Csv,
                _ => return Err(Error::invalid("Use --format jsonl or csv.")),
            };
            value["format"] = json!(format);
            value["out"] = json!(output_path(&required(&mut options, "out")?)?);
        }
        "focus" => value["window"] = json!(options.remove("window")),
        "watch" => {
            value["count"] = number(&mut options, "count", 5)?;
            value["timeout_ms"] = json!(
                duration(&options.remove("timeout").unwrap_or_else(|| "15s".into()))?.as_millis()
                    as u64
            );
        }
        "publish" => {
            value["payload"] = json!(required(&mut options, "payload")?);
            value["qos"] = number(&mut options, "qos", 0)?;
            value["retain"] = json!(options.remove("retain").is_some());
        }
        _ => {}
    }
    if matches!(command.as_str(), "history" | "message" | "export") {
        let decode = match options.remove("decode").as_deref() {
            None | Some("auto") => Decode::Auto,
            Some("original") => Decode::Original,
            Some("gzip") => Decode::Gzip,
            Some("zstd") => Decode::Zstd,
            Some("lz4") => Decode::Lz4,
            Some("lz4-block") => Decode::Lz4Block,
            _ => return Err(Error::invalid("Unknown decode mode.")),
        };
        value["decode"] = json!(decode);
    }
    if let Some(option) = options.keys().next() {
        return Err(Error::invalid(format!(
            "Unknown option --{option} for {command}."
        )));
    }
    serde_json::from_value(value).map_err(|error| Error::invalid(error.to_string()))
}

fn required(options: &mut BTreeMap<String, String>, key: &str) -> Result<String, Error> {
    options
        .remove(key)
        .ok_or_else(|| Error::invalid(format!("--{key} is required.")))
}

fn number(options: &mut BTreeMap<String, String>, key: &str, default: u64) -> Result<Value, Error> {
    let value = options
        .remove(key)
        .map(|value| {
            value
                .parse::<u64>()
                .map_err(|_| Error::invalid(format!("--{key} requires a nonnegative integer.")))
        })
        .transpose()?
        .unwrap_or(default);
    Ok(json!(value))
}

fn duration(value: &str) -> Result<Duration, Error> {
    let invalid = || Error::invalid("Use a duration like 500ms, 15s, 10m, or 1h.");
    let (number, multiplier) = [
        ("ms", 1),
        ("s", 1000),
        ("m", 60_000),
        ("h", 3_600_000),
        ("d", 86_400_000),
    ]
    .into_iter()
    .find_map(|(unit, multiplier)| value.strip_suffix(unit).map(|number| (number, multiplier)))
    .ok_or_else(invalid)?;
    number
        .parse::<u64>()
        .ok()
        .and_then(|value| value.checked_mul(multiplier))
        .map(Duration::from_millis)
        .ok_or_else(invalid)
}

fn timestamp_arg(value: &str, relative: bool) -> Result<i64, Error> {
    if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(value) {
        return parsed
            .timestamp_nanos_opt()
            .ok_or_else(|| Error::invalid("Timestamp is out of range."));
    }
    if relative && let Ok(ago) = duration(value) {
        return SystemTime::now()
            .checked_sub(ago)
            .map(agent_api::timestamp)
            .ok_or_else(|| Error::invalid("Timestamp is out of range."));
    }
    Err(Error::invalid(
        "Use an RFC3339 timestamp or a relative --since value.",
    ))
}
