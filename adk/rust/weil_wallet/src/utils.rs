//! # Cryptographic & utility helpers
//!
//! Small, self-contained utilities used across the codebase:
//! - `hash_sha256` — compute SHA-256 over a byte slice
//! - `timestamp` / `current_time_millis` — Unix epoch time helpers
//! - `compress` — JSON-serialize a value and GZIP-compress it
//!
//! These helpers are `pub(crate)` and intended for internal use within the crate.

use flate2::{write::GzEncoder, Compression};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::time::SystemTime;

/// Compute the SHA-256 digest of `buf`.
///
/// # Returns
/// A 32-byte array containing the hash.
pub(crate) fn hash_sha256(buf: &[u8]) -> [u8; 32] {
    Sha256::digest(buf).into()
}

/// Return the current Unix time in **milliseconds** as `f64`.
///
/// Convenience wrapper over [`timestamp`] for float-compatible call sites.
pub(crate) fn current_time_millis() -> f64 {
    timestamp() as f64
}

/// Return the current Unix time in **milliseconds** as `u128`.
///
/// Uses [`SystemTime::now`] and `duration_since(UNIX_EPOCH)`.
/// # Panics
/// If the system clock is set before the Unix epoch.
pub(crate) fn timestamp() -> u128 {
    let now = SystemTime::now();
    let elapsed = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("system clock is set before 1970-01-01");
    elapsed.as_millis()
}

/// Serialize `value` to JSON and **GZIP-compress** the bytes.
///
/// # Returns
/// A `Vec<u8>` containing the compressed payload.
///
/// # Errors
/// - Propagates JSON serialization errors from `serde_json::to_string`.
/// - Propagates I/O errors from the gzip encoder.
pub(crate) fn compress<T: Serialize>(value: &T) -> Result<Vec<u8>, anyhow::Error> {
    let json_str = serde_json::to_string(value)?;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(json_str.as_bytes())?;

    Ok(encoder.finish()?)
}

/*
read a file from a given offset and return up to `limit` bytes
*/
/// Reads up to `limit` bytes of `file_path` starting at byte `offset`, as UTF-8.
///
/// # Errors
/// If the file cannot be opened, seeked or read, or the bytes read are not
/// valid UTF-8.
pub fn read_file_range_utf8(file_path: &str, offset: u64, limit: usize) -> io::Result<String> {
    let mut file = File::open(file_path)?;

    file.seek(SeekFrom::Start(offset))?;

    let mut buffer = vec![0u8; limit];
    let bytes_read = file.read(&mut buffer)?;
    buffer.truncate(bytes_read);

    // Convert to UTF-8 string
    let content =
        String::from_utf8(buffer).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    Ok(content)
}
