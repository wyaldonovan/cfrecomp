//! Online play plumbing: join codes, a STUN client, the handshake link that
//! GGRS runs over, and a lossy socket wrapper for local tests.
//!
//! UPnP port mapping is not included: the one maintained crate pulls in a
//! large URL and Unicode stack under a licence outside our list, and hole
//! punching covers most home routers.

pub mod code;
pub mod link;
pub mod lossy;
pub mod stun;

pub use code::{CodeError, JoinCode};
pub use link::{
    bind_any, host, join, lan_ipv4, random_key, ByeHandle, Connecting, Hello, Link, Status, PROTOCOL,
};
pub use lossy::Lossy;
pub use stun::{public_addr, STUN_SERVERS};
