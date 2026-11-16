//! Controlled broker probe. Certificate and key bytes are never logged.
mod support;
use mqtt_adapter::{Protocol, Proxy, Tls, Transport};
use std::{error::Error, fs};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() != 10 {
        return Err("usage: transport_probe 311|5 tcp|tls|ws|wss host port ca-pem|- client-cert-pem|- key-pem|- proxy-host|- proxy-port|- proxy-http|proxy-https|-".into());
    }
    let protocol = match args[0].as_str() {
        "311" => Protocol::V311,
        "5" => Protocol::V5,
        _ => return Err("invalid protocol".into()),
    };
    let port: u16 = args[3].parse()?;
    let tls = match (args[4].as_str(), args[5].as_str(), args[6].as_str()) {
        ("-", "-", "-") => Tls::PlatformRoots,
        (ca, "-", "-") if ca != "-" => Tls::Custom {
            ca_pem: fs::read(ca)?,
            client_identity_pem: None,
        },
        (ca, cert, key) if ca != "-" && cert != "-" && key != "-" => Tls::Custom {
            ca_pem: fs::read(ca)?,
            client_identity_pem: Some((fs::read(cert)?, fs::read(key)?)),
        },
        _ => {
            return Err(
                "provide a custom CA and both client certificate and key, or neither".into(),
            );
        }
    };
    let host = args[2].clone();
    let transport = match args[1].as_str() {
        "tcp" => Transport::Tcp { host, port },
        "tls" => Transport::Tls { host, port, tls },
        "ws" => Transport::WebSocket {
            url: format!("ws://{host}:{port}/mqtt"),
        },
        "wss" => Transport::SecureWebSocket {
            url: format!("wss://{host}:{port}/mqtt"),
            tls,
        },
        _ => return Err("invalid transport".into()),
    };
    let proxy = match (args[7].as_str(), args[8].as_str(), args[9].as_str()) {
        ("-", "-", "-") => None,
        (host, port, kind @ ("proxy-http" | "proxy-https")) if host != "-" => Some(Proxy {
            host: host.into(),
            port: port.parse()?,
            secure: kind == "proxy-https",
            credentials: None,
        }),
        _ => return Err("provide proxy host, port and protocol together, or - - -".into()),
    };
    support::probe(protocol, transport, proxy).await
}
