use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn console_emits_json_and_mcp_tools_through_pipes() {
    let exe = env!("CARGO_BIN_EXE_mqtt-explorer-cli");
    let workspace = std::env::temp_dir().join(format!("mqtt-cli-missing-{}", std::process::id()));
    assert!(!workspace.exists());
    let output = Command::new(exe)
        .arg("--data-dir")
        .arg(&workspace)
        .args(["context", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["error"]["code"],
        "AGENT_DISABLED"
    );
    let mut child = Command::new(exe)
        .arg("--data-dir")
        .arg(&workspace)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let messages = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"context"}}),
    ];
    let mut input = child.stdin.take().unwrap();
    for message in messages {
        writeln!(input, "{message}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let replies = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
    assert!(
        replies[1]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "latest")
    );
    let result = &replies[2]["result"];
    assert_eq!(result["isError"], true);
    assert_eq!(
        serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap()).unwrap()["error"]
            ["code"],
        "AGENT_DISABLED"
    );
    assert!(!workspace.exists());
}

#[test]
fn subcommand_help_and_argument_errors_work_with_a_running_desktop_lock() {
    let exe = env!("CARGO_BIN_EXE_mqtt-explorer-cli");
    for (command, expected) in [
        ("topics", "1–100"),
        ("search", "1–100"),
        ("history", "1–100"),
        ("latest", "1–100"),
        ("mcp", "standard input and output"),
        ("message", "--save-decoded-to"),
        ("publish", "--payload-file"),
    ] {
        let output = Command::new(exe)
            .args([command, "--help"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(help.contains(command));
        assert!(help.contains(expected));
    }
    let workspace = tempfile::tempdir().unwrap();
    let lock = std::fs::File::create(workspace.path().join("desktop.lock")).unwrap();
    lock.lock().unwrap();
    for (flag, value, expected) in [
        ("--decode", "bad", "Unknown --decode value"),
        ("--max-btyes", "20", "Unknown option --max-btyes"),
        (
            "--limit",
            "101",
            "--limit must be between 1 and 100 (got 101)",
        ),
    ] {
        let output = Command::new(exe)
            .arg("--data-dir")
            .arg(workspace.path())
            .args([
                "history",
                "demo/login",
                "--connection",
                "00000000-0000-0000-0000-000000000001",
                flag,
                value,
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        let response: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["mode"], "online");
        assert_eq!(response["error"]["code"], "INVALID_ARGUMENTS");
        assert!(
            response["error"]["message"]
                .as_str()
                .unwrap()
                .contains(expected)
        );
    }
}

#[tokio::test]
async fn publish_file_sends_exact_bytes_to_the_desktop() {
    use agent_api::{Mode, Request, Response, ipc::Listener};
    use std::time::Duration;

    let workspace = tempfile::tempdir().unwrap();
    let lock = std::fs::File::create(workspace.path().join("desktop.lock")).unwrap();
    lock.lock().unwrap();
    let listener = Listener::bind(workspace.path().to_owned()).await.unwrap();
    let file = workspace.path().join("binary payload.lz4");
    let payload = [0x04, 0x22, 0x4d, 0x18, 0xff, 0];
    std::fs::write(&file, payload).unwrap();
    let publish = |file: &std::path::Path| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_mqtt-explorer-cli"));
        command
            .arg("--data-dir")
            .arg(workspace.path())
            .args([
                "publish",
                "test/raw",
                "--connection",
                "00000000-0000-0000-0000-000000000001",
                "--qos",
                "1",
                "--payload-file",
            ])
            .arg(file);
        command
    };
    let mut command = publish(&file);
    let child = tokio::task::spawn_blocking(move || command.output().unwrap());
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut peer = listener.accept().await.unwrap();
        let request = peer.request().await.unwrap();
        assert!(request.is_write());
        assert!(matches!(request, Request::PublishBytes { payload: bytes, qos: 1, retain: false, topic, .. }
            if bytes == payload && topic.as_str() == "test/raw"));
        peer.respond(Response::new(Mode::Online, Ok(json!({"status":"acknowledged"}))))
            .await.unwrap();
        assert!(child.await.unwrap().status.success());
    }).await.unwrap();

    let oversized = workspace.path().join("oversized.bin");
    std::fs::write(&oversized, vec![0; agent_api::MAX_WRITE_BYTES + 1]).unwrap();
    for (output, reason) in [
        (
            publish(&file).args(["--payload", "text"]).output().unwrap(),
            "Specify exactly one",
        ),
        (
            publish(&oversized).output().unwrap(),
            "file exceeds 16384 bytes",
        ),
        (
            publish(workspace.path()).output().unwrap(),
            "expected a regular file",
        ),
    ] {
        assert_eq!(output.status.code(), Some(1));
        let response: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["error"]["code"], "INVALID_ARGUMENTS");
        assert!(
            response["error"]["message"]
                .as_str()
                .unwrap()
                .contains(reason)
        );
    }
}
