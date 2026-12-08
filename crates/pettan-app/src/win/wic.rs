//! Placeholder for `WicCodec` (task T4-2, spec 05 §9): every call reports `unsupported`.

use pettan_core::codec::{Codec, Decoded, EncodeBuffer, EncodeOptions};
use pettan_core::{Error, Result};
use std::path::Path;

#[derive(Debug, Default, Clone, Copy)]
pub struct WicCodec;

fn not_yet() -> Error {
    Error::unsupported("画像の読み書きはまだ実装されていません(T4-2)")
}

impl Codec for WicCodec {
    fn decode_file(&self, _path: &Path) -> Result<Decoded> {
        Err(not_yet())
    }

    fn encode_file(&self, _buf: &EncodeBuffer, _opts: &EncodeOptions, _path: &Path) -> Result<u64> {
        Err(not_yet())
    }

    fn encode_memory(&self, _buf: &EncodeBuffer, _opts: &EncodeOptions) -> Result<Vec<u8>> {
        Err(not_yet())
    }
}
