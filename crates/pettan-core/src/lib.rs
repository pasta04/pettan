//! OS-independent core of pettan: document model, rendering, detection, commands and
//! MCP protocol handling. See `docs/spec/01-core-model.md`.
#![forbid(unsafe_code)]

pub mod codec;
pub mod error;
pub mod geom;
pub mod image;
pub mod model;
pub mod params;
#[cfg(feature = "synth")]
pub mod synth;

pub use error::{Error, ErrorCode, Result};

/// Version of the application, shared by all binaries.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
