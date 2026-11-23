# Online play: rollback, join codes, no pause, rematch

Date: 2026-11-23 (revised the same day after a review of the branch).
Milestones 4 and 5 of the project design
(`2026-11-19-clayfighter-recomp-design.md`), which this follows. The user
asked for the online work with my recommended choices committed, players
unable to pause, and rematches. Decisions marked *(my call)* are for the
user to check.

## What the player gets

- **Esc → Online.** *Host* shows a join code with a Copy button and waits.
  *Join* takes a pasted code. Both then connect directly (no server), check
  that both run the same build (version and git commit) and the same ROM,
  and start.
- **When routers are strict,** the joiner's game also shows a *reply code*;
  the host pastes it and both sides send to each other at once (two-way
  hole punching).
- **The whole game runs under rollback from power-on** (project design):
  both machines boot together and the players go through the game's own
  menus. Player 1 is the host (left side, drives the menus as on an N64),
  player 2 the joiner. Each plays with their own Player 1 controls.
- **No pausing online.**
  - The Esc menu does not stop the game online: the match keeps running and
    the player's controller sends nothing while the menu is open. The menu
    says so, and offers *Leave match*.
  - The game's own pause (Start during a fight) is blocked online: Start is
    removed from both players' input while the combat scene runs (the
    scene's code address at RAM 0x0AA658 is 0x80181D60 from the arena's
    introduction to the win screen). This is decided inside the simulated
    frame from the synchronized state, so both machines agree. At character
    select Start works, to pick for a rematch.
  - Minimising the window does not stop the game online (its frames run
    from the event loop's timer, not from redraws, which Windows stops
    sending to a minimised window). A window losing focus never paused.
  - A machine that falls behind waits at most 4 frames at a time, whatever
    the other side claims.
- **Rematch.**
  - After a fight the game itself returns both players to character select
    (VS mode): pick again and fight again, same session, no reconnect.
  - When a session ends (either player left, the connection dropped, a
    desync), the end screen offers *Rematch* to both: the host waits on the
    same code and the joiner waits for the host to press it too, however
    long that takes. The routers' mappings are kept alive meanwhile.
- **Desyncs** are detected within a second (checksums every 30 frames),
  stop the match for both, and write `desync-<time>-<player>.txt` beside the
  game (frame, both checksums, the last 600 frames of inputs).
- A session that connects but never synchronises ends after 10 seconds.
- Settings: input delay chosen from the ping by default (about a frame per
  33 ms of round trip, 1 to 3) *(my call)*, or fixed at 0 to 4 frames.

## How it works

### Snapshots (milestone 4)

- `Machine::snapshot()` copies everything the game can observe (CPU, RAM,
  devices, pending events, idle-skip state); `Machine::restore()` puts it
  back. Online, snapshots live in a ring of 16 reused buffers (GGRS keeps a
  slot number) and RAM is copied into them in place: a save costs about
  0.6 ms and a restore 0.8 ms on the development PC.
- The recompiler's bookkeeping (which RAM lines hold compiled code) is not
  game state and is kept across a restore; every line whose bytes the
  restore changes is marked written, exactly as a CPU write would, so stale
  compiled code is dropped.
- Proof: GGRS's SyncTest session rolls back and re-simulates every frame
  (check distance 7) through the scripted VS match into the fight; a run
  rolling back 7 frames every other frame ends identical to a straight run;
  two games over a lossy link agree at every confirmed frame, and a third,
  offline game fed the inputs they settled on matches them.
- Checksum for desync detection: a fast 128-bit fold of RAM and the state
  bytes, every 30th frame.

### Rollback (GGRS 0.13, MIT/Apache, builds on Rust 1.88)

- One GGRS frame is one game frame. Input per player: the N64 pad (buttons
  and stick, 4 bytes). Rollback window 8 frames.
- Re-simulated frames run the game and its audio task but are not drawn and
  their sound is dropped; only the last frame of each step is shown and
  heard. The graphics work still runs in them: display lists branch on
  computed vertex depth, so no cheaper pass can be trusted to reach the
  same end of the list, which the game observes.
- Cost: a game frame mid-fight takes about 9 ms here, so a tick that rolls
  back one frame is just over the 16.7 ms budget. The ping-based input
  delay keeps rollbacks rare at ordinary distances.

### Connection and join codes (`netplay` crate)

- One UDP socket per session, used first for the handshake and then by
  GGRS (packets tagged by their first byte).
- **The host** first asks the router to map its port (NAT-PMP, PCP, then
  UPnP: clients of our own with no dependencies; the igd-next crate was
  refused for its dependency tree and licence). With a mapping, the code
  carries the mapped address and nobody's router needs anything else; the
  mapping is removed when the game quits. Without one, the host learns its
  public address from public STUN servers (Google, Cloudflare; our own
  minimal client).
- **Join code** *(my call)*: public IPv4 and port, LAN IPv4 and port, a
  random 32-bit session key and a CRC-8 check (17 bytes), in Crockford
  base32: 28 characters in groups of four. Any one-character typo is
  caught. The joiner tries the LAN address and the public one at once.
- **Reply code**: the same format, the joiner's own public and LAN address
  with the session's key. Pasted on the host, the host sends to it too, so
  both routers open (port- and address-restricted NATs drop a joiner's
  packets until the host has sent to the joiner).
- Handshake: both send Hello (protocol version, build ID, ROM identity
  hash, session key) until answered; a mismatch is refused with a plain
  reason ("the other player has a different ROM"). Ping is measured. STUN
  replies arriving late are ignored.
- Failures are said plainly: no answer within 15 seconds → "Could not reach
  the other player. If both of you are behind strict routers, one of you
  needs to forward UDP port N." The host's clock restarts when a joiner
  goes quiet, so an aborted join does not spoil the code.
- Keepalives to a STUN server every 15 seconds while hosting or between a
  session's end and its rematch keep the router's mapping open.

### Local test mode

- In-process tests: two sessions over loopback with a socket wrapper adding
  latency, jitter and loss play the scripted VS match.
- Two processes: `cfgame --headless --script <file> --host --loopback`
  prints a code; `... --join <code> --loopback` plays it; each prints
  checksums every 100 frames to compare.

## Known limits

- Dragging the window by its title bar may stall the game while held
  (Windows runs a modal loop); the other player's game waits, and after
  2 seconds the session ends as a lost connection.
- Screens inside the combat scene that might want Start (an arcade
  "Continue?") get none online; online play is meant for VS mode.
- Two players both behind carrier-grade or double NAT, with no port
  mapping possible, cannot connect without a relay, which we do not run.

## Not now

Lobby list, spectators, chat, relays (no server), IPv6-only peers, lease
renewal for port mappings held over an hour.
