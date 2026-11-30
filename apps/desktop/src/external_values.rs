use std::{
    collections::VecDeque,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use decoder::{Compression, Format, Limits, decode, expand_for_file};
use gpui_kit::App;
use tempfile::TempDir;
use ui_gpui::{ExternalDiff, ExternalDiffAction, ExternalValueOpener};

mod tools;

const MAX_TEMP_VALUES: usize = 16;
const XML_NODE_LIMIT: u32 = 100_000;

pub(super) fn install(cx: &mut App) {
    let values = Arc::new(Mutex::new(ExternalValues::default()));
    cx.set_global(ExternalValueOpener::new({
        let values = values.clone();
        move |payload, compression| {
            values
                .try_lock()
                .map_err(|_| busy())?
                .open(payload, compression, |path| open::that_detached(path))
        }
    }));
    cx.spawn(async move |cx| {
        let tools = cx
            .background_executor()
            .spawn(async { tools::Catalog::discover() })
            .await;
        cx.update(|cx| {
            cx.set_global(ExternalDiff::new(
                tools.menu(),
                move |pair, compression, action| {
                    let mut values = values.try_lock().map_err(|_| busy())?;
                    match action {
                        ExternalDiffAction::Open(preference) => {
                            let launcher = tools.launcher(preference)?;
                            values.compare(pair, compression, move |paths| launcher.open(paths))
                        }
                        ExternalDiffAction::Export(destination) => {
                            export_pair(pair, compression, destination)
                        }
                    }
                },
            ));
        });
    })
    .detach();
}

fn busy() -> io::Error {
    io::Error::other("Another value is being opened; wait a moment and try again")
}

#[derive(Default)]
struct ExternalValues {
    recent: VecDeque<TempDir>,
}

impl ExternalValues {
    fn open(
        &mut self,
        payload: &[u8],
        compression: Compression,
        launch: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        let directory = value_directory(None)?;
        let path = write_value(directory.path(), "payload", payload, compression, false)?;
        launch(&path).map_err(|error| {
            io::Error::other(format!(
                "Check the system’s default app for this file type: {error}"
            ))
        })?;
        self.remember(directory);
        Ok(())
    }

    fn compare(
        &mut self,
        pair: [&[u8]; 2],
        compression: Compression,
        launch: impl FnOnce([&Path; 2]) -> io::Result<()>,
    ) -> io::Result<PathBuf> {
        let directory = value_directory(None)?;
        let [older, newer] = write_pair(&directory, pair, compression)?;
        launch([&older, &newer])?;
        self.remember(directory);
        Ok(older)
    }

    fn remember(&mut self, directory: TempDir) {
        if self.recent.len() == MAX_TEMP_VALUES {
            self.recent.pop_front();
        }
        self.recent.push_back(directory);
    }
}

fn value_directory(destination: Option<&Path>) -> io::Result<TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("mqtt-explorer-value-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    match destination {
        Some(path) => builder.tempdir_in(path),
        None => builder.tempdir(),
    }
}

fn export_pair(
    pair: [&[u8]; 2],
    compression: Compression,
    destination: &Path,
) -> io::Result<PathBuf> {
    let directory = value_directory(Some(destination))?;
    let [older, _] = write_pair(&directory, pair, compression)?;
    let _ = directory.keep();
    Ok(older)
}

fn write_pair(
    directory: &TempDir,
    [older, newer]: [&[u8]; 2],
    compression: Compression,
) -> io::Result<[PathBuf; 2]> {
    Ok([
        write_value(directory.path(), "older", older, compression, true)?,
        write_value(directory.path(), "newer", newer, compression, true)?,
    ])
}

fn write_value(
    directory: &Path,
    name: &str,
    payload: &[u8],
    compression: Compression,
    format_json: bool,
) -> io::Result<PathBuf> {
    let expanded = expand_for_file(payload, compression).map_err(|error| {
        io::Error::other(format!(
            "Could not decompress value: {error}. Choose Original under Decode as… to open the wire bytes."
        ))
    })?;
    let (value, validated_json) = expanded.as_ref().map_or((payload, false), |expanded| {
        (expanded.bytes.as_slice(), expanded.validated_json)
    });
    let extension = value_extension(value, validated_json);
    let path = directory.join(format!("{name}.{extension}"));
    let mut file = fs::File::create_new(&path)?;
    if format_json
        && extension == "json"
        && let Some(formatted) = pretty_json(value)
    {
        file.write_all(&formatted)?;
    } else {
        file.write_all(value)?;
    }
    Ok(path)
}

fn pretty_json(value: &[u8]) -> Option<Vec<u8>> {
    const MAX_PRETTY_BYTES: usize = 32 * 1024 * 1024;
    let value = value.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(value);
    let mut output = Vec::with_capacity(value.len().min(MAX_PRETTY_BYTES));
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escape = false;
    let mut previous = None;
    let newline = |output: &mut Vec<u8>, depth| {
        output.push(b'\n');
        output.extend(std::iter::repeat_n(b' ', depth * 2));
    };
    for &byte in value {
        if !quoted && matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
            continue;
        }
        if quoted {
            if escape {
                escape = false;
            } else if byte == b'\\' {
                escape = true;
            } else if byte == b'"' {
                quoted = false;
            }
            output.push(byte);
        } else {
            let after_open = matches!(previous, Some(b'{' | b'['));
            if matches!(byte, b'}' | b']') {
                depth = depth.checked_sub(1)?;
                if !after_open {
                    newline(&mut output, depth);
                }
            } else if after_open || previous == Some(b',') {
                newline(&mut output, depth);
            }
            output.push(byte);
            match byte {
                b'{' | b'[' => depth += 1,
                b':' => output.push(b' '),
                b'"' => quoted = true,
                _ => {}
            }
        }
        previous = Some(byte);
        if output.len() >= MAX_PRETTY_BYTES {
            return None;
        }
    }
    output.push(b'\n');
    Some(output)
}

fn value_extension(payload: &[u8], validated_json: bool) -> &'static str {
    let Ok(text) = std::str::from_utf8(payload) else {
        return "bin";
    };
    if text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\r' | '\n'))
    {
        return "bin";
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if validated_json
        || decode(
            text.as_bytes(),
            Format::Json,
            Limits {
                max_input_bytes: text.len(),
                max_output_bytes: 0,
            },
        )
        .is_ok()
    {
        return "json";
    }
    if text.trim_start().starts_with('<')
        && roxmltree::Document::parse_with_options(
            text,
            roxmltree::ParsingOptions {
                nodes_limit: XML_NODE_LIMIT,
                ..Default::default()
            },
        )
        .is_ok()
    {
        return "xml";
    }
    "txt"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_documents_from_their_contents() {
        for (value, extension) in [
            (&br#" {"temperature":21} "#[..], "json"),
            (&br#"[1,2]"#[..], "json"),
            (&br#"null"#[..], "json"),
            (&br#"{"x":1} trailing"#[..], "txt"),
            (&b"<root><child /></root>"[..], "xml"),
            (&b"<root><child></root>"[..], "txt"),
            (&b"hello\nworld"[..], "txt"),
            (&b"MZ\0\x80payload"[..], "bin"),
        ] {
            assert_eq!(value_extension(value, false), extension);
        }
    }

    #[test]
    fn opens_a_complete_copy_of_a_value_larger_than_the_preview_limit() {
        let value = format!(r#"{{"value":"{}"}}"#, "x".repeat(2 * 1024 * 1024));
        let mut values = ExternalValues::default();
        let mut opened = None;
        values
            .open(value.as_bytes(), Compression::Auto, |path| {
                assert_eq!(path.file_name().unwrap(), "payload.json");
                assert_eq!(fs::read(path)?, value.as_bytes());
                opened = Some(path.to_owned());
                Ok(())
            })
            .unwrap();
        let path = opened.unwrap();
        assert!(path.exists());
        drop(values);
        assert!(!path.exists());
    }

    #[test]
    fn bounds_the_number_of_temporary_copies() {
        let mut values = ExternalValues::default();
        let mut oldest = None;
        for index in 0..=MAX_TEMP_VALUES {
            values
                .open(b"example", Compression::Original, |path| {
                    if index == 0 {
                        oldest = Some(path.to_owned());
                    }
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(values.recent.len(), MAX_TEMP_VALUES);
        assert!(!oldest.unwrap().exists());
    }

    #[test]
    fn compares_and_exports_complete_payloads_without_changing_json_tokens() {
        let older = br#"{"key":1e0,"key":"a b\"c","items":[]}"#;
        let expected = b"{\n  \"key\": 1e0,\n  \"key\": \"a b\\\"c\",\n  \"items\": []\n}\n";
        let newer = [0, 255, 42];
        let mut values = ExternalValues::default();
        let path = values
            .compare([older, &newer], Compression::Original, |[left, right]| {
                assert!(left.ends_with("older.json"));
                assert!(right.ends_with("newer.bin"));
                assert_eq!(fs::read(left)?, expected);
                assert_eq!(fs::read(right)?, newer);
                Ok(())
            })
            .unwrap();
        let destination = tempfile::tempdir().unwrap();
        let exported =
            export_pair([older, &newer], Compression::Original, destination.path()).unwrap();
        let another =
            export_pair([older, &newer], Compression::Original, destination.path()).unwrap();
        assert_ne!(exported, another);
        drop(values);
        assert!(!path.exists());
        assert_eq!(fs::read(&exported).unwrap(), expected);
        assert_eq!(
            fs::read(exported.with_file_name("newer.bin")).unwrap(),
            newer
        );
    }

    #[test]
    fn failed_comparison_does_not_keep_either_temporary_file() {
        let mut values = ExternalValues::default();
        let mut directory = None;
        let result = values.compare([b"older", b"newer"], Compression::Original, |[left, _]| {
            directory = left.parent().map(Path::to_owned);
            Err(io::Error::other("test launcher refused the files"))
        });
        assert!(result.is_err());
        assert!(values.recent.is_empty());
        assert!(!directory.unwrap().exists());
    }

    #[test]
    fn opens_json_validated_during_raw_lz4_detection() {
        let mut values = ExternalValues::default();
        values
            .open(b"\x80{\"x\":1}\0", Compression::Auto, |path| {
                assert_eq!(path.file_name().unwrap(), "payload.json");
                assert_eq!(fs::read(path)?, br#"{"x":1}"#);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn honors_the_value_decoding_mode_and_cleans_up_failed_launches() {
        let gzip = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x02\x03\xab\x56\xaa\x50\xb2\x32\xac\x05\x00\x5c\x59\xeb\x3b\x07\x00\x00\x00";
        let mut values = ExternalValues::default();
        values
            .open(gzip, Compression::Auto, |path| {
                assert_eq!(path.file_name().unwrap(), "payload.json");
                assert_eq!(fs::read(path)?, br#"{"x":1}"#);
                Ok(())
            })
            .unwrap();
        let mut failed = None;
        let result = values.open(gzip, Compression::Original, |path| {
            assert_eq!(path.file_name().unwrap(), "payload.bin");
            assert_eq!(fs::read(path)?, gzip);
            failed = Some(path.to_owned());
            Err(io::Error::other("no default app"))
        });
        assert!(result.unwrap_err().to_string().contains("default app"));
        assert!(!failed.unwrap().exists());
    }
}
