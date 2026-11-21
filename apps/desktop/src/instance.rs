//! A launcher either owns the directory or asks its owner for one new window.
//! The OS lock is authoritative; a stale endpoint after a crash never owns data.
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    path::Path,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

pub type WindowReply = mpsc::SyncSender<bool>;
pub struct Primary {
    _lock: File,
    pub requests: async_channel::Receiver<WindowReply>,
}

const ENDPOINT: &str = "desktop.endpoint";
const WAIT: Duration = Duration::from_secs(10);

pub fn launch(dir: &Path, smoke: bool) -> io::Result<Option<Primary>> {
    fs::create_dir_all(dir)?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("desktop.lock"))?;
    let start = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => return primary(dir, lock).map(Some),
            Err(TryLockError::Error(error)) => return Err(error),
            Err(TryLockError::WouldBlock) if smoke => {
                return Err(io::Error::other(
                    "smoke tests require an unused data directory",
                ));
            }
            Err(TryLockError::WouldBlock) => {}
        }
        // Registration may not yet be published during simultaneous launches.
        if let Ok((mut stream, token)) = connect(dir) {
            stream.set_write_timeout(Some(WAIT))?;
            stream.set_read_timeout(Some(WAIT))?;
            stream.write_all(token.as_bytes())?;
            let mut reply = [0];
            stream.read_exact(&mut reply)?;
            return if reply == [1] {
                Ok(None)
            } else {
                Err(io::Error::other(
                    "the running application could not open a window",
                ))
            };
        }
        if start.elapsed() >= WAIT {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the owner of this data directory did not respond",
            ));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn connect(dir: &Path) -> io::Result<(TcpStream, Uuid)> {
    let mut text = String::new();
    File::open(dir.join(ENDPOINT))?
        .take(128)
        .read_to_string(&mut text)?;
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid window endpoint");
    let (port, token) = text.split_once(' ').ok_or_else(invalid)?;
    let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port.parse().map_err(|_| invalid())?);
    let token = Uuid::parse_str(token).map_err(|_| invalid())?;
    Ok((
        TcpStream::connect_timeout(&addr.into(), Duration::from_millis(200))?,
        token,
    ))
}

fn primary(dir: &Path, lock: File) -> io::Result<Primary> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let token = Uuid::new_v4();
    // Separate endpoint file: exclusive file locks also block readers on Windows.
    let mut options = OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    write!(
        options.open(dir.join(ENDPOINT))?,
        "{} {token}",
        listener.local_addr()?.port()
    )?;
    let (sender, requests) = async_channel::bounded(1);
    thread::Builder::new()
        .name("window-launcher".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                if sender.is_closed() {
                    break;
                }
                let _ = handle_request(stream, &token, &sender);
            }
        })?;
    Ok(Primary {
        _lock: lock,
        requests,
    })
}

fn handle_request(
    mut stream: TcpStream,
    token: &Uuid,
    sender: &async_channel::Sender<WindowReply>,
) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut request = [0; 16];
    stream.read_exact(&mut request)?;
    if &request != token.as_bytes() {
        return Ok(());
    }
    let (reply, result) = mpsc::sync_channel(1);
    let opened = sender.try_send(reply).is_ok() && result.recv_timeout(WAIT).unwrap_or(false);
    stream.write_all(&[u8::from(opened)])
}
