# cfrecomp

A native Windows build of **Clay Fighter: Sculptor's Cut** (N64, USA) made
from your own ROM: the game's own code runs, the N64 hardware and Nintendo's
libraries are replaced in Rust, and the picture is drawn at any resolution.
Rollback online play is planned (see `docs/superpowers/specs`).

Nothing from the game is in this repository: no ROM bytes, no screenshots, no
sound. You need your own `.z64`, `.v64` or `.n64` dump of the USA release
(product code NC2E).

## Status

Milestone 2: when the game starts, its code is translated to native x86-64
with Cranelift (about 2 seconds, no compiler needed) and runs at full speed:
about 130 frames per second headless, so a 60 Hz window has plenty of room.
The recompiled game matches the reference interpreter state for state, frame
for frame; a verify mode checks every recompiled block against it while the
game runs.

## Build

Rust 1.88 or newer, on Windows 11.

```
cargo build --release -p cfgame
```

## Run

```
target\release\cfgame --rom "path\to\Clay Fighter - Sculptor's Cut (USA).z64"
```

Options: `--scale <n>` sets the internal resolution (default 2, that is
640x480; 3 is 960x720, 4 is 1280x960). `--interpret` runs the reference
interpreter instead of the recompiled code (about 30 fps); `--verify` checks
every recompiled block against the interpreter as the game runs (slow; for
finding recompiler bugs).

Keyboard (controller 1): arrows or W A S D move, K = A, J = B, Space = Z,
Enter = Start, Q / E = L / R, U I O L = C left / up / right / down,
Esc quits. Gamepads: the first plays controller 1 with the keyboard, the
second plays controller 2.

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
The run prints what the game did (instructions, RSP tasks, sound loudness per
second). `CF_LOG_SP=1` logs RSP tasks, `CF_LOG_TEX=1` texture loads.

## Tests

```
cargo test --workspace
set CF_ROM=path\to\your.z64
cargo test --release -p n64rt -p cfgame -- --ignored
```

The `--ignored` tests run your ROM: boot, determinism (two runs give the same
state), exact idle-loop skipping, the recompiled and interpreted engines
agreeing after every frame (through the menus), verify mode, start-up
discovery, speed, and the milestone checks. They fail without `CF_ROM`:

```
cargo test --release -p n64rt -p cfjit -p cfgame -- --ignored --test-threads 1
```
