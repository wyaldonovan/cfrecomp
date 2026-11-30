<p align="center">
  <img src="docs/readme/sculptors-cut-logo.png" alt="Clay Fighter: Sculptor's Cut logo, a clapperboard reading Director Frosty, Take 63 1/3" width="420">
</p>

<h3 align="center">Director: Frosty. Take 63⅓.<br>
Now playing on PC. Be kind, recompile.</h3>

<p align="center">
  <img src="https://img.shields.io/badge/100%25-CLAY%20CODED-d6311f?style=for-the-badge" alt="100% Clay Coded">
  <img src="https://img.shields.io/badge/netcode-rollback-f2b632?style=for-the-badge" alt="Rollback netcode">
  <img src="https://img.shields.io/badge/ROM-bring%20your%20own-3a6fd8?style=for-the-badge" alt="ROM: bring your own">
  <img src="https://img.shields.io/badge/bloody%20carnage-none-6b3fa0?style=for-the-badge" alt="Bloody carnage: none">
</p>

<p align="center">
  <img src="docs/readme/sculptors-cut-box-front.jpg" alt="Clay Fighter: Sculptor's Cut North American box art" width="560">
</p>

> **SPECIAL EDITION!** More gameplay! More characters! More humor!
> No ROM bytes, no textures, no sound effects, and no late fees.

## What is this?

In 1997 Interplay looked at the Nintendo 64, looked at Street Fighter,
looked at a tub of modelling clay, and made **ClayFighter 63⅓**: one third
of a bit short of a Nintendo 64, which is also roughly how the critics
scored it. Then, like any director who knows best, they went back to the
editing room. In 1998 out came **Clay Fighter: Sculptor's Cut**, the
director's cut: four extra fighters, new moves, new taunts, a calmer
camera, and a clapperboard on the box signed *Director: Frosty*. You could
only rent it, at Blockbuster, which is why today it is one of the rarest
carts on the N64.

**cfrecomp** turns *your own copy* of Sculptor's Cut into a native Windows
game. The game's own MIPS code is translated to x86-64 at start-up
(Cranelift, about two seconds), the N64 hardware and Nintendo's libraries
are rewritten in Rust, and the picture is drawn at whatever resolution your
monitor can take. It is a recompilation, not a remake: the snowman is the
real snowman, just reheated. Think of it as the director's cut of the
director's cut.

The box promised:

> *"Get ready to crumble... You might lose lives, you might lose limbs, but
> don't lose your sense of humor!"*

We'd like to add: *and with rollback netcode, you won't lose a frame either.*

## What you get

- **The whole game, native, at full speed.** Arcade, VS, every arena, every
  Claytality. The recompiled game matches the reference interpreter state
  for state.
- **16:9 widescreen.** You see more of each arena on both sides instead of a
  stretched snowman. 4:3 is one click away for purists.
- **Up to 8× resolution**, with the game's menu lettering redrawn sharp from
  vector fonts. The clay-dripped "FIGHT!" stays exactly as gooey as
  Interplay painted it.
- **Move lists on screen.** Every special, super, Claytality, throw and
  taunt for both fighters, with *your* buttons, in panels over the side
  scenery. You will finally learn what Boogerman's buttons actually do.
  (You may regret it.)
- **Online play with rollback netcode** (GGRS). Nobody can pause a match,
  rematches are one click, and if the two games ever disagree the match
  stops and writes a report instead of quietly lying to you.
- **A player list.** Open Esc → Online, see who's around, click
  **Challenge**. The challenger is player 1 on the left, the challenged
  player 2 on the right. No accounts, no servers of our own: the list rides
  on public Nostr relays and the games connect straight to each other.
- **Every controller we could find.** Xbox, PlayStation, Switch Pro, 8BitDo,
  N64-style USB pads and adapters, and hundreds more from the
  SDL_GameControllerDB. A pad nobody recognises still works: just bind its
  buttons by number.
- **All the secret fighters from the start.** On the subject of secrets,
  the box says: "we could tell you, but we'd have to kill you". We'd rather
  not, so: at character select, move onto a "?" box and press R.

<p align="center">
  <img src="docs/readme/sculptors-cut-box-back.jpg" alt="Clay Fighter: Sculptor's Cut box back: Make It A Blockbuster Fight" width="720">
</p>

## Make it a Blockbuster fight

You need your own dump of **Clay Fighter: Sculptor's Cut (USA)**, product
code NC2E (`.z64`, `.v64` or `.n64`). Blockbuster can't rent it to you any
more (there is one store left, in Bend, Oregon, and we checked: no), and
this repository will not give you one either. Ask and it will politely melt.

**Just want to play?** Download the Windows `.zip` or the Linux `.tar.gz`
from [Releases](../../releases/latest), unpack it, and run `cfgame`. The
read-me inside covers controllers, online play and Linux details.

**Want to build it?** Rust 1.88 or newer, on Windows 10/11 or 64-bit Linux
(Linux also needs the ALSA, udev, GTK 3 and xkbcommon development
packages):

```
cargo build --release -p cfgame
target\release\cfgame
```

The first time, it asks for your ROM and checks it: the wrong game, the
wrong region or a damaged copy is explained in plain words. Then it
recompiles behind a "Building" screen and you're in.

To hand a friend a ready-to-run copy, `python tools/package.py` builds
`out/package/ClayFighter-<build>.zip`: one `cfgame.exe`, a read-me and the
licences. Online, both players need the *same* zip (the games compare
build IDs) and the same ROM dump.

## Controls

**Esc** (or Back / View on a controller) opens the menu: video, audio,
controls, online, game options. Everything is rebindable per player.

| | Player 1 keyboard |
|---|---|
| Move | Arrow keys or W A S D |
| Punches (weak, medium, strong) | J U I |
| Kicks (weak, medium, strong) | K L O |
| Start | Enter |
| Z / L / R | Space / Q / E |

Player 1 also gets the first controller; player 2 gets the second.
Offline, Esc pauses. Online, nothing pauses, by design: the clay waits for
no one.

## Playing online

**Player list:** Esc → Online, pick a name, challenge someone. They get a
notice and accept or decline on their Online page; on accept both games
restart and connect by themselves.

**With a code:** Esc → Online → *Play a friend with a code*. One player
hosts and sends the code (Discord, text, carrier pigeon), the other pastes
it and joins. The host's game asks the router to open its port (UPnP,
NAT-PMP, PCP); if the routers still keep you apart, the joiner gets a
*reply code* for the host, and both games reach for each other at once.

Input delay is picked from the ping (1 to 3 frames) unless you set it.
Your name and status are public in the list; the relays see your internet
address like any website does; an opponent gets it only when you play
them, encrypted to them alone.

## Is it safe to play strangers?

The question is fair: when your PC talks to someone else's game, that
someone should never be able to run code on your machine. So:

- The recompiled game can only touch the emulated N64's memory. Every
  native load and store is bounds-checked, and a test throws wild addresses
  at it to prove it.
- Everything that arrives from the network (join codes, handshakes, rollback
  messages, lobby events) goes through parsers that have been fuzzed, and
  rollback messages are validated before the netcode sees them.
- Only the known-good USA ROM dump may join the player list, and both
  sides check they run the same build and ROM before a match starts.

## For the curious

```
crates/
  n64rom    ROM loading and checks
  cfinterp  reference MIPS interpreter (the source of truth)
  cfjit     Cranelift recompiler, checked against the interpreter
  n64rt     the N64: RDRAM, RSP, audio, video, controllers, snapshots
  render    the RDP rebuilt on wgpu: high resolution, 16:9, sharp text
  netplay   join codes, NAT traversal, handshake, Nostr lobby
  cfgame    the game: window, menus, move lists, online, settings
```

Useful flags: `--rom <path>` plays another ROM for one run, `--scale <n>`
overrides the resolution, `--interpret` runs the reference interpreter,
`--verify` checks every recompiled block against it as the game runs, and
`--headless --script <file> --shots <dir>` plays an input script and saves
screenshots at its checkpoints (scripts live in
`crates/cfgame/tests/scripts/`; screenshots go in `out/`, which git
ignores).

Tests:

```
cargo test --workspace
set CF_ROM=path\to\your.z64
cargo test --release -p n64rt -p cfjit -p cfgame -- --ignored --test-threads 1
```

The `--ignored` tests run your ROM: boot, determinism, the recompiler
agreeing with the interpreter, scripted runs through every part of the
game, a rollback SyncTest over a full VS match, two games playing each
other over a deliberately lossy link, and the 16:9 picture.

Design notes and plans are in `docs/superpowers/`.

## Credits and the legal clay

- **Code:** MIT licence (see `LICENSE`). Third-party libraries are listed
  with their licences in every package (`THIRD-PARTY-LICENSES.txt`).
- **Fonts:** Archivo Black, Almendra and Noto Sans Math, SIL Open Font
  License; texts beside them.
- **Controller layouts:** SDL_GameControllerDB, zlib licence.
- **Move data:** compiled from MKKomplete's Sculptor's Cut move list.
- **ClayFighter, ClayFighter 63⅓ and Sculptor's Cut** are trademarks of
  their owners. The Sculptor's Cut logo and box art shown above are
  Interplay's, shown to identify the game this project runs; they are not
  part of the program. Blockbuster is a trademark of its owners and, we
  assume, still waiting for that cart back. Earthworm Jim belongs to his own people, and
  Boogerman belongs to nobody who will admit it.
- This project contains no part of the game. It runs the copy you own.

<p align="center">
  <img src="https://img.shields.io/badge/%F0%9F%A4%96-Clay%20Coded%20with%20Claude%20Code-d6311f?style=flat-square" alt="Clay Coded with Claude Code"><br>
  <sub>Sculpted line by line with <a href="https://claude.com/claude-code">Claude Code</a>.
  Directed by Frosty. Recut by Claude. No fighters were harmed; one snowman was mildly reheated.</sub>
</p>
