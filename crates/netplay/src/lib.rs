//! Online play plumbing: join codes, a STUN client, router port mapping
//! (NAT-PMP, PCP and UPnP, written here with no dependencies), the
//! handshake link that GGRS runs over, and a lossy socket wrapper for local
//! tests.

pub mod code;
pub mod link;
pub mod lossy;
pub mod nostr;
pub mod portmap;
pub mod stun;

pub use code::{CodeError, JoinCode};
pub use link::{
    bind_any, host, join, lan_ipv4, random_key, ByeHandle, Connecting, Hello, Link, Status, PROTOCOL,
};
pub use lossy::Lossy;
pub use portmap::{map_udp, Mapping};
pub use stun::{keepalive, public_addr, STUN_SERVERS};
