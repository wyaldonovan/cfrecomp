# Online play: rollback, join codes, no pause, rematch

Date: 2026-11-23. Milestones 4 and 5 of the project design
(`2026-11-19-clayfighter-recomp-design.md`), which this follows. The user
asked for the online work with my recommended choices committed, players
unable to pause, and rematches. Decisions marked *(my call)* are for the
user to check.

## What the player gets

- **Esc → Online.** *Host* shows a join code with a Copy button and waits.
  *Join* takes a pasted code. Both then connect directly (no server), check
  that both run the same build and the same ROM, and start.
- **The whole game runs under rollback from power-on** (project design):
  both machines boot together and the players go through the game's own
  menus. Player 1 is the host (left side, drives the menus as on an N64),
  player 2 the joiner.
- **No pausing online.**
  - The Esc menu does not stop the game online: the match keeps running and
    the player's controller sends nothing while the menu is open. The menu
    says so, and offers *Leave match*.
  - The game's own pause (Start during a fight) is blocked online: Start is
    removed from both players' input while a fight is on (the fighters'
    RAM numbers, see the move lists design, say when). This is done inside
    the simulated frame from the synchronized state, so both machines
    agree.
  - A window losing focus does not pause either (it never did).
- **Rematch.**
  - After a fight the game itself returns both players to character select
    (VS mode): pick again and fight again, same session, no reconnect.
  - When a session ends early (the other player left, the connection
    dropped, or a desync), the end screen offers *Rematch*: the same host
    and joiner reconnect with the same code to a fresh session from
    power-on, and *Leave*.
- **Desyncs** are detected within a second (checksums every 30 frames),
  stop the match for both, and write `desync-<time>.txt` beside the game
  (frame, both checksums, the input log) for the players to share.
- Settings: input delay (0–4 frames, default 2) *(my call; measured later
  between real PCs)*.

## How it works

### Snapshots (milestone 4)

- `Machine::snapshot()` copies everything the game can observe (CPU, RAM,
  devices, pending events, idle-skip state); `Machine::restore()` puts it
  back. A full copy every frame (4 MB RAM, about a millisecond) *(my call:
  simple first; incremental pages only if measured too slow)*.
- The recompiler's bookkeeping (which RAM lines hold compiled code) is not
  game state and is kept across a restore; every line whose bytes the
  restore changes is marked written, exactly as a CPU write would, so stale
  compiled code is dropped.
- Proof: GGRS's SyncTest session rolls back and re-simulates every frame
  (check distance 7) over the scripted VS match and the arcade run, and
  must agree with itself; and a rolled-back run's final state hash equals
  an un-rolled run's.
- Checksum for desync detection: a fast 64-bit fold of RAM and the state
  bytes (SHA-256 of 4 MB per frame is too slow), computed every 30th frame.

### Rollback (GGRS 0.13, MIT/Apache, builds on Rust 1.88)

- One GGRS frame is one game frame. Input per player: the N64 pad (buttons
  and stick, 4 bytes). Rollback window 8 frames.
- Re-simulated frames run the game and its audio task but are not drawn and
  their sound is dropped; only the last frame of each step is shown and
  heard.
- When GGRS says this machine is ahead, a frame is skipped to let the other
  catch up.

### Connection and join codes (`netplay` crate)

- One UDP socket per session, used first for the handshake and then by
  GGRS (packets tagged by their first byte).
- The host learns its public address from public STUN servers
  (Google, Cloudflare; a minimal STUN client of our own, no dependency).
  UPnP port mapping is left out *(my call)*: the one maintained crate
  (igd-next) pulls in about 25 crates of URL and Unicode handling under the
  Unicode-3.0 licence, outside our list; hole punching covers most home
  routers, and the failure message tells players which port to forward.
- **Join code** *(my call)*: public IPv4 and port, LAN IPv4 and port, a
  random 32-bit session key and a CRC-8 check (17 bytes), in Crockford
  base32: 28 characters in groups of four. Any one-character typo is
  caught. The
  joiner tries the LAN address and the public one at once.
- Handshake: both send Hello (protocol version, build version, ROM identity
  hash, session key) until answered; a mismatch is refused with a plain
  reason ("the other player has a different ROM"). Ping is measured.
- Hole punching: the joiner sends first; the host answers whichever address
  the joiner's packets came from.
- Failures are said plainly: no answer within 15 seconds → "Could not reach
  the other player. If both of you are behind strict routers, one of you
  needs to forward UDP port N."

### Local test mode

- Two sessions in one process over loopback, with a socket wrapper adding
  latency, jitter and loss, play the scripted VS match; their final states
  must be identical and equal to an offline run with the same inputs.

## Not now

Lobby list, spectators, chat, relays (no server), IPv6-only peers.
