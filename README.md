# cfrecomp

A native Windows build of **Clay Fighter: Sculptor's Cut** (N64, USA) made
from your own ROM: the game's own code runs, the N64 hardware and Nintendo's
libraries are replaced in Rust, and the picture is drawn at any resolution.
Rollback online play is planned (see `docs/superpowers/specs`).

Nothing from the game is in this repository: no ROM bytes, no screenshots, no
sound. You need your own `.z64`, `.v64` or `.n64` dump of the USA release
(product code NC2E).

## Status

Milestone 3: plays like a finished PC game. Controllers work (both players,
unplug and replug mid-fight), the picture renders at up to 8x (2560x1920)
with the game's lettering redrawn sharp from vector fonts, and settings and
controls live in an Esc menu and are remembered. At start-up the game's code
is translated to native x86-64 with Cranelift (about 2 seconds) and runs at
full speed: a fight renders at about 90 frames per second at 4x with sharp
text. The recompiled game matches the reference interpreter state for state.

Choices made on purpose:

- **No compiled code is saved to disk.** The game compiles in memory behind a
  "Building" screen each time it starts; saving it would need relocatable
  machine code for a two-second gain.
- **Arcade mode to the credits is checked by playing it**, not by a script:
  fixed inputs cannot reliably beat the computer opponents.
- **The Esc menu pauses the game.** Online play (milestone 5) will need a menu
  that does not pause a shared match.
- The clay-dripped display lettering (timer digits, FIGHT!, YOU WIN!) is
  painted art and stays as the game draws it.

## Build

Rust 1.88 or newer, on Windows 11.

```
cargo build --release -p cfgame
```

## Run

```
target\release\cfgame
```

The first time, it asks for your ROM ("Choose ROM...") and checks it: the
wrong game, another region or a damaged copy is explained in plain words.
The ROM you choose is remembered. `--rom <path>` plays another ROM for one
run without changing the remembered one.

**Esc** opens the menu (the game pauses): Video (resolution 1x to 8x or
match the window, 4:3 or stretched, texture filtering, windowed, borderless
or fullscreen, vsync), Audio (volume), Controls, Text (sharp text on or
off) and Game. Changes apply at once.

**All characters** are selectable from the start (Game page, on by default):
at character select, put the cursor on a "?" box and press R to cycle
through the secret fighters (Boogerman, High Five, Earthworm Jim, Sumo
Santa).

**Move lists** (Game page, on by default): in a fight, each fighter's moves
fill the black bar on its player's side of a widescreen window: specials,
supers, Claytalities, throws and taunts, with inputs as arrows (→ toward the
opponent) and that player's own buttons. The fighters are read from the
game's memory; the move data (`crates/cfgame/src/moves.toml`) was compiled
from MKKomplete's Sculptor's Cut list. Its arrows use Noto Sans Math (OFL,
`crates/cfgame/fonts`).

**Player list** (Esc, then Online): everyone online with the same build is
listed, with a name of their choosing and a short tag from their key.
Challenge an available player; they accept or decline on their Online page
(a notice over the game tells them). On accept the two games connect by
themselves and play over rollback: the challenger is player 1 (left), the
challenged player 2 (right). The list lives on public Nostr relays
(nos.lol, relay.primal.net, offchain.pub, relay.nostr.net): names, tags
and statuses are public; the relay operators see each player's internet
address, as any website does; other players get it only when they play,
encrypted (NIP-44) to the opponent alone. Only the known good USA ROM dump joins the list. *Hide*
removes a player for good.

**Online with a code** (Esc, then Online, then *Play a friend with a code*):
one player chooses *Host a match* and sends
the code shown (Copy puts it on the clipboard) to the other, who pastes it
and chooses *Join*. No server is involved: the two games connect straight
to each other and check they run the same build and the same ROM. Both
restart from power-on; the host is player 1 and drives the menus. Each
player uses their own Player 1 controls. Rollback netcode (GGRS) keeps the
game responsive; the input delay is chosen from the ping unless set (0 to 4
frames).

The host's game asks the router to open its port (UPnP / NAT-PMP / PCP)
and removes it on quitting. If the routers still keep the two apart, the
joiner's game shows a *reply code*: the host pastes it, and both games
reach for each other at once, which gets through most routers.

- Nobody can pause an online match: Start does nothing during a fight, and
  the Esc menu does not stop the game (your controller is ignored while it
  is open).
- After a fight both players are back at character select: pick again for
  a rematch. If a session ends (someone leaves, the connection drops),
  *Rematch* reconnects the same two players with the same code.
- If the two games ever stop matching, the match stops for both and a
  `desync-*.txt` report is written beside the game.
- If players still cannot connect, both are behind strict routers: the
  host forwards the UDP port the message names.

Two instances can play each other headless on one PC, to test:
`cfgame --rom <rom> --headless --script <file> --host --loopback` prints a
code; `cfgame --rom <rom> --headless --script <file> --join <code>
--loopback` joins it. Each plays its own player's part of the script and prints checksums.

**Controls**, rebindable per player in the menu (click a control, then press
a key or gamepad button; Esc cancels and always opens the menu):

- Player 1: the keyboard and the first gamepad. Arrows or W A S D move,
  K = A, J = B, Space = Z, Enter = Start, Q / E = L / R,
  U I O L = C left / up / right / down.
- Player 2: the second gamepad (or the keyboard, if you turn it on and bind
  keys).
- Gamepads: left stick moves (with a dead zone), right stick is the C
  buttons, south / west = A / B, triggers = Z, bumpers = L / R.

**Settings** are in `cfgame.toml` beside `cfgame.exe`. You can edit it by
hand: anything it cannot read falls back to the default, and the menu says
so the first time it opens. The file is only written when you change a
setting.

Options: `--scale <n>` overrides the resolution for one run.
`--interpret` runs the reference interpreter instead of the recompiled code
(about 30 fps); `--verify` checks every recompiled block against the
interpreter as the game runs (slow; for finding recompiler bugs).

Headless, for measuring without a window:

```
cfgame --rom <rom> --headless --frames 1000 --shot out\title.png --wav out\title.wav
```

`--shot-every <k>` writes a numbered screenshot every k frames;
`--press <from>-<to>:<hexbits>` holds controller-1 buttons over a frame range.

`--script <file> --shots <dir>` plays an input script instead and writes a
screenshot named after each of its checkpoints. The scripts in
`crates/cfgame/tests/scripts/` cover attract mode, a VS match, arcade's first
fight and the options pages; the format is described in
`crates/cfgame/src/script.rs`. Screenshots go in `out/`, which git ignores.
`--sharp-text` draws screenshots with the vector lettering;
`--dump-glyphs <dir>` writes the textures drawn as rectangles at the
checkpoints, for authoring `crates/render/glyphs.toml` (they are the game's,
so use `build/`).
The run prints what the game did (instructions, RSP tasks, sound loudness per
second). `CF_LOG_SP=1` logs RSP tasks, `CF_LOG_TEX=1` texture loads.

## Fonts

`crates/render/fonts/`: Archivo Black (the menu lettering) and Almendra Bold
Italic (the story lettering), both under the SIL Open Font License; the
licence texts are beside them.

## Tests

```
cargo test --workspace
set CF_ROM=path\to\your.z64
cargo test --release -p n64rt -p cfjit -p cfgame -- --ignored --test-threads 1
```

The `--ignored` tests run your ROM: boot, controller input, determinism (two
runs give the same state), exact idle-loop skipping, the recompiled and
interpreted engines agreeing, verify mode, start-up discovery, speed, the
scripted sessions through every part of the game, sharp text coverage, and
the milestone checks. They fail without `CF_ROM`.

## Player package

`python tools/package.py` builds the release game and writes
`out/package/ClayFighter-<build>/` and its zip: `cfgame.exe` (one file, the
C runtime linked in, no console window), the player read-me
(`dist/README.txt`), this project's licence, and `THIRD-PARTY-LICENSES.txt`
with the licence of every library compiled in and every embedded font.
Nothing from the ROM is in it; each player points it at their own. Both
online players must run the same zip (the handshake compares build IDs, so
build from a committed tree).
