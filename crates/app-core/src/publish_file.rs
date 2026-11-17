use bytes::Bytes;
use std::{io::Read, path::Path};

use crate::worker::CoreError;

pub(crate) const MAX_PUBLISH_FILE_BYTES: usize = 16 * 1024 * 1024;

/// Read at most one byte beyond the publish limit to detect file growth.
pub(crate) fn read_publish_file(path: &Path) -> Result<Bytes, CoreError> {
    // Reject directories and other special files before opening them. Check the
    // opened handle again in case the path changed between these operations.
    let metadata = std::fs::metadata(path).map_err(|_| CoreError::Import)?;
    if !metadata.is_file() || metadata.len() > MAX_PUBLISH_FILE_BYTES as u64 {
        return Err(CoreError::Import);
    }
    let file = std::fs::File::open(path).map_err(|_| CoreError::Import)?;
    let metadata = file.metadata().map_err(|_| CoreError::Import)?;
    if !metadata.is_file() || metadata.len() > MAX_PUBLISH_FILE_BYTES as u64 {
        return Err(CoreError::Import);
    }
    let mut data = Vec::with_capacity(metadata.len() as usize + 1);
    let mut limited = file.take((MAX_PUBLISH_FILE_BYTES + 1) as u64);
    let mut chunk = [0u8; 8192];
    loop {
        let read = limited.read(&mut chunk).map_err(|_| CoreError::Import)?;
        if read == 0 {
            break;
        }
        data.try_reserve_exact(read)
            .map_err(|_| CoreError::Import)?;
        data.extend_from_slice(&chunk[..read]);
    }
    if data.len() > MAX_PUBLISH_FILE_BYTES {
        return Err(CoreError::Import);
    }
    Ok(Bytes::from(data))
}
