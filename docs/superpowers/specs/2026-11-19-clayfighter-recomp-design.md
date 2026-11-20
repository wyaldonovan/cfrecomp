# Clay Fighter: Sculptor's Cut native port with rollback online play

Date: 2026-11-19, revised 2026-11-20. Status: design, awaiting approval.

## Intent

A native Windows build of Clay Fighter: Sculptor's Cut (N64, USA, product
code NC2E) that runs well, renders at high resolution with sharp text, and
lets two players fight online with rollback netcode, connecting straight to
each other with a join code they share (for example in a Discord). It is for a
public community: anyone with their own ROM can build it and play.

The game's own code runs, mechanically translated from the N64's MIPS
machine code. Nothing is rewritten by hand. We write the recompiler, the
replacement for the N64 hardware and its Nintendo libraries, a renderer, and
the netcode. Everything is Rust.

**Order (user's decision, 2026-11-20): first the game runs nice and clean;
online play comes after.**

## Goals

1. **Faithful and fast.** The recompiled game plays as the original, always
   at full speed, on an ordinary gaming PC.
2. **High resolution.** The frame is drawn at a chosen internal resolution
   (native up to 4K and beyond), not upscaled from 320x240.
3. **High-resolution text.** The game's in-game text (menus, character bios,
   combat HUD text) is redrawn sharp at output resolution instead of as
   magnified low-res font bitmaps.
4. **Rollback online play** between two players, peer to peer, that feels
   like local play at ordinary internet distances.
5. **Join codes.** One player hosts and gets a short code; the other pastes
   it and they connect directly. No server of ours, no forwarded ports where
   the routers allow it, no VPN.
6. **Build from your own ROM.** A player downloads a package with nothing from
   the game in it, points it at their own `.z64`, and their playable copy is
   built in seconds, without a compiler installed.

## Non-goals (for this design)

- **Any server we run.** Rollback is peer to peer; the user does not want to
  host anything.
- **A lobby list inside the game.** Deferred until the game and join codes are
  solid. Researched option for later, needing no server of ours: room
  announcements over BitTorrent's public DHT (Rust crate `mainline`), with
  public Nostr relays as the alternative if chat is wanted. The netcode is
  kept separate from how two peers find each other, so this can be added
  without touching rollback.
- **Relaying matches.** Two players who are both behind very strict routers
  cannot connect; without a relay server nothing fixes that. The game says so
  plainly when it happens.
- Ranked play, ratings, accounts, chat, spectators, replays.
- Reproducing the original N64 slowdown (user's decision: always full speed).
- Widescreen. A separate study, if ever.
- Redrawn character art. The fighters are pre-rendered claymation sprites at
  the N64's resolution. High resolution makes edges, text and any 3D sharp; it
  cannot add detail the sprites do not have. An optional smoothing filter for
  sprites is allowed; repainted sprites are not.
- Other games, other platforms than Windows x86-64.

## Anti-goals (would be a failure even if it technically works)

- Anything from the ROM in the repository or the download.
- Desyncs: two players' games silently drifting apart online. A desync is
  detected within a second and both players are told, never played through.
- Online play that feels worse than local at low ping (input delay added "to
  be safe", visible stutter when rolling back).
- A player needing a compiler, Python, a VPN, or a forwarded port (where the
  router supports automatic port mapping or hole punching).
- A hand-written reimplementation of the game logic in place of the
  recompiled original.

## What the ROM tells us (measured 2026-11-19)

- 16 MB big-endian `.z64`, header name `Clayfighter SC`, code `NC2E`, entry
  `0x80000400`.
- Graphics microcode: Nintendo F3DEX / F3DLX / F3DLP 1.21 (strings at ROM
  `0xC3330..0xC4B30`). Standard and documented, so RSP graphics work is
  replaced at command level, not emulated per instruction.
- Audio: libultra synthesizer (N64AUDIO.C, SynVoice), standard audio command
  lists, also replaced at command level.
- Game: 2D sprite fighter (CHARFRAM.C, CF3SEQ.C attack and block rectangles,
  CF3MTX2D.C). Mostly textured rectangles and sprites.
- Source files named in debug strings: LICENSE, INTRO, MENUS, CHARBIO,
  CHARSEL, VS, CONTINUE, CREDITS, ARENASEL, COMBAT, CF3CHAR, CF3COMBT, CF3SEQ,
  MPFPLAT (ROM DMA loads), N64VIDEO, N64AUDIO, N64RSPSC (RSP scheduler).
- No sign of Expansion Pak or EEPROM use; a "Rumble" string exists. To be
  confirmed in milestone 1.

## Constraints

- Windows 11 x86-64. The user's Rust is 1.88; do not upgrade it unasked.
  Workspace conventions as in `pj2/dgrecomp` (resolver 3, rust-version 1.88).
- The user's ROM: `E:\roms\n64\Clay Fighter - Sculptor's Cut (USA)\`.
  Copies and anything derived from it go in git-ignored `orig/` and `build/`.
- pj2 stays local; a commit is where work ends. A public package is published
  only when the user says so.
- Third-party code must allow redistribution: MIT, Apache-2.0, BSD, zlib, OFL
  for fonts. No GPL in shipped binaries.
- Online, both players run the same build and the same ROM. The join
  handshake compares build version and ROM hash and refuses a mismatch.

## Approaches considered

**How a player's copy gets built from their own ROM:**

- **A. Generate Rust source, compile on the player's PC** (the Danger Girl
  path). Proven, but the download carries a Rust toolchain (hundreds of MB)
  and the first build takes minutes.
- **B. Recompile the ROM to machine code on the player's PC through
  Cranelift (chosen by the user).** Seconds, no toolchain, small download.
  Costs a second code-generation back end.
- **C. Ship a fast interpreter.** Dropped: not a recompile.

The recompiler keeps the Rust-source back end (A) for development only: it is
readable, debuggable, and a second opinion when the Cranelift output
misbehaves. Both back ends start from one shared analysis.

**How two players find each other:**

- **Own server with lobby, accounts, relay** (modelled on MK-3D-rollback's
  stack): dropped, the user does not want to run a server.
- **In-game lobby list over the BitTorrent DHT or Nostr relays:** deferred
  (see Non-goals).
- **Join codes shared by the players (chosen by the user).** Nothing to host.

**Rollback library:** GGRS (Rust reimplementation of GGPO, MIT/Apache,
0.12.x). Writing our own was rejected: the hard part here is making the game
deterministic and snapshot-able, not the rollback scheduling. Fortress
Rollback (a correctness-focused GGRS fork) is the fallback.

## The design

### Workspace

`pj2/cfrecomp`, a Cargo workspace:

| crate | role |
|---|---|
| `n64rom` | ROM loading, byte-order normalisation (`.z64/.v64/.n64`), identity hash, header, segment table |
| `vr4300` | MIPS III decoding and the shared analysis: function discovery, control flow, jump tables, overlay segments |
| `cfinterp` | reference interpreter (the oracle; also runs anything not recompiled) |
| `cfjit` | Cranelift back end: analysis to native code, cached as a code file |
| `cfgen` | Rust-source back end, development only |
| `n64rt` | runtime: RDRAM, RCP registers, PI/SI/VI/AI, libultra OS replacement, controller input, RSP task dispatch |
| `rsp_gfx` | F3DEX 1.21 family command interpreter producing draw batches |
| `render` | wgpu renderer at internal resolution; font replacement |
| `rsp_audio` | audio command-list interpreter (libultra ABI) |
| `netplay` | GGRS integration, snapshots, checksums, join codes, connection |
| `cfgame` | the one executable the player runs |

**One executable, no separate launcher (my call).** With no server or lobby,
a launcher has nothing to do that the game's own overlay menu cannot (Esc
menu, as in Danger Girl's frontend). First run asks for the ROM, checks it,
builds the code file and starts. The menu holds settings, controls, local
versus, and Host / Join.

### Recompiler

- Code is found from the boot entry and the game's own segment loads
  (`mpSyncROMLoad` in MPFPLAT.C). Segments loaded later are overlays; the
  analysis records each overlay's ROM range and load address, and dispatch
  knows which overlay is resident (lesson from Danger Girl's LEVELxx.BIN).
- Every discovered function becomes one native function. Indirect jumps go
  through a guest-address-to-native lookup, falling back to the interpreter
  for anything not recompiled.
- Writes into recompiled code mark that function dirty and it runs
  interpreted from then on (lesson from Danger Girl's self-patching libgte).
- Floating point follows the VR4300 rounding mode as the game sets it; NaN
  results are made canonical by our code generation so both players'
  machines produce identical bits (Cranelift's own NaN pass is off by default
  and has known gaps).
- The code file is cached beside the player's game, keyed by ROM hash plus
  recompiler version.

**What the download may carry (my call, same line as Danger Girl).** Files
we author describing the ROM: function addresses and boundaries, overlay and
jump-table lists, the glyph table keyed by texture hashes, per-game fixes.
These contain no ROM bytes. Nintendo library functions are recognised by
fingerprints (hashes of their code with addresses masked), never by
shipping their bytes.

### Runtime

- Libultra OS functions the game calls (threads, message queues, timers,
  interrupts, PI DMA, controller reads, VI swap) are replaced by Rust at the
  function level. Game threads run as coroutines on one host thread,
  switching only at OS calls and at interrupts delivered at fixed points of
  emulated time. Nothing on the host (timing, thread scheduling) decides
  anything the game can observe. This is what makes rollback possible.
- Emulated time is a count derived from executed code, not the wall clock.
- **Always full speed (user's decision).** N64 slowdown is not reproduced.
  Each game frame runs at full rate and the frame pacer presents at 60 Hz (or
  the game's own rate) against the real clock. The timing model only has to
  be identical on both players' machines.
- Graphics and audio RSP tasks are run when the game submits them. Their
  effects on RDRAM (audio state, and any framebuffer the game reads back)
  are exact.

### Rendering and resolution

- `rsp_gfx` turns display lists into draw batches; `render` draws them with
  wgpu at the chosen internal resolution, 4:3 with bars, or stretched if the
  player asks.
- Settings: internal resolution (1x to 8x, or match window), vsync,
  window/borderless/fullscreen, sprite filter (sharp, smooth), volume.
- Framebuffer effects (fades, screen copies) stay at high resolution where
  the copy stays on the GPU, native size where the game reads pixels back.

### High-resolution text

- The game's font textures are identified by content hash as loaded from the
  player's ROM, and their glyph layout mapped.
- A table we author maps each glyph to a character. When the game draws a
  glyph from a known font texture, `render` draws that character from a
  shipped OFL vector font, rasterised at output resolution, placed and
  coloured to fill the original glyph's box.
- Glyphs not in the table fall back to the original bitmap. A setting turns
  replacement off.

### Rollback netcode

- **The whole game runs under rollback online, from power-on (my call).**
  Both players boot identically and go through the game's own menus,
  character select, rounds and rematch screens together. No match setup is
  injected into the game's memory. Leaving the match from the overlay menu
  ends the session for both.
- One rollback frame is one game frame, cut at the same point of emulated
  time every frame.
- Snapshot = RDRAM, CPU/FPU registers, RCP and OS-replacement state,
  coroutine stacks, audio synth state. Taken every frame into a ring sized to
  the prediction window; incremental (only pages written since the previous
  snapshot) so it costs well under a millisecond.
- Re-simulated frames run game code and the audio task (audio state lives in
  RAM) but skip drawing and discard their sound. Only the final frame of each
  step is drawn and heard.
- A state checksum is exchanged every frame; a mismatch stops the match,
  tells both players, and writes a desync report (both input logs, the frame,
  the checksums) to a local file the players can share.
- Input delay: a setting with a measured default (likely 1-2 frames); rollback
  window up to 8 frames. Pause is not sent online.
- **Local test mode:** two instances on one PC with simulated latency, jitter
  and loss, and a forced-rollback mode that rolls back every frame, compared
  against an un-rolled run. The main proof of determinism.

### Join codes and connection

- **Host:** the game opens a UDP port, asks the router to map it
  (UPnP/NAT-PMP), learns its public address from a public STUN service, and
  shows a short code that encodes that address and port plus a session key
  (copy button). The host waits.
- **Join:** the other player pastes the code. Both sides then send to each
  other at once (hole punching: the host learns the joiner's address from the
  joiner's first packet, and keeps sending to it), handshake on build version,
  ROM hash and session key, measure ping, and start.
- When a connection cannot be made, the game says why in plain words (for
  example, "both routers block incoming connections") rather than hanging.
- Direct IP entry is available too, for players on the same network or who
  forward a port.

## Milestones

The game first, as the user asked:

1. **Boots under the interpreter.** ROM loaded, libultra replaced, graphics
   and audio HLE, title screen with sound. The oracle is established.
2. **Cranelift recompile.** Every function checked against the interpreter on
   live state; the game runs recompiled at full speed.
3. **Runs nice and clean.** Plays start to finish; high resolution, sharp
   text, settings, controls, controllers, first-run build from the ROM.
4. **Deterministic and snapshot-able.** Save and restore any frame; forced
   rollback every frame matches an un-rolled run over full matches.
5. **Online by join code.** GGRS, Host/Join, router traversal, desync
   reports; tested in local test mode, then between two real PCs.
6. **Player package.** Zip with the executable, font, licences and a
   read-me; published only when the user says so.

Later, not planned here: the in-game lobby list (DHT), chat.

## Left to the builder

- Function-discovery strategy and how libultra functions are fingerprinted.
- Snapshot format, page size, ring depth.
- Font choice (any OFL font that suits the game) and glyph table method.
- Default input delay, measured.
- Join code format and which public STUN services are used.
- Overlay menu toolkit (anything in Rust that runs on Windows).

## Decided by the user

- Static recompile, not an emulator, not a rewrite.
- Public community, two-player rollback online play.
- No server of ours. Join codes shared by players; lobby list deferred.
- Fresh, all-Rust project, separate from MK-3D-rollback.
- Build from the player's own ROM via Cranelift (approach B).
- High resolution and high-resolution in-game text.
- Always full speed; no N64 slowdown.
- The game runs nice and clean before online work starts.

## My calls (for the user to check)

- One executable with an overlay menu instead of a separate launcher.
- The whole game under rollback from power-on, no injected match setup.
- The download may carry authored address tables and fingerprints, never ROM
  bytes.
- GGRS as the rollback library.
- Desync reports go to a local file, since there is no server to send them to.
