//! Opt-in, low-volume interoperability probe for test.mosquitto.org.
//! Never put credentials or private payloads on this public broker.
mod support;
use mqtt_adapter::{Protocol, Tls, Transport};
use std::error::Error;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() != 3 || args[0] != "--public" {
        return Err("usage: public_probe --public 311|5 tcp|tls|ws|wss".into());
    }
    let protocol = match args[1].as_str() {
        "311" => Protocol::V311,
        "5" => Protocol::V5,
        _ => return Err("expected protocol 311 or 5".into()),
    };
    let host = "test.mosquitto.org".to_owned();
    // These unauthenticated listeners are documented at test.mosquitto.org.
    let transport = match args[2].as_str() {
        "tcp" => Transport::Tcp { host, port: 1883 },
        "tls" => Transport::Tls {
            host,
            port: 8886,
            tls: Tls::PlatformRoots,
        },
        "ws" => Transport::WebSocket {
            url: "ws://test.mosquitto.org:8080/mqtt".into(),
        },
        "wss" => Transport::SecureWebSocket {
            url: "wss://test.mosquitto.org:8081/mqtt".into(),
            tls: Tls::PlatformRoots,
        },
        _ => return Err("expected transport tcp, tls, ws or wss".into()),
    };
    support::probe(protocol, transport, None).await
}
