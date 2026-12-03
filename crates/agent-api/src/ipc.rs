use crate::{Code, Error, FRAME_LIMIT, Mode, Request, Response};
use hmac::{Hmac, Mac};
use serde::{Serialize, de::DeserializeOwned};
use sha2::Sha256;
use std::{
    fs,
    io::{self, Read, Write},
    net::Ipv4Addr,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use uuid::Uuid;

const ENDPOINT: &str = "agent.endpoint";
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(1800);
const MAGIC: &[u8; 8] = b"MQTTAI02";
type Secret = [u8; 32];

pub fn desktop_running(dir: &Path) -> io::Result<bool> {
    let lock = match fs::File::options()
        .read(true)
        .write(true)
        .open(dir.join("desktop.lock"))
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    match lock.try_lock() {
        Ok(()) => Ok(false),
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(error)) => Err(error),
    }
}

pub struct Listener {
    socket: TcpListener,
    secret: Secret,
    dir: PathBuf,
}

fn nonce() -> Secret {
    let mut bytes = [0; 32];
    bytes[..16].copy_from_slice(Uuid::new_v4().as_bytes());
    bytes[16..].copy_from_slice(Uuid::new_v4().as_bytes());
    bytes
}

fn proof(secret: &Secret, label: &[u8], client: &Secret, server: &Secret) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("HMAC accepts a 32-byte key");
    mac.update(label);
    mac.update(client);
    mac.update(server);
    mac
}

impl Listener {
    pub async fn bind(dir: PathBuf) -> io::Result<Self> {
        let dir = fs::canonicalize(dir)?;
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let secret = nonce();
        publish(&dir, socket.local_addr()?.port(), &secret)?;
        Ok(Self {
            socket,
            dir,
            secret,
        })
    }

    pub async fn accept(&self) -> io::Result<Peer> {
        Ok(Peer {
            stream: self.socket.accept().await?.0,
            secret: self.secret,
            session: None,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        remove(&self.dir);
    }
}

pub struct Peer {
    stream: TcpStream,
    secret: Secret,
    session: Option<Session>,
}

struct Session {
    client: Secret,
    server: Secret,
}

impl Session {
    fn mac(&self, secret: &Secret, direction: &[u8], body: &[u8]) -> Hmac<Sha256> {
        let mut mac = proof(secret, direction, &self.client, &self.server);
        mac.update(body);
        mac
    }
}

impl Peer {
    pub async fn disconnected(&mut self) {
        let mut unexpected = [0];
        let _ = self.stream.read(&mut unexpected).await;
    }
    pub async fn request(&mut self) -> io::Result<Request> {
        timeout(HANDSHAKE_TIMEOUT, async {
            let mut magic = [0; 8];
            self.stream.read_exact(&mut magic).await?;
            if &magic != MAGIC {
                return Err(invalid());
            }
            let mut client = [0; 32];
            self.stream.read_exact(&mut client).await?;
            let server = nonce();
            self.stream.write_all(&server).await?;
            self.stream
                .write_all(
                    &proof(&self.secret, b"server", &client, &server)
                        .finalize()
                        .into_bytes(),
                )
                .await?;
            let mut authentication = [0; 32];
            self.stream.read_exact(&mut authentication).await?;
            proof(&self.secret, b"client", &client, &server)
                .verify_slice(&authentication)
                .map_err(|_| invalid())?;
            let session = Session { client, server };
            let request = read_frame(&mut self.stream, &session, &self.secret, b"request").await?;
            self.session = Some(session);
            Ok(request)
        })
        .await
        .map_err(io::Error::other)?
    }

    pub async fn respond(&mut self, response: Response) -> io::Result<()> {
        let encoded = encode(&response).or_else(|_| {
            encode(&Response::new(
                Mode::Online,
                Err(Error::new(
                    Code::Internal,
                    "The response exceeds the protocol byte limit.",
                )),
            ))
        })?;
        let session = self.session.as_ref().ok_or_else(invalid)?;
        timeout(
            HANDSHAKE_TIMEOUT,
            write_frame(
                &mut self.stream,
                &encoded,
                session,
                &self.secret,
                b"response",
            ),
        )
        .await
        .map_err(io::Error::other)?
    }
}

pub async fn call(dir: &Path, request: &Request) -> Result<Response, Error> {
    if !dir
        .join(ENDPOINT)
        .try_exists()
        .map_err(|_| Error::new(Code::Io, "Cannot inspect the agent endpoint."))?
    {
        return Err(Error::new(
            Code::AgentDisabled,
            "Enable Agent Integration in desktop Settings first.",
        ));
    }
    let unavailable = || {
        Error::new(
            Code::Busy,
            "The running desktop agent endpoint is unavailable; retry or check Agent Integration in Settings.",
        )
    };
    let dir = dir.to_owned();
    let (mut stream, session, secret) = timeout(HANDSHAKE_TIMEOUT, async {
        let (port, secret) = tokio::task::spawn_blocking(move || discover(&fs::canonicalize(dir)?))
            .await
            .map_err(io::Error::other)??;
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
        let client = nonce();
        stream.write_all(MAGIC).await?;
        stream.write_all(&client).await?;
        let mut server = [0; 32];
        let mut authentication = [0; 32];
        stream.read_exact(&mut server).await?;
        stream.read_exact(&mut authentication).await?;
        proof(&secret, b"server", &client, &server)
            .verify_slice(&authentication)
            .map_err(|_| invalid())?;
        stream
            .write_all(
                &proof(&secret, b"client", &client, &server)
                    .finalize()
                    .into_bytes(),
            )
            .await?;
        let session = Session { client, server };
        write_frame(
            &mut stream,
            &encode(request)?,
            &session,
            &secret,
            b"request",
        )
        .await?;
        Ok::<_, io::Error>((stream, session, secret))
    })
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    timeout(
        RESPONSE_TIMEOUT,
        read_frame(&mut stream, &session, &secret, b"response"),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid local agent endpoint or frame",
    )
}

fn encode(value: &impl Serialize) -> io::Result<Vec<u8>> {
    struct Capped(Vec<u8>);
    impl Write for Capped {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if data.len() > FRAME_LIMIT.saturating_sub(self.0.len()) {
                return Err(invalid());
            }
            self.0.extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut buffer = Capped(Vec::new());
    serde_json::to_writer(&mut buffer, value)?;
    Ok(buffer.0)
}

async fn write_frame(
    stream: &mut (impl AsyncWrite + Unpin),
    body: &[u8],
    session: &Session,
    secret: &Secret,
    direction: &[u8],
) -> io::Result<()> {
    stream
        .write_u32(u32::try_from(body.len()).map_err(|_| invalid())?)
        .await?;
    stream.write_all(body).await?;
    stream
        .write_all(&session.mac(secret, direction, body).finalize().into_bytes())
        .await
}

async fn read_frame<T: DeserializeOwned>(
    stream: &mut (impl AsyncRead + Unpin),
    session: &Session,
    secret: &Secret,
    direction: &[u8],
) -> io::Result<T> {
    let len = stream.read_u32().await? as usize;
    if !(1..=FRAME_LIMIT).contains(&len) {
        return Err(invalid());
    }
    let mut body = vec![0; len];
    stream.read_exact(&mut body).await?;
    let mut tag = [0; 32];
    stream.read_exact(&mut tag).await?;
    session
        .mac(secret, direction, &body)
        .verify_slice(&tag)
        .map_err(|_| invalid())?;
    serde_json::from_slice(&body).map_err(io::Error::other)
}

#[cfg(unix)]
fn publish(dir: &Path, port: u16, secret: &Secret) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let path = dir.join(ENDPOINT);
    remove(dir);
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(secret)?;
    file.write_all(&port.to_be_bytes())
}

#[cfg(unix)]
fn discover(dir: &Path) -> io::Result<(u16, Secret)> {
    use rustix::fs::{Mode, OFlags, open};
    use std::os::unix::fs::MetadataExt;
    let path = dir.join(ENDPOINT);
    let mut file = fs::File::from(open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let info = file.metadata()?;
    if !info.is_file()
        || info.mode() & 0o077 != 0
        || info.uid() != rustix::process::geteuid().as_raw()
    {
        return Err(invalid());
    }
    let mut secret = [0; 32];
    let mut port = [0; 2];
    file.read_exact(&mut secret)?;
    file.read_exact(&mut port)?;
    Ok((u16::from_be_bytes(port), secret))
}

#[cfg(windows)]
fn credential(dir: &Path) -> io::Result<keyring::Entry> {
    use sha2::Digest;
    use std::os::windows::ffi::OsStrExt;
    let mut digest = Sha256::new();
    for unit in dir.as_os_str().encode_wide() {
        digest.update(unit.to_le_bytes());
    }
    keyring::Entry::new(
        "mqtt-explorer-rust-agent",
        &format!("{:x}", digest.finalize()),
    )
    .map_err(io::Error::other)
}

#[cfg(windows)]
fn publish(dir: &Path, port: u16, secret: &Secret) -> io::Result<()> {
    remove(dir);
    credential(dir)?
        .set_secret(secret)
        .map_err(io::Error::other)?;
    let result = fs::File::options()
        .write(true)
        .create_new(true)
        .open(dir.join(ENDPOINT))
        .and_then(|mut file| file.write_all(&port.to_be_bytes()));
    if result.is_err() {
        remove(dir);
    }
    result
}

#[cfg(windows)]
fn discover(dir: &Path) -> io::Result<(u16, Secret)> {
    let mut port = [0; 2];
    fs::File::open(dir.join(ENDPOINT))?.read_exact(&mut port)?;
    let secret = credential(dir)?
        .get_secret()
        .map_err(io::Error::other)?
        .try_into()
        .map_err(|_| invalid())?;
    Ok((u16::from_be_bytes(port), secret))
}

fn remove(dir: &Path) {
    let _ = fs::remove_file(dir.join(ENDPOINT));
    #[cfg(windows)]
    if let Ok(entry) = credential(dir) {
        let _ = entry.delete_credential();
    }
}

pub fn clear_stale_endpoint(dir: &Path) {
    if let Ok(dir) = fs::canonicalize(dir) {
        remove(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn authenticated_round_trip_and_endpoint_removal() {
        let workspace = tempfile::tempdir().unwrap();
        let listener = Listener::bind(workspace.path().to_owned()).await.unwrap();
        let (response, ()) = tokio::join!(call(workspace.path(), &Request::Context), async {
            let mut peer = listener.accept().await.unwrap();
            assert!(matches!(peer.request().await.unwrap(), Request::Context));
            peer.respond(Response::new(Mode::Online, Ok(json!({"ok": true}))))
                .await
                .unwrap();
        });
        assert_eq!(response.unwrap().data.unwrap()["ok"], true);
        drop(listener);
        assert_eq!(
            call(workspace.path(), &Request::Context)
                .await
                .err()
                .unwrap()
                .code,
            Code::AgentDisabled
        );
    }

    #[tokio::test]
    async fn unexpected_traffic_never_reaches_the_dispatcher() {
        let workspace = tempfile::tempdir().unwrap();
        let listener = Listener::bind(workspace.path().to_owned()).await.unwrap();
        let mut stream = TcpStream::connect(listener.socket.local_addr().unwrap())
            .await
            .unwrap();
        stream.write_all(b"GET / HT").await.unwrap();
        let mut peer = listener.accept().await.unwrap();
        assert!(peer.request().await.is_err());
    }
}
