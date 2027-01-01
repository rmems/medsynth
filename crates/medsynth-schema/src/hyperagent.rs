//! Shared return-file contract for the direct Hyperagent smoke.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use serde::Deserialize;
use serde_json::value::RawValue;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// A smoke exchange is bounded to six rows and a small task pack.
pub const MAX_EXCHANGE_BYTES: u64 = 1024 * 1024;

/// Limit bytes before allocation, including for streams and growing files.
pub fn read_exchange_file(path: &Path) -> io::Result<Vec<u8>> {
    read_exchange_bytes(File::open(path)?, path)
}

/// Apply the exchange byte limit to a reader that the caller already opened.
pub fn read_exchange_bytes(reader: impl Read, path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_EXCHANGE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_EXCHANGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{} exceeds the Hyperagent exchange byte limit",
                path.display()
            ),
        ));
    }
    Ok(bytes)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReturnedManifest {
    pub channel: String,
    pub model: String,
    pub task_pack_sha256: String,
    pub artifact_sha256: String,
    pub count: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReturnedRow<'a> {
    pub channel: String,
    pub model: String,
    #[serde(borrow)]
    pub record: &'a RawValue,
}

/// Hashes and run identity captured by the operator independently of the teacher.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub channel: String,
    pub model: String,
    pub task_pack_sha256: String,
    pub artifact_sha256: String,
    pub manifest_sha256: String,
    pub captured_at: String,
    pub run_id: Option<String>,
}

impl Receipt {
    pub fn valid_capture_time(&self) -> bool {
        OffsetDateTime::parse(&self.captured_at, &Rfc3339).is_ok()
    }
}

/// Token count under cl100k, used as the budgeting tokenizer for both prompt
/// and completion limits.
pub fn count_tokens(text: &str) -> u32 {
    tiktoken_rs::cl100k_base_singleton()
        .encode_with_special_tokens(text)
        .len() as u32
}
