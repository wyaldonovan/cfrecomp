# Move lists in the side bars

## Intent

The player wants every move of the two fighters in a match on screen while
they play, so they can learn and try them without leaving the game. They
chose the side bars: on a widescreen window the 4:3 picture leaves black
bars left and right; player 1's moves fill the left bar, player 2's the
right, never covering the game.

## Approaches considered

- **Side bars (chosen by the player).** Always visible, covers nothing.
  Needs a window wider than 4:3 (most are) and the Bars aspect.
- Hold a button to show a panel over the paused game. Covers the game and
  needs a spare button.
- A page in the Esc menu. Nothing on screen during play.

## What the player sees

- In a fight, each bar shows its fighter's name, a one-line button key in
  that player's own controls (e.g. punches `X Y RS↑`, kicks `A B RS→` on
  their gamepad, `J U I` / `K L O` on the keyboard), then the moves by
  section: Special, Super, Claytality, then Throws and taunts.
- Each move: its name, and its input with arrows. → always means toward the
  opponent and ← away, so a list is right whichever side the fighter is on.
  P / K mean any punch / kick; a specific strength shows that player's
  button.
- The text shrinks to fit the bar's height and width; if it still cannot fit
  at the smallest readable size, the last sections are left out (never
  clipped mid-line, never spilling over the picture).
- Nothing shows in menus, at character select, or when there is no bar
  (a 4:3 window, or the Stretch aspect).
- On/off: Esc → Game → "Move lists in the side bars", on by default, saved.

## How it works

- **Which fighters.** The game keeps each player's fighter number in RAM:
  0x0D6543 (player 1) and 0x0D654F (player 2). Both read 255 outside a
  fight and take the fighter's number while its stage loads, then hold it.
  Found by comparing memory across runs that picked different fighters, and
  checked for all 16:
  0 Frosty, 1 Blob, 2 Bonker, 3 Boogerman, 4 Dr. Kiln, 5 Earthworm Jim,
  6 High Five, 8 Houngan, 9 Ickybod Clay, 10 Kung Pow, 11 Lady Liberty,
  12 Lockjaw Pooch, 13 Sumo Santa, 14 Taffy, 15 T-Hoppy, 16 Zappa Yow Yow
  Boyz (7 is unused). Any other number shows nothing.
- **The move data** is facts (names and inputs) compiled from MKKomplete's
  Sculptor's Cut list (icemantraveler.github.io/mkksg, the only source
  reachable; GameFAQs, StrategyWiki and the fan wiki refuse automated
  reads), written in our own data file `crates/cfgame/src/moves.toml` in a
  compact notation (D DF F P, hold B, ...). Nothing from the ROM.
  Inputs there assume facing right, so F/B are forward/back as above.
- **Buttons.** The game's three strengths map to N64 buttons: punches
  weak B, medium C-left, strong C-up; kicks weak A, medium C-down, strong
  C-right. The key line and specific buttons are looked up in the player's
  bindings (gamepad first if they have one connected, else keyboard).
- **Drawing.** egui, which already draws the menu, paints the two bars each
  game frame inside the rectangles `render::viewport` leaves free.

## Tests

- Every fighter number 0–16 except 7 has a list; every input in the data
  parses; the data names all 16 fighters.
- The notation renders as expected (D DF F P → ↓↘→ P; hold B, F+P →
  hold ←, →+P; WP shows the player's weak-punch button).
- The fit: a list too long for a short bar drops whole sections, and never
  returns lines wider or taller than the bar.
- A ROM test: in a scripted fight, the two RAM numbers name the fighters
  picked (Frosty vs Dr. Kiln, and a secret fighter).

## Left to the builder

Fonts, colours, spacing; exact shrink steps.
