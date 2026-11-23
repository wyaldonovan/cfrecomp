//! The lobby protocol over Nostr: who is online on this build
//! (presence), and challenges between two players (signals), with the
//! clock passed in so every timing rule can be tested.
//!
//! - Presence: kind 30078, tags `d` = LOBBY_D, `t` = the build,
//!   `expiration` two minutes ahead; content `{"name":..,"status":..}`.
//!   Sent on the first tick, every 60 s and at once on a change; `gone` on
//!   leaving. A player is listed until their presence expires by the local
//!   clock.
//! - Signals: kind 21078, tag `p` = the recipient, content NIP-44 v2
//!   encrypted JSON `{"type":..,"id":..}`. Ignored when made more than 60 s
//!   ago (by the local clock), from a hidden or unlisted player, or about a
//!   challenge the two do not share. At most 6 signals per sender per 10 s
//!   are opened (decrypted), the rest dropped unread; an accept is answered
//!   (with a cancel) only for a challenge of ours that ended lately, at
//!   most once per sender per 30 s, never for an id we did not make.
//! - Each tick takes in at most 64 events; the rest wait in the pool's
//!   bounded inbox (oldest dropped) for later ticks, so one frame never
//!   does unbounded work whatever strangers send.
//! - A challenge lapses after 30 s; while one is pending (either way) or
//!   the status is not Available, another is answered busy; crossed
//!   challenges keep the one from the lower public key; one challenge per
//!   sender per 10 s is looked at, the rest ignored.

use super::{nip44, Closing, Event, Keys, Pool};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};

/// The presence `d` tag: this game's lobby.
pub const LOBBY_D: &str = "clayfighter-sc-lobby";
pub const PRESENCE_KIND: u32 = 30078;
pub const SIGNAL_KIND: u32 = 21078;
/// Presence expires this long after it is made...
pub const PRESENCE_TTL: u64 = 120;
/// ...and is sent again this often.
pub const PRESENCE_REFRESH: u64 = 60;
/// An unanswered challenge counts as declined after this long.
pub const CHALLENGE_TIMEOUT: u64 = 30;
/// One challenge per sender per this long is looked at.
pub const CHALLENGE_GAP: u64 = 10;
/// Signals made longer ago than this are ignored.
pub const SIGNAL_MAX_AGE: u64 = 60;
/// Players listed at most.
pub const MAX_PLAYERS: usize = 200;
/// Players remembered at most (more are ignored until some expire; our
/// contacts are let in past it).
const MAX_KNOWN: usize = 1000;
/// Presence content longer than this is dropped unparsed (a real one is
/// about 60 bytes: a 16-character name and a status).
const PRESENCE_MAX: usize = 256;
/// Contacts remembered (the most recent kept).
const CONTACTS_MAX: usize = 64;
/// A peer's expiration further ahead than this is cut to it.
const MAX_AHEAD: u64 = 600;
/// Ids and codes longer than this are refused.
const MAX_ID: usize = 64;
const MAX_CODE: usize = 4096;
/// Accepted challenges end (`ChallengeGone`) this long after the accept:
/// the codes pass within seconds, and the game gives up connecting after
/// 30 s.
pub const ACTIVE_FOR: u64 = 60;
/// Signals opened per sender: a burst of this many, refilled at this many
/// per SIGNAL_WINDOW seconds (a token bucket, checked before decrypting).
const SIGNAL_BURST: u64 = 6;
const SIGNAL_WINDOW: u64 = 10;
/// Events taken in per tick at most.
const EVENTS_PER_TICK: usize = 64;
/// Our own challenges that ended, remembered for refusing a late accept.
const ENDED_MAX: usize = 32;
/// One refusal per sender per this long.
const REFUSE_GAP: u64 = 30;
/// Conversation keys kept (one ECDH per peer).
const CONV_MAX: usize = 256;
const NAME_MAX: usize = 16;
const NAME_MIN: usize = 3;

/// A player's status as the lobby shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Status {
    /// Idle in the lobby: may be challenged.
    #[serde(rename = "available")]
    Available,
    #[serde(rename = "in a match")]
    InMatch,
    #[serde(rename = "busy")]
    Busy,
}

impl Status {
    /// "available", "in a match" or "busy", as sent and shown.
    pub fn as_str(&self) -> &'static str {
        match self {
            Status::Available => "available",
            Status::InMatch => "in a match",
            Status::Busy => "busy",
        }
    }

    fn parse(s: &str) -> Option<Status> {
        [Status::Available, Status::InMatch, Status::Busy].into_iter().find(|x| x.as_str() == s)
    }
}

/// Another player in the lobby.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Player {
    /// Their public key, 64 hex digits.
    pub key: String,
    /// Cleaned: printable, at most 16 characters, "player" when nothing is left.
    pub name: String,
    /// "#" and the first four hex digits of the key, e.g. "#3f2a".
    pub tag: String,
    pub status: Status,
}

/// What two players say to each other, encrypted (`{"type":"challenge",..}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Signal {
    Challenge { id: String },
    Cancel { id: String },
    Accept { id: String },
    Decline {
        id: String,
        #[serde(default)]
        busy: bool,
    },
    HostCode { id: String, code: String },
    ReplyCode { id: String, code: String },
}

impl Signal {
    fn id(&self) -> &str {
        match self {
            Signal::Challenge { id }
            | Signal::Cancel { id }
            | Signal::Accept { id }
            | Signal::Decline { id, .. }
            | Signal::HostCode { id, .. }
            | Signal::ReplyCode { id, .. } => id,
        }
    }
}

/// What happened since the last tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// Someone challenges us; answer with `accept` or `decline`.
    Challenged { id: String, from: Player },
    /// Challenge `id` is over without a decline: cancelled, timed out,
    /// its player left or was hidden, a crossed challenge of ours that
    /// lost, an accepted one the other side gave up on, or an accepted one
    /// 60 s old (ACTIVE_FOR).
    ChallengeGone { id: String },
    /// Our challenge was accepted: send the host code.
    Accepted { id: String, by: Player },
    /// Our challenge was declined (or went unanswered for 30 s, or the
    /// player left).
    Declined { id: String, busy: bool },
    /// The host's code for accepted challenge `id`.
    HostCode { id: String, code: String },
    /// The joiner's reply code for accepted challenge `id`.
    ReplyCode { id: String, code: String },
}

/// What the lobby has done so far, counted: for tests that check the
/// work strangers can cause stays bounded.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Work {
    /// Events taken in from the relays.
    pub events: u64,
    /// Presence contents parsed.
    pub presences_parsed: u64,
    /// Signals decrypted (tried).
    pub decrypts: u64,
    /// Conversation keys worked out (an ECDH each).
    pub conversation_keys: u64,
    /// Events signed.
    pub signed: u64,
}

struct Seen {
    player: Player,
    expires: u64,
    created_at: u64,
}

struct Incoming {
    id: String,
    from: String,
    at: u64,
}

struct Outgoing {
    id: String,
    to: String,
    at: u64,
}

/// Characters that are not control characters but still hide or reorder
/// text: zero-width ones, direction overrides, the byte-order mark.
fn invisible(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

fn printable(c: char) -> bool {
    !c.is_control() && !invisible(c)
}

/// A peer's name made safe to show: printable characters only, trimmed,
/// at most 16 characters, "player" when nothing is left.
pub fn clean_name(s: &str) -> String {
    let kept: String = s.chars().filter(|c| printable(*c)).collect();
    let cut: String = kept.trim().chars().take(NAME_MAX).collect();
    let cut = cut.trim();
    if cut.is_empty() {
        "player".into()
    } else {
        cut.to_string()
    }
}

fn tag_of(key: &str) -> String {
    format!("#{}", key.get(..4).unwrap_or(key))
}

fn random_id() -> String {
    let mut b = [0u8; 8];
    getrandom::getrandom(&mut b).expect("the system's random numbers");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// One player's side of the lobby. Call `tick` often (every frame is fine):
/// it reads the relays and applies every timing rule at the `now` given
/// (Unix seconds); the other calls use the `now` of the last tick.
pub struct LobbyNet {
    keys: Keys,
    me: String,
    build: String,
    pool: Pool,
    name: String,
    status: Status,
    left: bool,
    now: u64,
    subscribed: bool,
    presence_sent: Option<u64>,
    presence_dirty: bool,
    last_created: u64,
    players: HashMap<String, Seen>,
    hidden: HashSet<String>,
    incoming: Vec<Incoming>,
    outgoing: Option<Outgoing>,
    /// Accepted challenges: id → the other player's key, and when.
    active: HashMap<String, (String, u64)>,
    last_challenge: HashMap<String, u64>,
    /// Per sender: signal tokens (in 1/SIGNAL_WINDOW units) and when counted.
    budget: HashMap<String, (u64, u64)>,
    /// Our challenges that ended lately: id and the player challenged.
    ended: VecDeque<(String, String)>,
    /// When each sender was last answered a refusal.
    refused: HashMap<String, u64>,
    /// Conversation keys by peer key.
    conv: HashMap<String, [u8; 32]>,
    /// Players we challenged or whose challenge we accepted, latest last.
    contacts: VecDeque<String>,
    /// Who said `gone`: its created_at, and when we heard it (kept
    /// MAX_AHEAD, at most MAX_KNOWN): an older presence from a slower
    /// relay does not list them again.
    gone: HashMap<String, (u64, u64)>,
    notes: Vec<Note>,
    work: Work,
}

impl LobbyNet {
    /// Joins on the first `tick`: subscribes, then sends presence.
    pub fn new(keys: Keys, build: String, pool: Pool) -> LobbyNet {
        LobbyNet {
            me: keys.public_hex(),
            keys,
            build,
            pool,
            name: String::new(),
            status: Status::Available,
            left: false,
            now: 0,
            subscribed: false,
            presence_sent: None,
            presence_dirty: true,
            last_created: 0,
            players: HashMap::new(),
            hidden: HashSet::new(),
            incoming: Vec::new(),
            outgoing: None,
            active: HashMap::new(),
            last_challenge: HashMap::new(),
            budget: HashMap::new(),
            ended: VecDeque::new(),
            refused: HashMap::new(),
            conv: HashMap::new(),
            contacts: VecDeque::new(),
            gone: HashMap::new(),
            notes: Vec::new(),
            work: Work::default(),
        }
    }

    /// Our public key (hex), as others see it.
    pub fn public_key(&self) -> String {
        self.me.clone()
    }

    /// Our name ("" until set; presence then says "player").
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 3 to 16 printable characters (trimmed); sent at once.
    pub fn set_name(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        let n = name.chars().count();
        if !(NAME_MIN..=NAME_MAX).contains(&n) {
            return Err(format!("A name is {NAME_MIN} to {NAME_MAX} characters."));
        }
        if !name.chars().all(printable) {
            return Err("A name has printable characters only.".into());
        }
        if self.name != name {
            self.name = name.to_string();
            self.presence_dirty = true;
        }
        Ok(())
    }

    /// Sent at once when it changes.
    pub fn set_status(&mut self, s: Status) {
        if self.status != s {
            self.status = s;
            self.presence_dirty = true;
        }
    }

    /// Never shows or hears from `key` again (until `set_hidden` says
    /// otherwise); a pending challenge with them ends.
    pub fn hide(&mut self, key: &str) {
        self.hidden.insert(key.to_string());
        self.forget(key, false);
    }

    /// Replaces the hidden keys (as saved in the settings).
    pub fn set_hidden(&mut self, keys: Vec<String>) {
        self.hidden = keys.into_iter().collect();
        let hidden: Vec<String> = self.hidden.iter().cloned().collect();
        for k in hidden {
            self.forget(&k, false);
        }
    }

    /// Everyone listed: players we have played or challenged first (our
    /// contacts: we challenged them, or accepted their challenge), then the
    /// available, then by name; never ourselves; at most 200.
    ///
    /// The limit: anyone can make keys for free, so without a server a
    /// stranger can fill the list (and the 1000 remembered) with made-up
    /// players and push real ones off it. Contacts are listed first and
    /// let in past the 1000, so people we know stay reachable; a real
    /// player we have never met can still be crowded out.
    pub fn players(&self) -> Vec<Player> {
        let mut v: Vec<(bool, Player)> =
            self.players.values().filter(|s| s.expires > self.now).map(|s| (!self.contacts.contains(&s.player.key), s.player.clone())).collect();
        v.sort_by(|(ca, a), (cb, b)| {
            ca.cmp(cb)
                .then_with(|| (a.status != Status::Available).cmp(&(b.status != Status::Available)))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.key.cmp(&b.key))
        });
        v.truncate(MAX_PLAYERS);
        v.into_iter().map(|(_, p)| p).collect()
    }

    /// Marks `key` as a contact (most recent last; the oldest forgotten).
    fn contact(&mut self, key: &str) {
        self.contacts.retain(|k| k != key);
        if self.contacts.len() >= CONTACTS_MAX {
            self.contacts.pop_front();
        }
        self.contacts.push_back(key.to_string());
    }

    fn listed(&self, key: &str) -> Option<&Player> {
        self.players.get(key).filter(|s| s.expires > self.now).map(|s| &s.player)
    }

    fn player_or_key(&self, key: &str) -> Player {
        self.listed(key).cloned().unwrap_or_else(|| Player {
            key: key.to_string(),
            name: "player".into(),
            tag: tag_of(key),
            status: Status::Busy,
        })
    }

    /// Challenges an available listed player; the id names the challenge
    /// in every later note.
    pub fn challenge(&mut self, key: &str) -> Result<String, String> {
        if self.left {
            return Err("Not in the lobby.".into());
        }
        let Some(p) = self.listed(key) else { return Err("That player is not in the lobby.".into()) };
        if p.status != Status::Available {
            return Err(format!("{} is {}.", p.name, p.status.as_str()));
        }
        if self.outgoing.is_some() {
            return Err("Already waiting for an answer.".into());
        }
        if self.incoming.iter().any(|c| c.from == key) {
            return Err("They are challenging you: answer them.".into());
        }
        let id = random_id();
        self.contact(key);
        self.send(key, Signal::Challenge { id: id.clone() });
        self.outgoing = Some(Outgoing { id: id.clone(), to: key.to_string(), at: self.now });
        Ok(id)
    }

    /// Withdraws our challenge `id`, before or after it was accepted.
    pub fn cancel(&mut self, id: &str) {
        if let Some(o) = self.outgoing.take_if(|o| o.id == id) {
            self.send(&o.to, Signal::Cancel { id: o.id.clone() });
            self.ended(o);
        } else if let Some((to, _)) = self.active.remove(id) {
            self.send(&to, Signal::Cancel { id: id.to_string() });
        }
    }

    /// Accepts challenge `id` if it is still pending (tick ends it at 30 s;
    /// a challenger that gave up refuses a late accept with a cancel).
    pub fn accept(&mut self, id: &str) -> Result<(), String> {
        let Some(i) = self.incoming.iter().position(|c| c.id == id) else {
            return Err("That challenge is no longer open.".into());
        };
        // A lapsed one is already gone: tick removes it at 30 s.
        let c = self.incoming.remove(i);
        self.contact(&c.from);
        self.send(&c.from, Signal::Accept { id: c.id.clone() });
        self.active.insert(c.id, (c.from, self.now));
        Ok(())
    }

    /// Declines challenge `id` (or backs out of one accepted).
    pub fn decline(&mut self, id: &str) {
        if let Some(i) = self.incoming.iter().position(|c| c.id == id) {
            let c = self.incoming.remove(i);
            self.send(&c.from, Signal::Decline { id: c.id, busy: false });
        } else if let Some((to, _)) = self.active.remove(id) {
            self.send(&to, Signal::Cancel { id: id.to_string() });
        }
    }

    /// Ends challenge `id` whatever its state and forgets it, telling the
    /// other player (a cancel, or a decline for one we were sent): for the
    /// game when the connection after an accept times out or is replaced.
    /// No note follows; an id that is over already sends nothing.
    pub fn end_challenge(&mut self, id: &str) {
        if let Some(i) = self.incoming.iter().position(|c| c.id == id) {
            let c = self.incoming.remove(i);
            self.send(&c.from, Signal::Decline { id: c.id, busy: false });
        } else {
            self.cancel(id);
        }
    }

    /// Sends `s` to `to`, encrypted (the codes go this way).
    pub fn send(&mut self, to: &str, s: Signal) {
        let Ok(plain) = serde_json::to_string(&s) else { return };
        let Some(conv) = self.conversation(to) else { return };
        let mut nonce = [0u8; 32];
        getrandom::getrandom(&mut nonce).expect("the system's random numbers");
        let Ok(secret) = nip44::encrypt_with(&conv, &plain, &nonce) else { return };
        self.work.signed += 1;
        let e = Event::sign(&self.keys, SIGNAL_KIND, vec![vec!["p".into(), to.to_string()]], secret, self.now);
        self.pool.publish(&e);
    }

    /// Leaves for good: says `gone`, ends every challenge. A new LobbyNet
    /// joins again.
    pub fn leave(&mut self) {
        if self.left {
            return;
        }
        if let Some(o) = self.outgoing.take() {
            self.send(&o.to, Signal::Cancel { id: o.id });
        }
        for c in std::mem::take(&mut self.incoming) {
            self.send(&c.from, Signal::Decline { id: c.id, busy: false });
        }
        for (id, (to, _)) in std::mem::take(&mut self.active) {
            self.send(&to, Signal::Cancel { id });
        }
        if self.subscribed {
            self.publish_presence("gone");
        }
        self.left = true;
    }

    /// Leaves and returns at once: what is queued (the `gone` too) is sent
    /// in the background, a second at most, and the relay threads stopped.
    /// A caller about to exit the process can `wait` on the result so the
    /// `gone` gets out.
    pub fn shutdown(mut self) -> Closing {
        self.leave();
        self.pool.shutdown()
    }

    #[doc(hidden)]
    pub fn work(&self) -> Work {
        self.work
    }

    /// Relays connected now; 0 means the lobby cannot be reached.
    pub fn relays_connected(&self) -> usize {
        self.pool.connected()
    }

    /// Reads the relays and applies the rules at `now` (Unix seconds; it
    /// never goes back).
    pub fn tick(&mut self, now: u64) -> Vec<Note> {
        self.now = self.now.max(now);
        let now = self.now;
        if !self.subscribed && !self.left {
            // Signals first: once presence comes back, signals reach us too.
            self.pool.subscribe("lobby-signals", json!({"kinds": [SIGNAL_KIND], "#p": [self.me], "since": now.saturating_sub(SIGNAL_MAX_AGE)}));
            self.pool.subscribe("lobby-presence", json!({"kinds": [PRESENCE_KIND], "#d": [LOBBY_D], "#t": [self.build], "limit": MAX_KNOWN}));
            self.subscribed = true;
        }
        if !self.left && (self.presence_dirty || self.presence_sent.is_none_or(|t| now >= t + PRESENCE_REFRESH)) {
            self.publish_presence(self.status.as_str());
        }
        for e in self.pool.poll_max(EVENTS_PER_TICK) {
            self.work.events += 1;
            if !self.left {
                self.receive(e);
            }
        }
        let expired: Vec<String> = self.players.iter().filter(|(_, s)| s.expires <= now).map(|(k, _)| k.clone()).collect();
        for k in expired {
            self.forget(&k, true);
        }
        let (lapsed, open): (Vec<Incoming>, Vec<Incoming>) = std::mem::take(&mut self.incoming).into_iter().partition(|c| now >= c.at + CHALLENGE_TIMEOUT);
        self.incoming = open;
        for c in lapsed {
            self.send(&c.from, Signal::Decline { id: c.id.clone(), busy: false });
            self.notes.push(Note::ChallengeGone { id: c.id });
        }
        if let Some(o) = self.outgoing.take_if(|o| now >= o.at + CHALLENGE_TIMEOUT) {
            self.send(&o.to, Signal::Cancel { id: o.id.clone() });
            self.notes.push(Note::Declined { id: o.id.clone(), busy: false });
            self.ended(o);
        }
        let over: Vec<String> = self.active.iter().filter(|(_, (_, at))| now >= *at + ACTIVE_FOR).map(|(id, _)| id.clone()).collect();
        for id in over {
            self.active.remove(&id);
            self.notes.push(Note::ChallengeGone { id });
        }
        self.last_challenge.retain(|_, at| now < *at + CHALLENGE_GAP);
        self.refused.retain(|_, at| now < *at + REFUSE_GAP);
        self.gone.retain(|_, (_, at)| now < *at + MAX_AHEAD);
        self.budget.retain(|_, (tokens, at)| *tokens + now.saturating_sub(*at) * SIGNAL_BURST < SIGNAL_BURST * SIGNAL_WINDOW);
        std::mem::take(&mut self.notes)
    }

    /// Remembers our challenge `o` as ended, for refusing a late accept.
    fn ended(&mut self, o: Outgoing) {
        if self.ended.len() >= ENDED_MAX {
            self.ended.pop_front();
        }
        self.ended.push_back((o.id, o.to));
    }

    /// The conversation key with `key`, worked out once and kept.
    fn conversation(&mut self, key: &str) -> Option<[u8; 32]> {
        if let Some(c) = self.conv.get(key) {
            return Some(*c);
        }
        self.work.conversation_keys += 1;
        let c = nip44::conversation_key(&self.keys, key).ok()?;
        if self.conv.len() >= CONV_MAX {
            if let Some(k) = self.conv.keys().next().cloned() {
                self.conv.remove(&k);
            }
        }
        self.conv.insert(key.to_string(), c);
        Some(c)
    }

    /// Takes one signal from `from` out of their budget; false when it is
    /// spent (the signal is then dropped unread).
    fn spend(&mut self, from: &str) -> bool {
        const FULL: u64 = SIGNAL_BURST * SIGNAL_WINDOW;
        let now = self.now;
        if !self.budget.contains_key(from) {
            self.budget.insert(from.to_string(), (FULL, now));
        }
        let Some(b) = self.budget.get_mut(from) else { return false };
        b.0 = (b.0 + now.saturating_sub(b.1) * SIGNAL_BURST).min(FULL);
        b.1 = now;
        if b.0 < SIGNAL_WINDOW {
            return false;
        }
        b.0 -= SIGNAL_WINDOW;
        true
    }

    fn publish_presence(&mut self, status: &str) {
        let created = self.now.max(self.last_created + 1);
        self.last_created = created;
        let name = if self.name.is_empty() { "player" } else { &self.name };
        let content = json!({"name": name, "status": status}).to_string();
        let tags = vec![
            vec!["d".into(), LOBBY_D.into()],
            vec!["t".into(), self.build.clone()],
            vec!["expiration".into(), (created + PRESENCE_TTL).to_string()],
        ];
        self.work.signed += 1;
        self.pool.publish(&Event::sign(&self.keys, PRESENCE_KIND, tags, content, created));
        self.presence_sent = Some(self.now);
        self.presence_dirty = false;
    }

    /// Drops `key` from the list and ends any challenge with them.
    fn forget(&mut self, key: &str, left: bool) {
        self.players.remove(key);
        let (gone, keep): (Vec<Incoming>, Vec<Incoming>) = std::mem::take(&mut self.incoming).into_iter().partition(|c| c.from == key);
        self.incoming = keep;
        for c in gone {
            self.notes.push(Note::ChallengeGone { id: c.id });
        }
        if let Some(o) = self.outgoing.take_if(|o| o.to == key) {
            if !left {
                self.send(&o.to, Signal::Cancel { id: o.id.clone() });
            }
            self.notes.push(Note::Declined { id: o.id.clone(), busy: false });
            self.ended(o);
        }
        let ids: Vec<String> = self.active.iter().filter(|(_, (k, _))| k == key).map(|(id, _)| id.clone()).collect();
        for id in ids {
            self.active.remove(&id);
            self.notes.push(Note::ChallengeGone { id });
        }
    }

    fn receive(&mut self, e: Event) {
        if e.pubkey == self.me || self.hidden.contains(&e.pubkey) {
            return;
        }
        match e.kind {
            PRESENCE_KIND => self.presence(e),
            SIGNAL_KIND => self.signal(e),
            _ => {}
        }
    }

    fn presence(&mut self, e: Event) {
        if e.tag("d") != Some(LOBBY_D) || e.tag("t") != Some(self.build.as_str()) {
            return;
        }
        let Some(expires) = e.tag("expiration").and_then(|x| x.parse::<u64>().ok()) else { return };
        if self.players.get(&e.pubkey).is_some_and(|s| s.created_at > e.created_at) {
            return; // an older presence than the one we have
        }
        if self.gone.get(&e.pubkey).is_some_and(|(c, _)| e.created_at <= *c) {
            return; // made before they said gone
        }
        if e.content.len() > PRESENCE_MAX {
            return; // not one of ours: never parsed
        }
        if !self.players.contains_key(&e.pubkey) && self.players.len() >= MAX_KNOWN && !self.contacts.contains(&e.pubkey) {
            return; // full: a new player is not even parsed
        }
        self.work.presences_parsed += 1;
        let Ok(Value::Object(c)) = serde_json::from_str::<Value>(&e.content) else { return };
        let Some(status) = c.get("status").and_then(Value::as_str) else { return };
        if status == "gone" {
            if self.gone.len() < MAX_KNOWN || self.gone.contains_key(&e.pubkey) {
                self.gone.insert(e.pubkey.clone(), (e.created_at, self.now));
            }
            if self.players.contains_key(&e.pubkey) {
                self.forget(&e.pubkey, true);
            }
            return;
        }
        let Some(status) = Status::parse(status) else { return };
        if expires <= self.now {
            return;
        }
        let name = clean_name(c.get("name").and_then(Value::as_str).unwrap_or(""));
        let player = Player { tag: tag_of(&e.pubkey), key: e.pubkey.clone(), name, status };
        let expires = expires.min(self.now + MAX_AHEAD);
        self.players.insert(e.pubkey, Seen { player, expires, created_at: e.created_at });
    }

    fn signal(&mut self, e: Event) {
        if !e.tags.iter().any(|t| t.first().map(String::as_str) == Some("p") && t.get(1) == Some(&self.me)) {
            return;
        }
        if e.created_at.saturating_add(SIGNAL_MAX_AGE) < self.now {
            return; // stale
        }
        if self.listed(&e.pubkey).is_none() {
            return; // not on this build, or gone
        }
        if !self.spend(&e.pubkey) {
            return; // over this sender's budget: dropped unread
        }
        let Some(conv) = self.conversation(&e.pubkey) else { return };
        self.work.decrypts += 1;
        let Ok(plain) = nip44::decrypt_with(&conv, &e.content) else { return };
        let Ok(s) = serde_json::from_str::<Signal>(&plain) else { return };
        if s.id().is_empty() || s.id().len() > MAX_ID {
            return;
        }
        let from = e.pubkey;
        let is_active = |me: &Self, id: &str| me.active.get(id).is_some_and(|(k, _)| *k == from);
        match s {
            Signal::Challenge { id } => self.challenged(id, from),
            Signal::Accept { id } => {
                if let Some(o) = self.outgoing.take_if(|o| o.id == id && o.to == from) {
                    self.active.insert(o.id.clone(), (from.clone(), self.now));
                    let by = self.player_or_key(&from);
                    self.notes.push(Note::Accepted { id: o.id, by });
                } else if !is_active(self, &id)
                    && self.ended.iter().any(|(i, k)| *i == id && *k == from)
                    && !self.refused.contains_key(&from)
                {
                    // Too late: ours, but we gave up. Refuse it, so they do
                    // not wait on it (an id never ours gets no answer).
                    self.refused.insert(from.clone(), self.now);
                    self.send(&from, Signal::Cancel { id });
                }
            }
            Signal::Decline { id, busy } => {
                if let Some(o) = self.outgoing.take_if(|o| o.id == id && o.to == from) {
                    self.notes.push(Note::Declined { id: o.id, busy });
                } else if is_active(self, &id) {
                    self.active.remove(&id);
                    self.notes.push(Note::ChallengeGone { id });
                }
            }
            Signal::Cancel { id } => {
                if let Some(i) = self.incoming.iter().position(|c| c.id == id && c.from == from) {
                    self.incoming.remove(i);
                    self.notes.push(Note::ChallengeGone { id });
                } else if is_active(self, &id) {
                    self.active.remove(&id);
                    self.notes.push(Note::ChallengeGone { id });
                }
            }
            Signal::HostCode { id, code } => {
                if is_active(self, &id) && code.len() <= MAX_CODE {
                    self.notes.push(Note::HostCode { id, code });
                }
            }
            Signal::ReplyCode { id, code } => {
                if is_active(self, &id) && code.len() <= MAX_CODE {
                    self.notes.push(Note::ReplyCode { id, code });
                }
            }
        }
    }

    fn challenged(&mut self, id: String, from: String) {
        if self.last_challenge.get(&from).is_some_and(|at| self.now < at + CHALLENGE_GAP) {
            return; // one per sender per 10 s
        }
        self.last_challenge.insert(from.clone(), self.now);
        if self.incoming.iter().any(|c| c.id == id) || self.active.contains_key(&id) {
            return;
        }
        let mut crossed = false;
        if let Some(o) = self.outgoing.as_ref().filter(|o| o.to == from) {
            if self.me < from {
                return; // ours stands; they drop theirs when ours arrives
            }
            self.notes.push(Note::ChallengeGone { id: o.id.clone() });
            if let Some(o) = self.outgoing.take() {
                self.ended(o);
            }
            crossed = true;
        }
        if !crossed && (self.status != Status::Available || !self.incoming.is_empty() || self.outgoing.is_some()) {
            self.send(&from, Signal::Decline { id, busy: true });
            return;
        }
        let p = self.player_or_key(&from);
        self.incoming.push(Incoming { id: id.clone(), from, at: self.now });
        self.notes.push(Note::Challenged { id, from: p });
    }
}
