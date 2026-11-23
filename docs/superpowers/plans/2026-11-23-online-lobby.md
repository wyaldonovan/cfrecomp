# Online Lobby Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Esc → Online shows the players online on the same build; a player challenges one, the other accepts on the Online page, and the two connect automatically into the existing rollback session (challenger player 1 left, challenged player 2 right).

**Architecture:** A Nostr client in `netplay::nostr` (events, BIP-340 signatures, NIP-44 v2 encryption, a pool of WebSocket relays on background threads) and a pure lobby protocol on top of it (`netplay::nostr::lobby`: presence, challenges, signalling, with an injectable clock). `cfgame::lobby::Lobby` gains the Players list and drives the existing host/join with codes passed through encrypted signals instead of the clipboard; sessions, rematch and power-on restart are unchanged.

**Tech Stack:** Rust 1.88; tungstenite 0.30 + native-tls (Windows TLS); k256 (schnorr, ecdh); sha2; chacha20, hkdf, hmac (NIP-44 v2); serde_json; GGRS sessions as today.

**Spec:** `docs/superpowers/specs/2026-11-23-lobby-design.md` (follows `2026-11-23-online-design.md`).

## Global Constraints

- Rust 1.88, never upgraded; resolver 3; new crates MIT/Apache/BSD/zlib only; Windows-only game.
- Nothing from the ROM in the repository or the package.
- Relays: `wss://nos.lol`, `wss://relay.primal.net`, `wss://offchain.pub`, `wss://relay.nostr.net` (live check: relay.damus.io refused with HTTP 503), replaceable by a list in the settings file.
- Presence: kind 30078, tag `d` = `clayfighter-sc-lobby`, tag `t` = the build ID (`env!("CFGAME_BUILD")`), NIP-40 `expiration` now + 120 s, sent on opening and every 60 s and on status change; status `gone` on leaving.
- Signals: kind 21078 (ephemeral), tag `p` = recipient, content NIP-44 v2 encrypted JSON.
- Names: 3 to 16 printable characters; shown with `#` + first 4 hex digits of the public key.
- Statuses: `available` (idle in the lobby only), `in a match`, `busy`. Only available players can be challenged.
- Challenge: answered only on the Online page; 30 s timeout = declined; a second pending challenge is answered `busy`; crossed challenges: the challenge from the lower public key (hex compare) stands.
- At most one shown challenge per sender per 10 s; at most 200 listed players; every event's id and signature checked before use; hidden keys ignored.
- Lobby only with the known good USA dump (`Rom::is_known_good()`).
- The challenger prepares hosting (port map / STUN) when sending the challenge; the mapping is kept until shutdown as today.
- Every match is the existing GGRS rollback session (`online::Session`).
- Never open windows or send key presses on the user's desktop in tests; network tests use loopback; the only live-network step is Task 1's relay check.

## Review Focus

1. A relay that drops mid-session or never answers: the list keeps working from the other relays and the Players tab says "relays unreachable" only when none is connected. (Task 4: `pool_survives_a_dead_relay`.)
2. A player who closes the game without leaving (no `gone`): disappears when the presence expires, not before. (Task 5: `presence_expires_without_gone`.)
3. Accepting while playing offline: the game restarts from power-on only when the session starts, and a challenge that lapses while the page is closed is declined, not accepted later. (Task 5: `late_accept_after_timeout_is_refused`.)
4. Clock skew between players (a peer's `created_at` minutes off): presence still counts by expiration relative to the local clock; signals older than 60 s are ignored. (Task 5: `stale_signals_are_ignored`.)
5. Hostile content: a 1 MB event, a name with control characters or 10 000 characters, an invalid signature, a NIP-44 payload that fails its MAC: dropped without panic. (Task 2 and Task 5 fuzz tests.)

---

### Task 1: Live relay check

**Files:**
- Create: `crates/netplay/examples/relay_probe.rs` (kept; documents and re-runs the check)

**Interfaces:**
- Consumes: nothing (uses tungstenite directly).
- Produces: a ledger note of which relays accept kind 30078 with `#d`/`#t` filters and ephemeral kind 21078 with `#p`; any refusing relay is replaced in the constants of Task 4.

- [ ] **Step 1:** Add dev-dependencies (tungstenite with `native-tls`, k256 with `schnorr`, sha2, serde_json, getrandom) and write the probe: throwaway key, publish one presence (content `{"name":"probe","status":"gone"}`, expiration now + 60 s) and one ephemeral signal to itself, subscribe with the exact filters of Task 5, wait up to 10 s per relay, print accepted / OK message / echoed back.
- [ ] **Step 2:** Run: `cargo run -p netplay --example relay_probe`. Expected: each relay listed with OK and both events read back. Replace refusing relays (candidates: `wss://relay.nostr.net`, `wss://nostr.mom`, `wss://relay.snort.social`) and rerun until four accept.
- [ ] **Step 3:** Commit `feat(netplay): live relay probe for the lobby` with the results in the message.

### Task 2: Nostr events, signatures, NIP-44

**Files:**
- Create: `crates/netplay/src/nostr/mod.rs`, `crates/netplay/src/nostr/event.rs`, `crates/netplay/src/nostr/nip44.rs`
- Test: `crates/netplay/tests/nostr_vectors.rs` with vendored vectors in `crates/netplay/tests/data/` (NIP-01 example events, BIP-340 test vectors CSV rows, NIP-44 v2 `nip44.vectors.json` valid + invalid subsets)
- Modify: `crates/netplay/Cargo.toml`, `crates/netplay/src/lib.rs`

**Interfaces:**
- Produces:
  - `pub struct Keys` with `generate() -> Keys`, `from_secret_hex(&str) -> Result<Keys, String>`, `secret_hex(&self) -> String`, `public_hex(&self) -> String` (x-only, 64 hex).
  - `pub struct Event { pub id: String, pub pubkey: String, pub created_at: u64, pub kind: u32, pub tags: Vec<Vec<String>>, pub content: String, pub sig: String }` (serde, NIP-01 field names).
  - `Event::sign(keys: &Keys, kind: u32, tags: Vec<Vec<String>>, content: String, created_at: u64) -> Event`; `Event::verify(&self) -> bool` (recomputes id from the NIP-01 serialization `[0,pubkey,created_at,kind,tags,content]` and checks the Schnorr signature); `Event::tag(&self, name: &str) -> Option<&str>`.
  - `nip44::encrypt(sender: &Keys, recipient_pub_hex: &str, plaintext: &str) -> Result<String, String>`; `nip44::decrypt(recipient: &Keys, sender_pub_hex: &str, payload: &str) -> Result<String, String>` (v2: ECDH x-coordinate, HKDF-extract with salt `nip44-v2`, per-message HKDF-expand, ChaCha20, HMAC-SHA256 over nonce||ciphertext, padding as the spec).
  - Limits: `pub const MAX_EVENT_BYTES: usize = 65536`.

- [ ] **Step 1:** Tests: `event_ids_match_nip01_examples`, `bip340_vectors_verify` (valid rows true, invalid rows false), `signed_events_verify_and_tampering_breaks_them` (change content, a tag, created_at → `verify()` false), `nip44_valid_vectors_round_trip` (conversation key, message keys and payloads equal the vectors), `nip44_invalid_vectors_are_refused` (every invalid vector returns Err, never panics), `fuzz_event_json_never_panics` (100k mutated/random JSON strings into `serde_json::from_str::<Event>` then `verify`).
- [ ] **Step 2:** Run `cargo test -p netplay --test nostr_vectors`. Expected: fails to compile (module missing).
- [ ] **Step 3:** Implement as the Interfaces block.
- [ ] **Step 4:** Run again. Expected: all pass; `cargo clippy -p netplay --all-targets` clean.
- [ ] **Step 5:** Commit `feat(netplay): Nostr events, BIP-340 signatures and NIP-44 v2`.

### Task 3: A fake relay for tests

**Files:**
- Create: `crates/netplay/src/nostr/fake_relay.rs` behind `#[cfg(any(test, feature = "fake-relay"))]`, feature `fake-relay` in `crates/netplay/Cargo.toml` (cfgame's tests enable it as a dev-dependency feature)

**Interfaces:**
- Produces: `pub struct FakeRelay` with `start() -> FakeRelay` (plain `ws://127.0.0.1:<port>`), `url(&self) -> String`, `stop(self)`, `drop_connections(&self)` (simulates a relay falling over), `events(&self) -> Vec<Event>` (what it stored). Behaviour: NIP-01 `EVENT` → `OK`, stores replaceable kinds (30000–39999 by `pubkey`+`kind`+`d`), forwards ephemeral kinds (20000–29999) without storing, `REQ` with `kinds`, `authors`, `#d`, `#t`, `#p`, `since`, `limit` → stored matches then `EOSE`, then live matches; `CLOSE`; honours NIP-40 expiration on stored events.

- [ ] **Step 1:** Tests in the module: `stores_replaceable_and_forwards_ephemeral`, `filters_by_tags`, `expired_events_are_not_served`.
- [ ] **Step 2–4:** Fail, implement (tungstenite server, one thread per connection), pass.
- [ ] **Step 5:** Commit `test(netplay): a fake Nostr relay for loopback tests`.

### Task 4: The relay pool

**Files:**
- Create: `crates/netplay/src/nostr/pool.rs`
- Test: `crates/netplay/tests/nostr_pool.rs`

**Interfaces:**
- Consumes: Task 2 `Event`; Task 3 `FakeRelay` in tests.
- Produces:
  - `pub const RELAYS: &[&str] = &[...]` (Task 1's accepted four).
  - `pub struct Pool` with `connect(urls: &[String]) -> Pool` (one thread per relay: connect, resend subscriptions after reconnect, backoff 1 s doubling to 30 s), `publish(&self, e: &Event)`, `subscribe(&self, id: &str, filters: serde_json::Value)`, `poll(&self) -> Vec<Event>` (new events from any relay, each id once, oversized or unverifiable ones dropped), `connected(&self) -> usize`, `shutdown(self)`.

- [ ] **Step 1:** Tests: `events_from_two_relays_are_merged_once`, `pool_survives_a_dead_relay` (one fake relay stopped: publish/poll still work through the other; `connected()` drops to 1), `subscriptions_return_after_a_reconnect` (`drop_connections` then a new event still arrives), `unverifiable_events_are_dropped`.
- [ ] **Step 2–4:** Fail, implement, pass.
- [ ] **Step 5:** Commit `feat(netplay): a pool of Nostr relays`.

### Task 5: The lobby protocol

**Files:**
- Create: `crates/netplay/src/nostr/lobby.rs`
- Test: `crates/netplay/tests/nostr_lobby.rs`

**Interfaces:**
- Consumes: Tasks 2–4.
- Produces:
  - `pub enum Status { Available, InMatch, Busy }`; `pub struct Player { pub key: String, pub name: String, pub tag: String /* "#3f2a" */, pub status: Status }`.
  - `pub enum Signal { Challenge { id: String }, Cancel { id: String }, Accept { id: String }, Decline { id: String, busy: bool }, HostCode { id: String, code: String }, ReplyCode { id: String, code: String } }` (serde JSON with `"type"` tag).
  - `pub enum Note { Challenged { id: String, from: Player }, ChallengeGone { id: String } /* cancelled or timed out */, Accepted { id: String, by: Player }, Declined { id: String, busy: bool }, HostCode { id: String, code: String }, ReplyCode { id: String, code: String } }`.
  - `pub struct LobbyNet` with `new(keys: Keys, build: String, pool: Pool) -> LobbyNet`, `set_name(&mut self, name: &str) -> Result<(), String>` (3–16 printable), `set_status(&mut self, s: Status)`, `hide(&mut self, key: &str)`, `set_hidden(&mut self, keys: Vec<String>)`, `players(&self) -> Vec<Player>` (available first, then by name; never self; at most 200), `challenge(&mut self, key: &str) -> Result<String /* id */, String>`, `cancel(&mut self, id: &str)`, `accept(&mut self, id: &str) -> Result<(), String>`, `decline(&mut self, id: &str)`, `send(&mut self, to: &str, s: Signal)`, `tick(&mut self, now: u64) -> Vec<Note>` (presence refresh every 60 s, expiry, 30 s challenge timeouts, rate limit, crossed challenges), `leave(&mut self)` (status gone), `relays_connected(&self) -> usize`.
  - Rules exactly as Global Constraints (presence kind/tags/expiry, signals kind/`p`/NIP-44, one challenge per sender per 10 s, crossed challenges, signals older than 60 s ignored, names sanitised).

- [ ] **Step 1:** Tests (two or three `LobbyNet`s on one `FakeRelay`, explicit `now`): `players_see_each_other_with_name_and_tag`, `other_builds_are_not_listed`, `presence_expires_without_gone`, `gone_removes_at_once`, `challenge_accept_and_codes_pass_encrypted` (the fake relay's stored/forwarded content never contains the code text), `decline_cancel_and_timeout`, `a_second_challenge_is_answered_busy`, `crossed_challenges_keep_the_lower_key`, `one_challenge_per_ten_seconds_per_sender`, `hidden_players_are_ignored`, `stale_signals_are_ignored`, `late_accept_after_timeout_is_refused`, `hostile_names_are_cleaned` (control chars stripped, cut to 16), `fuzz_lobby_events_never_panic` (random signed events of both kinds and random encrypted payloads).
- [ ] **Step 2–4:** Fail, implement, pass.
- [ ] **Step 5:** Commit `feat(netplay): the lobby protocol over Nostr`.

### Task 6: The game lobby: players, challenges, automatic connection

**Files:**
- Modify: `crates/cfgame/src/lobby.rs`, `crates/cfgame/src/settings.rs`
- Test: `crates/cfgame/tests/lobby.rs`, `crates/cfgame/tests/settings.rs`

**Interfaces:**
- Consumes: Task 5 `LobbyNet`, `Player`, `Note`, `Signal`, `Status`; existing `Lobby` (host_with/join_with internals, `begin`, sessions).
- Produces:
  - Settings: `pub struct Players { pub name: String, pub key: String /* secret hex, made on first use */, pub hidden: Vec<String>, pub relays: Vec<String> /* empty = RELAYS */ }` as `settings.players`.
  - `Lobby` gains: `enter_lobby(&mut self, net: LobbyNet)` (also via `enter_lobby_default(settings)` making the pool from settings), `leave_lobby(&mut self)`, `players(&self) -> Vec<Player>`, `challenge(&mut self, key: &str) -> Result<(), String>`, `cancel_challenge(&mut self)`, `accept(&mut self, id: &str) -> Result<(), String>`, `decline(&mut self, id: &str)`, `incoming(&self) -> Vec<(String /* id */, Player, u64 /* seconds left */)>`, `outgoing(&self) -> Option<(Player, u64)>`, `relays_connected(&self) -> usize`, `rom_ok(&mut self, known_good: bool)`.
  - Flow: challenge → prepare hosting at once (existing `prepare_host`) → on `Accepted` send `HostCode` → the challenged side on `HostCode` starts `join_with` using the code and sends `ReplyCode` from its prepared joiner → the host on `ReplyCode` calls `add_reply` → existing `poll` starts the session (challenger `Role::Host`, challenged `Role::Join`). Status follows state (Available only when Off and idle; InMatch while Playing; Busy otherwise); `leave` on shutdown.
  - `View::Players { name: String, players: Vec<Player>, incoming: Vec<(String, Player, u64)>, outgoing: Option<(Player, u64)>, relays: usize, note: Option<String> }` when in the lobby and idle; the existing views otherwise; an incoming challenge also exposed as `pub fn notice(&self) -> Option<String>` ("Bob #3f2a challenges you: Esc, then Online, to answer (25 s)").

- [ ] **Step 1:** Tests over a `FakeRelay` and loopback (`host_with`/`join_with` loopback preparers as the existing tests do): `a_challenge_accepted_starts_a_session_with_the_challenger_as_host` (`until_both_start` returns `(Role::Host, Role::Join)` for challenger, challenged), `declined_and_timed_out_challenges_leave_both_available`, `in_a_match_shows_in_a_match_and_cannot_be_challenged`, `notice_counts_down_and_clears_on_answer`, `only_the_known_good_rom_enters_the_lobby`; settings `players_settings_default_save_and_check` (name empty, key made once and kept, bad relay URL falls back with a notice).
- [ ] **Step 2–4:** Fail, implement, pass.
- [ ] **Step 5:** Commit `feat(cfgame): challenge players from the lobby`.

### Task 7: The Players tab, the notice, the window

**Files:**
- Modify: `crates/cfgame/src/overlay.rs`, `crates/cfgame/src/window.rs`
- Test: `crates/cfgame/tests/overlay.rs`

**Interfaces:**
- Consumes: Task 6 `View::Players`, `Lobby::notice`, the new `Lobby` methods.
- Produces: `MenuAction::{EnterLobby, LeaveLobby, SetName(String), Challenge(String), CancelChallenge, Accept(String), Decline(String), Hide(String)}`; the Online page opens on Players (name field first time, list rows "Name #tag  status  [Challenge] [Hide]", incoming challenges with Accept / Decline and "Accepting restarts your game for the match", outgoing "Waiting for Name..." with Cancel, "Could not reach the lobby servers" when `relays == 0`) with "Play a friend with a code" below (today's Host / Join); the notice drawn top-centre each frame while the menu is closed, never taking input; Online page entry calls `EnterLobby`.

- [ ] **Step 1:** Test: `the_online_page_lists_players_and_challenges` (headless egui run of `Menu::ui` with a `View::Players` holding two players and one incoming challenge: labels "Bob #3f2a", "Challenge", "Accept", "Decline" are present; clicking Challenge yields `MenuAction::Challenge(key)`), and update the main-menu label test if it changes.
- [ ] **Step 2–4:** Fail, implement, pass. Build release; no window is opened in tests.
- [ ] **Step 5:** Commit `feat(cfgame): the Players tab and challenge notice`.

### Task 8: Proof end to end, docs, package

**Files:**
- Modify: `crates/cfgame/src/main.rs` (headless `--lobby <name>` and `--challenge <name>` with `--relay <url>`), `README.md`, `dist/README.txt`
- Test: `crates/cfgame/tests/online.rs` (ROM, ignored)

- [ ] **Step 1:** ROM test `two_games_meet_in_the_lobby_and_play` (two machines, a `FakeRelay`, loopback preparers: challenge, accept, codes pass, the session starts, both play the scripted VS match to the fight and agree at every confirmed frame).
- [ ] **Step 2:** Headless: two processes against a fake relay started by a tiny test binary or the test above; run once with `CF_ROM` and compare checksums as for `--host/--join`.
- [ ] **Step 3:** README and player read-me: the Players tab, challenges, privacy (names public, addresses only to the opponent), relays.
- [ ] **Step 4:** Run the full suite (non-ROM) and the ROM online tests; package with `python tools/package.py` after committing.
- [ ] **Step 5:** Commit `feat: online lobby` and rebuild the package.
