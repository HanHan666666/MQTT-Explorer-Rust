use std::process::Command;

fn output(flag: &str) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_mqtt-explorer-rust"))
        .arg(flag)
        .output()
        .expect("run the locally built desktop CLI");
    assert!(result.status.success(), "{flag} returned {}", result.status);
    assert!(result.stderr.is_empty(), "{flag} wrote to stderr");
    String::from_utf8(result.stdout).expect("desktop CLI output is UTF-8")
}

#[test]
fn cli_uses_the_current_brand() {
    assert_eq!(
        output("--version").trim_end(),
        concat!("MQTT Explorer Rust ", env!("CARGO_PKG_VERSION"))
    );
    assert!(output("--help").starts_with("MQTT Explorer Rust\n\nUsage: mqtt-explorer-rust "));
}
