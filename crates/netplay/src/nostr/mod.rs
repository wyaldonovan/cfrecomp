//! The online lobby's link to Nostr, a network of public relays: keys and
//! signed events, private messages (NIP-44), the relays themselves, and the
//! lobby protocol on top.

pub mod event;
#[cfg(any(test, feature = "fake-relay"))]
pub mod fake_relay;
pub mod lobby;
pub mod nip44;
pub mod pool;

pub use event::{Event, Keys, MAX_EVENT_BYTES};
pub use lobby::{LobbyNet, Note, Player, Signal, Status};
pub use pool::{Closing, Pool, RELAYS};
