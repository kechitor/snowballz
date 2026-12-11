Developing SnowballZ
====================

How to build and run the game is in `README.md`. This file is for working on
the game itself.

Building
--------
The game has **no Rust dependencies** (no crates): SDL2 is opened at run
time, and the PNG, JPEG, zip, TrueType and Ogg Vorbis decoders are part of
the game. `cargo build` works offline and needs no `-dev` packages.

The program is `target/release/snowballz`. It looks for `data/` and `maps/`
in the current folder, then next to the program and in the folders above
it, so you can start it from anywhere inside this folder. On Windows,
release builds open no console window (debug builds do).

Making releases
---------------
* **All three systems at once (GitHub):** `.github/workflows/release.yml`
  builds and tests the game on Linux, Windows and macOS and packages each
  with SDL2. Publish a release (*Releases -> Draft a new release*, tag such
  as `v0.9.6`) and the three packages are added to it after about 10
  minutes. You can also start it by hand (*Actions -> Release -> Run
  workflow*): give it the tag of an existing release to add (or refresh)
  the packages there, or leave the tag empty and download the packages from
  the run.
* **On your own computer:**
  * Linux: `bash tools/make-release.sh linux` (bundles your system's SDL2;
    also makes the AppImage if `appimagetool` is installed)
  * macOS: `bash tools/make-release.sh macos` (downloads SDL2.framework; run
    `rustup target add aarch64-apple-darwin x86_64-apple-darwin` first for
    an app that runs on both kinds of Mac)
  * Windows: `powershell -ExecutionPolicy Bypass -File tools\make-release.ps1`
    (uses `SDL2.dll` from this folder, or downloads it)

  The package lands in `dist/`.
* The version in the package names and in the game is the one in the
  `VERSION` file (it can have four numbers, like `0.9.8.1`); use the same
  number for the release tag (`v0.9.8.1`).

Online play
-----------
The host's game is the server; players connect to it directly (TCP port
5555, IPv4 and IPv6). There is no relay or other server in between.

* The host asks the router to open the port (UPnP); `upnp = 0` in the
  `[network]` section of the settings file turns that off.
* `net.rs` is the connection layer: length-prefixed frames, a handshake
  (`Hello` -> `Welcome` / `Refused`, which checks both sides run the same
  protocol, `net::PROTOCOL`), pings every second with a 15 second timeout,
  and one writer thread per connection that sends everything queued at
  once. Bump `PROTOCOL` whenever a message changes.
* `game.rs` keeps the lobby (who is in, the next map) and its connections
  across matches; `lobby.rs` draws it. A match starts with `MatchLoad`;
  each player loads the map, says `ClientFinishedLoading` and gets the
  whole match as it stands (`send_match_state`: players, igloos, penguins,
  walls, alliances, power-ups...), which is also how players join a match
  that is already running. `MatchEnd` sends everybody back to the lobby.
* What has no message of its own (walls, alliances, power-up timers,
  statistics, class changes, computer players' levels) goes as
  `Msg::Control` text, handled by the modules' `host_message` /
  `client_message`.

How the game is built
---------------------
SnowballZ 0.9.5.1 was written in Python 2 with rabbyt / OpenGL; this version
is a port to Rust. Its modules, next to the Python ones:

| Python module | Rust module |
|---------------|-------------|
| `snowballz.py` (Main / ServerMain / ClientMain) | `main.rs`, `game.rs` |
| `gfx.py`, `textures.py`, `font.py` | `gfx.rs` (SDL's GPU renderer), `ttf.rs`, `image.rs`, `png.rs`, `jpeg.rs`, `inflate.rs` |
| `terrain.py` | `terrain.rs` (textured triangles, like the original OpenGL mesh) |
| `map.py`, `data.py`, `player.py`, `plugin.py` | `world.rs`, `zip.rs`, `ini.rs` |
| `unit.py` | `unit.rs` |
| `snowball.py` | `snowball.rs`, `effects.rs` |
| `buildings/*` | `igloo.rs` |
| `ai.py` | `ai.rs` |
| `networking.py` | `net.rs` (framed messages, handshake, pings; a reader and a writer thread per connection; IPv4 + IPv6) |
| - | `upnp.rs` (router port forwarding: SSDP + SOAP), `online.rs` (hosting status), `lobby.rs` (the online lobby's screen), `chat.rs` (the chat and its panel), `wall.rs` (snow walls), `path.rs` (the way round walls) |
| `ctrl.py` | `ctrl.rs` |
| `display.py` | `display.rs` |
| `selectctrl.py`, `minimap.py` | `hud.rs` |
| `events.py`, `plugins/*` | `plugins.rs` (power-ups, conquer and gather victories) |
| `menu.py`, `ui.py`, `backgrounds.py` | `menu.rs`, `ui.rs`, `backgrounds.rs` |
| `settings.py`, `crashlog.py` | `settings.rs`, `crashlog.rs` |
| pygame.mixer | `audio.rs` + `vorbis.rs` (the game's own Ogg Vorbis decoder, SDL audio) |

* Drawing uses SDL's accelerated renderer (OpenGL / Direct3D / Metal). With
  SDL older than 2.0.18 the terrain is drawn as flat tiles (no elevation
  shading).
* The settings file is the one the Python version used. The network
  messages started out as the Python version's, but are framed and have a
  handshake now, so this version can't play with the Python one.
* The warning sounds are made by `tools/sounds/make_sounds.py` into
  `data/sounds/` (16-bit WAV files: they can be replaced).
* A crash report has the game, system, SDL version, video driver, renderer
  and the full backtrace. An error inside a single frame is logged and the
  game carries on; only a frame that keeps failing ends it.

Pictures
--------
The pictures are rendered from the original Blender files, which are from
Blender 2.42-2.45 and need Blender 2.79 (newer versions lose their
animations and materials). BLENDS_DIR is the folder with those files;
`crystalempty.blend`, `snowballerfrozen.blend`, `smallcrystalrush.blend` and
`whiteforest.blend` are made there from the originals when missing.

* The penguin sprite sheets, trees, ice pinnacles, igloo, towers, schools and
  training camps, crystals, frozen penguins (with their outfits in the team
  colour), markers and snow walls, at 4 times the old size; the fish holes,
  which have no Blender files, are painted pictures (`tools/sprites/painted/`):

      python3 tools/sprites/make_sprites.py BLENDS_DIR path/to/blender-2.79

  After the school's or training camp's construction pictures change, measure
  where their builders stand (as close as a penguin gets without overlapping
  the half-built walls) and paste the arrays it prints into `src/hall.rs`
  (`--show out.png` draws them):

      python3 tools/sprites/measure_halls.py

* The full screen backgrounds (menu, loading, winner, loser), wide enough
  for 21:9, and the maps' pictures, into the map files:

      python3 tools/sprites/make_backgrounds.py BLENDS_DIR path/to/blender-2.79

* The game's icon (`icon.png` and the packages' icons in `tools/release/`):

      python3 tools/sprites/make_icon.py BLENDS_DIR path/to/blender-2.79

* The wallpaper at the top of `README.md` (`wallpaper.png`):

      python3 tools/sprites/make_wallpaper.py BLENDS_DIR path/to/blender-2.79

* The menus' and panels' pictures (buttons, text fields, the selection
  panel, the mouse cursor, the easel under a map's picture, the lobby's
  igloo):

      python3 tools/sprites/make_ui.py BLENDS_DIR path/to/blender-2.79

* Drawn without Blender: the ground's snow and ice (`make_terrain.py`), and
  the small effects - snowballs, imprints, footprints, smoke, snowflakes,
  the selection box, the frozen penguin's flag (`make_effects.py`):

      python3 tools/sprites/make_terrain.py
      python3 tools/sprites/make_effects.py

  and the power-ups (`make_powerups.py`, into `plugins/powerup/`):

      python3 tools/sprites/make_powerups.py

  and the pieces the in-game HUD's panels are drawn with (`make_hud.py`,
  into `data/hud/`; the drawing is in `src/glass.rs`):

      python3 tools/sprites/make_hud.py

  Run `make_terrain.py` before `make_ui.py` (the selection panel uses the
  ice).

The game draws each picture at its old size and uses halved copies when
zoomed out, so a picture at the old size still works. `SNOWBALLZ_LOOK=fx,fy[,zoom]`
points the view at a spot of the map (fractions of its size), and
`SNOWBALLZ_SELECT=1` selects your penguins (to see the command bar), for
screenshots with `SNOWBALLZ_SHOTS`.

Snow mounds in the maps
-----------------------
The snow mounds of iceland, crystalcrises and whiteforest are saved in the
maps (a white pixel at each mound's top left tile in resources.png). The
layouts are listed in `tools/maps/place_snow_mounds.py`; change them there
and run

    python3 tools/maps/place_snow_mounds.py

Maps with no mounds get them from the game (`World::snow_pairs`).

Tests
-----

    cargo test --release

checks the decoders against every game image, map and music track (the Ogg
Vorbis decoder matches libvorbis to within float rounding), the font, that
every network message survives its frame (and broken ones are refused
without a crash), the handshake (welcomed and refused) and pings between a
host and a player, the router port forwarding against a pretend router,
IPv4 / IPv6 hosting, and the walls' geometry (lines, fronts, ice costs).

For automated play the game reads a few environment variables:
`SNOWBALLZ_AUTOPLAY=1` (the AI plays for you), `SNOWBALLZ_TIMESCALE=1000`
(10x game speed), `SNOWBALLZ_QUIT_AFTER=<ms>`, `SNOWBALLZ_STATS=<ms>`,
`SNOWBALLZ_SHOTS=<ms>:<file.png>,...`, `SNOWBALLZ_SKIP_END=1`,
`SNOWBALLZ_AUTOSTART=<ms>` (a server starts on its own),
`SNOWBALLZ_NO_MUSIC=1`, `SNOWBALLZ_CONFIG=<ini file>`, `SNOWBALLZ_NO_UPNP=1`,
`SNOWBALLZ_SSDP_ADDR=<ip:port>` / `SNOWBALLZ_UPNP_LOCATION=<url>` (talk to a
test router instead of the real one), `SNOWBALLZ_END_AFTER=<ms>` (a host
ends each match after that long, back to the lobby; with
`SNOWBALLZ_AUTOSTART` the next one starts by itself),
`SNOWBALLZ_LOBBY_SHOT=<ms>:<file.png>` (a screenshot of the lobby),
`SNOWBALLZ_WALL_TEST=1` (walls round the other igloos and an attack on
one; a player's workers build a wall), `SNOWBALLZ_RING_TEST=1` (a ring of
two layers round my igloo: does anybody get shut in between them? `=2`
lists who and where), `SNOWBALLZ_STOP_TEST=1` (my penguins stopped with
O, then a wall planned through one of them: does it get built, and from
which side do the builders work? how often do the stopped snowballers
step? `=nowall`: no wall; `=idle`: no orders and no wall, to compare), `SNOWBALLZ_SNOW_TEST=1` (my workers sent to the snow mounds: my snow
every 2 s, then a wall planned with it; `=2` also lists each worker), `SNOWBALLZ_ICE_TEST=block` / `=mound` (my workers sent to the
blocks or the mounds of ice: my ice every 2 s, then an ice upgrade paid
with the first ice),
`SNOWBALLZ_TOWER_TEST=1` (my workers build a tower by my igloo, my
snowballers go up it; `=take`: then 3 enemy snowballers go up and fight
them on the deck, `=demo`: the same with my other snowballers sent away,
`=fail`: just 1 goes up, `=down`: mine come down), `SNOWBALLZ_TOWER_LOG=1` (towers taken, invaders
thrown out),
`SNOWBALLZ_HALL_TEST=1` (my workers put up a school and a training camp by my
igloo; how far they are every second; use it with `SNOWBALLZ_NO_COUNTDOWN=1`;
`=play`: then the camp trains snowballers that fetch a power-up and go to a
rally point, my snowballers buy power-ups, a trip is called off and refunded,
Repeat and Cancel are tried, and the camp's panel shows
(`SNOWBALLZ_HALL_SHOW=school`: the school's); `=online` on a host and a
player: the host builds them for every human player and the player's game
uses them through its requests; `=capture`: a computer player takes the igloo
my school and camp stand by, then I take it back; `SNOWBALLZ_HALL_ZOOM=<zoom>`
looks closer),
`SNOWBALLZ_AI_RICH=1` (every igloo gets 100 fish, 100 snow and 60 ice at the
start: the computer players' buildings come within a couple of minutes),
`SNOWBALLZ_RAID_TEST=1` (with `SNOWBALLZ_AUTOPLAY=1`: an enemy tower by my
igloo with one of theirs up it, which my computer player should take; `=walls`:
an enemy wall below my igloo, which it should take down),
`SNOWBALLZ_THROW_LOG=1`, `SNOWBALLZ_SIEGE_LOG=1` (each
change of an igloo's invasion: the penguins inside per team, the team in
the lead, the takeover's progress; and how it ended).
