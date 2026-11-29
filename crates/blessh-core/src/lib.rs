//! SSH sessions over Bluetooth Low Energy: protocol and session code shared
//! by the server and the clients.

pub mod bridge;
pub mod channel;
pub mod link;
pub mod logging;
pub mod name;
pub mod protocol;
pub mod relay;
pub mod session;

/// The version every command prints. Package builds set `BLESSH_VERSION`
/// to the package's version, so that a build between releases
/// (`X.Y.Z~ciN`) can be told from the release; other builds have the
/// workspace version.
pub const VERSION: &str = match option_env!("BLESSH_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
