use bytes::Bytes;
use std::{
    io::{self, Read},
    path::Path,
};

use crate::worker::CoreError;

pub(crate) const MAX_PUBLISH_FILE_BYTES: usize = 16 * 1024 * 1024;

/// Read at most one byte beyond the publish limit to detect file growth.
pub(crate) fn read_publish_file(path: &Path) -> Result<Bytes, CoreError> {
    read_bounded(path, MAX_PUBLISH_FILE_BYTES)
        .map(Bytes::from)
        .map_err(|_| CoreError::Import)
}

pub(crate) fn read_bounded(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let too_large = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("file exceeds {limit} bytes"),
        )
    };
    let check = |metadata: std::fs::Metadata| {
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a regular file",
            ));
        }
        if metadata.len() > limit as u64 {
            return Err(too_large());
        }
        Ok(metadata.len() as usize)
    };
    // Reject directories and other special files before opening them. Check the
    // opened handle again in case the path changed between these operations.
    check(std::fs::metadata(path)?)?;
    let file = std::fs::File::open(path)?;
    let mut data = Vec::with_capacity(check(file.metadata()?)? + 1);
    let mut limited = file.take(limit as u64 + 1);
    let mut chunk = [0u8; 8192];
    loop {
        let read = limited.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        data.try_reserve_exact(read).map_err(io::Error::other)?;
        data.extend_from_slice(&chunk[..read]);
    }
    if data.len() > limit {
        return Err(too_large());
    }
    Ok(data)
}
