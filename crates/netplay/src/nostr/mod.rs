//! The online lobby's link to Nostr, a network of public relays: keys and
//! signed events, private messages (NIP-44), the relays themselves, and the
//! lobby protocol on top.

pub mod event;
pub mod nip44;

pub use event::{Event, Keys};
