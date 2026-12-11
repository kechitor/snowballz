# SnowballZ

A real-time strategy game in which you lead a colony of penguins in a
snowball fight.

![SnowballZ](wallpaper.png)

About the game
--------------
Each player starts with igloos full of penguins. **Snowballers** throw
snowballs at enemy penguins until they freeze, and take over enemy igloos.
**Workers** gather fish, crystal and snow and build snow walls. Depending on the
map, you win by taking every enemy igloo, or by being the first to bring
home a number of loads of crystal or fish.

Play against the computer, or online with your friends.

Download and play
-----------------
Download the package for your system from the
[releases](../../releases) and unpack it:

| System | Package | Start |
|--------|---------|-------|
| Windows (64-bit) | `snowballz-<version>-windows-x64.zip` | double-click `snowballz.exe` |
| macOS (Apple Silicon and Intel, 10.13+) | `snowballz-<version>-macos.zip` | open `Snowballz.app` |
| Linux (x86-64, glibc 2.34+: Ubuntu 22.04 / Debian 12 / Fedora 35 or newer) | `snowballz-<version>-x86_64.AppImage` | make it executable (Properties, or `chmod +x`), then double-click |
| Linux, as a folder | `snowballz-<version>-linux-x64.tar.gz` | run `./snowballz` |

Everything the game needs is in the package. Each package has a `PLAY.txt`
with the details, such as the first-start warning Windows and macOS show
for unsigned programs, and adding the game to the Linux applications menu.

Run from source
---------------
You need **Rust** (from <https://rustup.rs>) and the **SDL2** library:

| System | Install |
|--------|---------|
| Debian / Ubuntu / Mint | `sudo apt install libsdl2-2.0-0` |
| Fedora | `sudo dnf install SDL2` |
| Arch | `sudo pacman -S sdl2` |
| macOS | `brew install sdl2` |
| Windows | put `SDL2.dll` (from <https://github.com/libsdl-org/SDL/releases>, an SDL **2**.x release, file `SDL2-<version>-win32-x64.zip`) in this folder |

On Windows, if `cargo` says *link.exe not found*, either install the *Build
Tools for Visual Studio* with "Desktop development with C++", or use Rust's
GNU toolchain for this folder: `rustup toolchain install
stable-x86_64-pc-windows-gnu` then `rustup override set
stable-x86_64-pc-windows-gnu`.

Then, in this folder:

    cargo run --release                          # the menu
    cargo run --release -- --single whiteforest  # skip the menu
    cargo run --release -- --server [map]        # host an online game
    cargo run --release -- --client <address>    # join one

How to play
-----------

### Loadout
Before a match you choose how your igloo's penguins are split between
snowballers and workers. The map decides how many penguins each igloo gets;
you decide the mix, from all workers to all snowballers.

* Single player: on the map page, with the **-** and **+** buttons under the
  map's description.
* Online: in the lobby, with the **-** / **+** buttons or the Left / Right
  arrow keys, until the host presses `S`. Every player chooses their own, and
  only sees their own.
* Your choice is remembered for each map. Each computer player gets a random
  mix.

### A match
Every match starts with a 3, 2, 1, Go! countdown: nobody moves until "Go!",
but you can look around and give orders already. Every player gets a random
team colour at the start of each match.

When one of your igloos is being taken, or your penguins are hit somewhere
you aren't looking, an alert shows at the top left with a warning sound.
Click it, or press `J`, to look there.

After the match, the winner / loser screen lists every player's numbers:
enemy penguins frozen, own penguins lost, snowballs thrown and direct hits,
loads of fish and crystal brought home, igloos taken, wall tiles built and
power-ups picked up.

### Power-ups
Every minute power-ups drop at random places (the countdown is at the top of
the screen). A snowballer picks one up by walking over it and keeps it until
it is frozen: then the thrower takes it, or it drops in the snow.

* **Rapid fire** (red diamond): makes snowballs three times as fast and keeps
  two in hand.
* **Range** (yellow circle): throws from further away, and its snowballs
  always find their target.
* **Defense** (blue shield): 4 more warmth, near misses don't hurt, direct
  hits take 1 warmth instead of 3, and it warms up by itself outside the
  igloo.

### Alliances
Press `P` in a match for the alliances panel: every other player, with an
**Offer alliance** button. An offer to you pops up at the top of the screen:
**Accept** (`Y`) or **Reject** (`N`); unanswered, it runs out after a minute.

* Accepting costs both sides 10 fish.
* Allies' penguins don't throw at each other, and allies can't take each
  other's igloos.
* Allying with a player who already has allies joins the whole alliance.
* Allies win together: on conquer maps when the alliance holds every igloo,
  on crystal maps when the alliance has the amount times its size.
* Computer players make and answer offers too, and hold grudges.

### Snow walls
Workers build walls out of snow bricks, take them down again, and can give them
an ice upgrade. Walls belong to nobody: what matters is which way they face.

* **Front and back:** every wall has a front (marked with small orange
  arrows on the ground) and a back. Snowballs thrown from **behind** a wall
  fly over it, so penguins behind a wall can attack whoever is in front of
  it. Snowballs thrown from **in front** at penguins up to 3 tiles behind the
  wall hit the wall instead.
* **Breaching:** a finished wall blocks the way for every penguin. Attackers
  in front of a wall they can't get round knock tiles out of it with
  snowballs (each tile takes 8 hits, ice 20), then walk through the gap. From
  behind, snowballs can't break a wall: use workers.
* **Snow wall (`B`):** select workers, press `B`, **drag** the wall's line on
  the ground (straight, in 8 directions, up to 32 tiles), let go, then
  **click on the side the front should face**. Each tile costs 1 snow
  (paid when planned; tiles taken off before they stand give it back) and
  takes 2 seconds of work, shared by the workers. Hold `Shift` to place
  several; right click (or `Escape`) draws the line again / stops. Tiles in
  the way (trees, pinnacles, fish holes, crystal, snow mounds, igloo doors,
  other walls) are left out, and so are the tiles you have no snow for.
* **Snow:** gathered at **snow mounds** (3 x 3 tiles; they never run out):
  right-click one with workers. Digging takes half the time of fishing or
  mining crystal, and each trip brings home 5 snow. Maps without mounds get
  one halfway between each two neighbouring igloos (with an odd number of
  igloos, the one left over shares another with its nearest neighbour).
* **Ice upgrade (`U`):** drag a box over finished snow wall: 1 ice for every
  8 tiles, 2 seconds of work a tile. Ice is gathered at **blocks of ice**
  (they run out and come back at midnight, like crystal) and **ice mounds**
  (3 x 3 tiles, never run out, but slower to dig than crystal).
* **Take down (`T`):** drag a box over wall tiles and the workers take them
  apart: 3 seconds a tile from behind, 4 times as long from the front.
  Planned tiles go at once. This is also how penguins walled in get out.
* Right-click a wall with workers to build / patch up / finish it; with
  snowballers, to knock it down (from its front).
* Builders work from **behind** the wall (waiting for a place there if it
  is taken), out of reach of what the wall faces. Only when there is no
  room behind, or the space behind is a gap the walls would close (two
  layers of wall), do they work from the front. Nobody can step onto a wall tile that
  is going up, and a penguin standing on one is moved off it.

### Schools and training camps
Select workers and use the **School** or **Training camp** button in their
command bar, then click where it goes (4 x 4 tiles, not right by an igloo, a
tower or another one). A school costs 10 fish, 20 snow and 10 ice, a training
camp 30 snow and 10 ice, paid when placed; either takes 90 seconds of work for
one worker (more workers build faster;
right-click it with workers to help). Click one of yours to see its panel in
place of the command bar (`Escape` or a click elsewhere closes it). Penguins go
in and come out by its back door, like an igloo's.

A school or training camp goes with the igloo nearest to it: whoever takes
that igloo takes it too, finished or not. A dashed line shows which igloo
that is when you place one or click it (placing one by somebody else's igloo
warns you). A taken camp's training is called off (its old owner gets the fish
back) and its settings start afresh; the old owner's pupils come out with
their fish back.

* **School:** snowballers buy power-ups there: **Rapid fire** 2 fish,
  **Defense** 4 fish, **Range** 4 fish. Select snowballers and press `Q` / `E`
  / `R`, or use the buttons that show up in their command bar once you have a
  school (they show what it costs, and how many already have it). The ones
  without that power-up walk to your nearest school (paid at once), go in by
  its back door for 5 seconds, safe from snowballs, and come out with it; then
  they go back to their place, or back up their tower. One that had another power-up leaves it
  at the school's door for somebody else. The fish comes back if a trip is cut
  short: frozen or too cold on the way, sent somewhere else, stopped (`O`), or
  sent to change class. A new order for one already inside: it finishes first,
  then goes. A school's power-up is like one found on the map: one each, and
  lost when frozen.
* **Training camp:** trains new snowballers (not workers), 5 fish and 20
  seconds each, paid when queued. In its panel: **Train** (`Q`; `Shift`+`Q`:
  5) adds to its queue (up to 20), **Cancel** (`Delete` / `Backspace`) takes
  the last one off with its fish back, **Repeat** (`R`) trains another
  whenever the queue runs out, while the fish lasts, and **Then school** (`E`)
  sends each new one to a school for a power-up first (rapid fire, defense or
  range; paid then). Right-click the map (or the minimap) to set where new
  snowballers go; right-click the camp, or press **Rally point**, to clear it
  (they then wait in front of the camp). They come out of its back door and
  live in your igloo nearest the camp.
* Computer players (Normal and Hard) build and use them too.

### Computer players
Each computer player has a level: **Easy**, **Normal** or **Hard**. New games
use the level set in Settings; during a match the host (or the single
player) can change any of them in the players panel (`P`). They gather,
attack, defend their igloos and make alliances; Normal and Hard use
everything else too: they pick up power-ups, switch penguins between worker
and snowballer, build walls and give them ice, put up a training camp, a
school and towers by their igloos (Hard: two towers) and fetch the snow and
ice for them, man their towers, train snowballers (that first fetch rapid
fire from their school), send snowballers to school for power-ups, attack in
formation, climb and take enemy towers by the fighting or by their igloos,
and take down enemy walls built right by their igloos. Building up a long
time, they grow impatient and attack sooner.

Controls
--------

| Input | Action |
|-------|--------|
| left drag | select penguins |
| right click | send the selected penguins there. What you click decides what they do: workers gather from a fish hole / crystal; snowballers chase an enemy penguin and throw at it until it is frozen; any penguin picks up a power-up or enters an igloo |
| middle click | same, running |
| right click again (anywhere, within 4 seconds) | same, running: they drop what they are doing and go there without stopping to fight or make snowballs |
| click a penguin type in the panel (bottom right, next to the minimap) | keep only that type selected; the arrow disbands them |
| `O` | stop: the selected penguins drop their orders and jobs (gathering, building walls, chasing) |
| `P` | the alliances panel; `Y` / `N` accept / reject an alliance offer |
| `J` | look where the last alert happened; or click the alert |
| `B` (workers selected) | snow wall: drag its line, let go, then click the side its front faces; `Shift` keeps placing, right click / `Escape` redraws or stops |
| `U` (workers selected) | ice upgrade: drag a box over snow wall (1 ice for every 8 tiles) |
| `T` (workers selected) | take wall tiles down: drag a box over them |
| right click a wall | workers: build / patch up / finish it; snowballers: knock it down (from its front) |
| `Q` / `E` / `R` (snowballers selected, a finished school of yours) | they go to school for rapid fire (2 fish) / defense (4 fish) / range (4 fish); only the ones without it go |
| left click your school or training camp | its panel instead of the command bar; `Escape` closes it |
| `Q` / `Shift`+`Q`, `Delete`, `R`, `E` (your training camp selected) | train 1 / 5 snowballers, cancel the last one, Repeat on / off, the power-up new ones fetch first; right click the map: where they go |
| `X` | change the class of the selected penguins (worker ⇄ snowballer): they go into their igloo and 10 seconds later come out as the other class; 1 fish each |
| `Ctrl`+`1`..`9` | make the selected penguins a squad |
| `Shift`+`1`..`9` | add the selected penguins to that squad |
| `1`..`9`, or click a squad's button (bottom left) | select that squad; press / click twice quickly to look at it |
| `Space` | hide / show the minimap: click or drag on it to move the view, right click to send the selected penguins there |
| mouse wheel / `Page Up` / `Page Down` | zoom |
| move the mouse to the screen edge / arrow keys / `W` `A` `S` `D` | scroll |
| `Home` | jump to your igloo |
| `Enter` | chat (bottom left); `>name message` whispers to one player (`Tab` completes the name); while typing, the mouse wheel / `Page Up` / `Page Down` scroll back |
| `Ctrl`+`V` (Mac: `Cmd`+`V`) | paste into the chat line |
| `Ctrl`+`C` | copy the newest chat message (while typing: copy the line you typed; `Ctrl`+`X` cuts it) |
| `.` / `,` | reply to the last whisper / whisper the last player again |
| `C` | clear the chat messages |
| `F3` | show / hide the FPS counter |
| `F11` | fullscreen on / off |
| `Escape` | the game menu: *Return to game*, *Settings*, *Quit game* (online: *End match* for the host, *Leave match* for the others, back to the lobby); a single player game pauses while it is open |

Online games
------------
The computer that hosts a game is the server; nothing else is needed.

* **Host:** *Online -> Host a game*, pick a map. The lobby shows how friends
  can join, each with a **Copy** button:
  * **Internet**: your public address. The game asks your router to open
    TCP port **5555** for it.
  * **Same network**: for players at home / on the same Wi-Fi.
  * **IPv6**: shown when your computer has a public IPv6 address.

  Pick the map with *Previous* / *Next* (or the Up / Down keys) and press
  `S` (*Start match*) when everybody is in.
* **Join:** *Online -> Join a game*, type or paste the address and press
  `Enter`. Addresses can be `203.0.113.7`, `203.0.113.7:5556`,
  `[2001:db8::5]:5555` or a host name.
* **The lobby stays open between matches.** When a match ends everybody
  comes back to the lobby: chat, change your penguins, and the host picks a
  map and starts the next match. The host's *End match* (Escape menu) ends a
  match for everybody; another player's *Leave match* goes back to the lobby
  while the computer plays on for them, and *Join the match* (`J`) gets them
  their igloo back.
* The lobby shows everybody's **ping**. A player whose connection stays
  silent for 15 seconds is dropped, and the computer takes over their
  penguins. Coming back with the same name gives them their igloo back.
* **If the router can't open the port**, the lobby says so: forward TCP port
  5555 to the address shown under *Same network* in the router's settings,
  and give friends your public address. If your internet provider puts
  several homes behind one public address, use IPv6 or a virtual-LAN program
  such as ZeroTier or Tailscale.
* The first time you host, Windows and macOS ask whether the game may accept
  connections: allow it. On Linux with a firewall (`ufw`, `firewalld`),
  allow TCP port 5555.
* A player who loses their last igloo keeps watching the match until
  somebody wins, or goes back to the lobby with `Escape` -> *Leave match*.
* Someone joining while a match runs goes straight into it, with a free
  igloo or one played by the computer.
* Everybody needs the same version of the game: a different version is told
  so when joining.
* `snowballz --server [map]` hosts without the menu (for example on a
  server); the addresses are printed in the terminal.

Map editor
----------
*Map editor* in the main menu makes new maps or changes existing ones.

* **New map** (80, 120 or 160 tiles square) or **Change a map**.
* Tools on the left: **Snow** / **Ice** (the ground), **Raise** / **Lower** /
  **Smooth** (hills; hold the button), **Trees**, **Pinnacles**, **Fish**,
  **Crystal**, **Snow mound** (a click places a 3 x 3 mound), **Eraser**, **Igloo** (one per player, at least 2), and the
  **Rapid fire** / **Range** / **Defense** power-ups. The left button paints,
  the right button removes things; `-` / `+` (or `[` `]`) change the brush.
* The mouse wheel zooms, the middle button or the arrow keys / `W` `A` `S` `D`
  move the view, `Home` shows the whole map, `Ctrl+Z` undoes, `Ctrl+S` saves.
* **Map settings**: the name and description, the victory (take every igloo,
  or be the first to gather a number of loads of crystal / fish), the
  penguins each igloo starts with, and the **Music**: the game's usual music,
  one of its tunes, or your own Ogg Vorbis (`.ogg`) file dragged onto the
  editor window (saved inside the map, up to 25 MB).
* **Import a map...** brings in a map `.zip` from your computer (or drag the
  `.zip` onto the editor's window). It is checked and copied into your maps
  folder, never replacing a map that is there.
* **X** next to one of your own maps deletes it, after you confirm.
* **Save** puts the map in your own maps folder (`~/.snowballz_maps`;
  Windows `%APPDATA%\SnowballZ\maps`): it appears in Single Play and when
  hosting.
* **Test play** saves and starts a single player game on the map.
* To play a custom map online, every player needs the map file: send it to
  your friends and they put it in their own maps folder.

Settings
--------
Settings are kept in `~/.snowballz.ini` (Windows: `%APPDATA%\SnowballZ.ini`).

* **Game scale**: `Auto` picks a zoom from your screen height; `1x`, `1.5x`,
  `2x` force one.
* **Resolution** and **Fullscreen** apply at once.
* **Volume**, **Music** and **Sound effects**: drag the sliders (or use the
  mouse wheel on them).
* **Computer players**: the level of new games' computer players.
* **Smooth scaling**, **Frame rate** (60, 35 = the original, unlimited),
  **Day/Night cycles**, **Smoke**, **Footprints**, **Snowball detail**,
  **Name**, **Ice Cursor**.

If the game crashes
-------------------
A crash writes a report to `~/.snowballz_crash.log` (Windows:
`%APPDATA%\SnowballZ_crash.log`) and shows a message box. Please send that
file with bug reports.

License
-------
GPL v2 or later, like the original game - see `LICENSE`.
