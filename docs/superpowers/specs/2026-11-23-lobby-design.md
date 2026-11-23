# Online lobby: a list of players to challenge

Date: 2026-11-23. Follows the online design (`2026-11-23-online-design.md`).

## Intent

The user wants Online to show who else is online so players can challenge
each other, instead of trading codes by hand. The person challenged plays
player 2 (right side), the challenger player 1 (left). Every match runs on
the existing rollback netcode (GGRS): the lobby only finds and connects two
players.

## Goals, non-goals, anti-goals

- Goals: a live list of players running the same build, each with a status
  (available / in a match); Challenge, Accept, Decline; on accept the two
  connect and play automatically with no codes to copy; the code-based
  Host/Join stays for playing a friend directly.
- Non-goals: chat, rankings, accounts, spectating, matchmaking by skill,
  friends lists.
- Anti-goals: anyone's internet address visible to strangers; a server we
  must run; a stranger able to spam, impersonate, crash or hang a player;
  matches without rollback.

## Approaches (the user chose public Nostr relays)

- **Public Nostr relays (chosen).** Free relays anyone may use; the games
  publish signed presence and exchange challenges through them. No server
  of ours. Names are public to players of the same build; addresses are
  only ever sent encrypted to the opponent.
- BitTorrent DHT: fully peer to peer, but slow to fill and exposes every
  lobby member's address.
- A server of our own: most reliable, but the user does not want to run
  one.

## What the player sees

- **Esc → Online** opens on **Players**: a name field (asked for the first
  time, 3 to 16 characters, saved), and the list: each player's name with a
  short tag from their key (e.g. "Bob #3f2a", so a copied name is told
  apart), their status, a **Challenge** button for available ones, and
  **Hide** (that key is never shown or heard from again, saved). Below, **Play a
  friend with a code** keeps today's Host / Join.
- A player is listed while their Online page is open or they have just
  played, as long as the game runs: *(my call)* listed from opening the
  Online page until they close the game or press **Leave the lobby**.
  Statuses *(my call)*: *available* only while idle in the lobby (no code
  hosting or joining, no match, no rematch waiting, no challenge pending);
  *in a match* during a session; *busy* otherwise. Only available players
  can be challenged. Two players challenging each other at once: the
  challenge from the lower key stands, the other is dropped.
- **Challenge**: the button turns into "Waiting for <name>..." with
  Cancel; 30 s without an answer counts as declined.
- **Being challenged** (the user's choice: answered only in the menu): a
  small notice appears at the top of the screen, never taking input:
  "Bob #3f2a challenges you: Esc, then Online, to answer (25 s)". The
  Online page shows the challenge with **Accept** / **Decline** ("Accepting
  restarts your game for the match"). Unanswered after 30 s it is declined.
  A second challenge while one is pending is declined automatically
  ("busy").
- **On accept** both games connect on their own (the challenger hosts: it
  maps a port or learns its address when sending the challenge, so the
  match starts quickly, sends its join code to the
  challenged player, who sends back a reply code, so two-way hole punching
  happens without anyone copying anything), both restart from power-on,
  and the match runs as today: challenger player 1 on the left, challenged
  player 2 on the right, each with their own Player 1 controls, no
  pausing, desync checks, rematches (Rematch reconnects directly; failing
  that, challenge again from the list).
- If the relays cannot be reached, the Players tab says so and the code
  tab still works.

## How it works

### Nostr

- Each game makes a secp256k1 key on first use, kept in `cfgame.toml`
  (it identifies the player to the relays; nothing else).
- Relays *(my call)*: `wss://nos.lol`, `wss://relay.primal.net`,
  `wss://offchain.pub`, `wss://relay.nostr.net` (relay.damus.io was the
  first choice but refused our connections with HTTP 503 in the live
  check); the game talks to all of
  them at once and merges what they say, so one relay down changes
  nothing. A list in the settings file can replace them.
- Only the known good USA ROM dump (which the game already recognises)
  can use the lobby, so a listed player always has the same ROM, and
  nothing about anyone's ROM is published.
- **Presence**: a parameterized replaceable event (kind 30078, NIP-78),
  `d` = `clayfighter-sc-lobby`, tag `t` = the build ID (only the same
  build is listed: different builds cannot play each other), NIP-40
  expiration two minutes ahead, content `{"name":..,"status":..}`. Sent on
  opening the list and every 60 s; status changes are sent at once; leaving
  sends status `gone`. Players whose presence expired drop off the list.
- **Signalling**: ephemeral events (kind 21078, not stored by relays)
  tagged `p` with the recipient, content encrypted with NIP-44 v2
  (secp256k1 ECDH, HKDF, ChaCha20, HMAC-SHA256): `challenge`, `cancel`,
  `accept`, `decline`, `busy`, then the host's join code and the joiner's
  reply code, each with the challenge's id. Only the two players can read
  them; relays see only who messaged whom.
- Every event's signature is checked before anything in it is used; names
  are cut to 16 printable characters; at most one challenge per player per
  10 s is shown and at most 200 players are listed; malformed events are
  dropped. A hidden player's events are ignored.

### Code

- `netplay::nostr` (or a new crate `lobby`): the WebSocket client per relay
  on its own thread (tungstenite over native-tls, i.e. Windows' own TLS;
  the game is Windows-only), events, signatures (k256 Schnorr, BIP-340),
  NIP-44. Library choices: all MIT/Apache, building on Rust 1.88.
- `cfgame::lobby`: the state machine grows the Players list, outgoing and
  incoming challenges, and an automatic host/join that feeds the codes
  through the relays instead of the clipboard; the rest (sessions, rematch,
  power-on restart) is unchanged.
- Overlay: the Players tab, incoming challenges on it, and the challenge
  notice (drawn with the menu closed, never taking input).

## Tests

- Event format and signatures against published Nostr test vectors (NIP-01
  id, BIP-340 Schnorr), NIP-44 v2 against its official test vectors.
- A local fake relay (a WebSocket server on loopback, in the tests) with
  two lobbies: both list each other, a challenge is accepted, the codes
  pass encrypted, and they connect over loopback into a session; decline,
  cancel, timeout, busy, hide; a forged signature or a malformed event is
  ignored; a flood of challenges shows one per 10 s.
- The ROM tests already prove the match itself (rollback, desync, no
  pause).
- First, a live check *(my call)*: a throwaway key publishes a test
  presence and an ephemeral message to each relay and reads them back, to
  confirm the relays take these kinds and filters; a relay that refuses is
  replaced. The NIP-01 and NIP-44 test vectors are copied into the tests.

## Left to the builder

The exact relay timeouts and reconnect backoff, list ordering (available
first, then by name), and how the Players tab is laid out.
