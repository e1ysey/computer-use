//! computer-use-core — shared library for the Rust implementation of Computer Use.
//!
//! Wire-compatible port of the Node reference (`src/shared/*`, `src/daemon/*`):
//! same filesystem layout, same `computer-use/1` JSON-RPC protocol, same helper
//! stdio protocol, same policy/audit/cancel semantics.

pub mod audit;
pub mod ax;
pub mod backends;
pub mod config;
pub mod content;
pub mod error;
pub mod frames;
pub mod image_meta;
pub mod paths;
pub mod policy;
pub mod protocol;
pub mod settle;
pub mod transport;
pub mod util;
pub mod webp;

pub const VERSION: &str = "0.1.0";
pub const NAME: &str = "computer-use";
pub const PROTOCOL: &str = "computer-use/1";
pub const SERVER_NAME: &str = "computer-used";

pub use error::{ErrorCode, ComputerUseError, ComputerUseResult};
