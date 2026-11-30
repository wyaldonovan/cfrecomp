CLAY FIGHTER: SCULPTOR'S CUT - PC VERSION WITH ONLINE PLAY
==========================================================

This runs Clay Fighter: Sculptor's Cut (Nintendo 64, USA) on Windows or
Linux, at high resolution, with online play against a friend.

The game itself is NOT included. You need your own copy of the ROM file:

    Clay Fighter - Sculptor's Cut (USA)   (.z64, .v64 or .n64)

Online, both players need the same ROM dump and this same download.


GETTING STARTED
---------------

1. Unzip this folder anywhere (for example your Desktop or Documents).
   Keep cfgame.exe in its folder: it saves its settings next to itself.

2. Double-click cfgame.exe.

   If Windows says "Windows protected your PC", click "More info", then
   "Run anyway". This happens because the program is not signed.

3. The first time, the game asks for your ROM file. Pick it. It then
   prepares the game for your PC, which takes a few seconds, and starts.

Windows 10 or 11, 64-bit, with a graphics card from the last ten years.
Nothing else to install.


ON LINUX
--------

Use the -linux download (a .tar.gz). Unpack it and run the game from its
folder:

    tar xf ClayFighter-*-linux.tar.gz
    cd ClayFighter-*-linux
    ./cfgame

64-bit x86 Linux with a Vulkan graphics driver (Mesa or NVIDIA), and the
usual desktop libraries (GTK 3 for the "Choose ROM" window, ALSA or
PipeWire for sound). Most desktop distributions have all of these.

Controllers: if a pad is not seen, your user may need permission to read
it (most distributions allow this already; Steam's controller rules or
adding your user to the "input" group fix it on the rest).

A Windows player and a Linux player can play each other online when both
downloads come from the same release.


CONTROLS
--------

Keyboard (player 1):
    Move              Arrow keys or W A S D
    Punches           J  U  I      (weak, medium, strong)
    Kicks             K  L  O      (weak, medium, strong)
    Start             Enter
    Z / L / R         Space / Q / E
    Menu              Esc

Controllers: Xbox, PlayStation (DualShock 4, DualSense), Switch Pro,
8BitDo, N64-style USB pads and adapters (8BitDo 64, NSO N64, Mayflash,
Raphnet, Hyperkin...) and hundreds of others are recognised; plug in before
or after starting. A pad the game does not recognise still works: under
Esc > Controls, click a control and press the button you want for it.
With a controller, Back / View (or the guide button) opens the menu, the
d-pad moves, A chooses and B goes back. Change any of this under
Esc > Controls.

If a controller is not seen at all, run cfgame.exe from a command prompt:
the line "cfgame: gamepads: ..." lists every controller it found. Send
that line to whoever gave you this game.

All the secret fighters are available from the start: at character
select, move to a "?" box and press R to cycle through them.

The game fills a 16:9 screen, showing more of each arena than the
original 4:3 picture (Esc > Video > Picture chooses 16:9 or 4:3; online
play works the same whichever each player picks). During a fight, panels
over the picture's sides show every move of both fighters (in 4:3, the
black bars beside the picture do); Esc > Game turns them off.


PLAYING ONLINE: THE PLAYER LIST
-------------------------------

Esc > Online shows everyone online right now (with the same download).
Choose a name the first time. Click Challenge next to a player; they get a
notice at the top of their screen and answer on their Online page. When
they accept, the two games connect by themselves and restart for the
match. Whoever challenges is player 1 (left side); whoever is challenged
is player 2 (right side). Each of you uses your own controls.

Your name and status are public to everyone in the list. The lobby
servers (public Nostr relays) see your internet address, as any website
you visit does; other players get it only when you play them, encrypted.
Opening Esc > Online joins the list; "Leave the player list" leaves it.
"Hide" removes a player from your list for good.
The player list needs the standard USA ROM dump.


PLAYING ONLINE WITH A CODE
--------------------------

Under "Play a friend with a code": one player hosts, the other joins.
No account and no server: the two games connect straight to each other.

Host:
  1. Esc > Online > Host a match.
  2. A code appears. Click Copy and send it to your friend (Discord, text...).
  3. Wait. The match starts by itself when your friend joins.

Join:
  1. Esc > Online, paste the code into the box, click Join.

If Windows Firewall asks whether cfgame may use the network, click
"Allow" (tick "Private networks" and, if you play over the internet from
a public network, "Public networks").

Both games restart from the beginning. The host is player 1 and picks the
mode and menus (choose VS mode). Each player uses their own Player 1
controls.

During an online match:
  - Nobody can pause. The Esc menu does not stop the game; your
    controller does nothing while it is open.
  - After each fight you are back at character select: pick again for a
    rematch.
  - If someone leaves or the connection drops, both get a Rematch button,
    which reconnects with the same code.

If it does not connect:
  - The joiner's game shows a REPLY CODE. Send it to the host; the host
    pastes it into the reply box on their screen and clicks Use. Most
    connections that fail otherwise work this way.
  - Still nothing: you are both behind strict routers. The host can
    forward the UDP port named in the message in their router's settings,
    or you can play over a shared virtual network (any LAN-over-internet
    tool) using the same steps.
  - "The other player has a different version" means you are not running
    the same download: both use the same zip.
  - "The other player has a different ROM" means your ROM files differ.

If the two games ever stop matching (very rare), the match stops and a
file named desync-....txt is saved next to cfgame.exe. Send it to whoever
gave you this game.

Input delay is chosen from your connection automatically (Esc > Online
to set it yourself).


FILES
-----

cfgame.exe (cfgame on Linux) the game
cfgame.toml                 your settings (created on first run)
LICENSE.txt                 the licence of this program (MIT)
THIRD-PARTY-LICENSES.txt    licences of the libraries and fonts it uses

Clay Fighter is a trademark of its owners. This program contains no part
of the game; it runs the copy you own.
