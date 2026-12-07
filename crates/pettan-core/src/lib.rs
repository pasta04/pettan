//! OS-independent core of pettan: document model, rendering, detection, commands and
//! MCP protocol handling. See `docs/spec/01-core-model.md`.
#![forbid(unsafe_code)]

/// Version of the application, shared by all binaries.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
