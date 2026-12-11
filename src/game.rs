//! A game session (the Main / ServerMain / ClientMain classes of
//! snowballz.py): a single player match, or an online session - the lobby
//! (lobby.rs) and the matches played from it - with the network handlers
//! and the winner / loser screen.
//!
//! Online, the connections live as long as the lobby: when a match ends,
//! everybody goes back to the lobby, and the host can pick a map and start
//! the next one.  A match starts like this:
//!
//! 1. The host sends `MatchLoad`, loads the map and gives everybody in the
//!    lobby an igloo.
//! 2. Each player loads the map and says `ClientFinishedLoading`; the host
//!    answers with the whole match as it stands (`send_match_state`).
//! 3. Once everybody has loaded (or the host doesn't wait any longer) the
//!    host adds the computer players and sends `GameStart`.
//!
//! A player who joins the lobby while a match runs (or comes back to it)
//! goes through 2 and is straight in, taking over a computer player's
//! igloo - their own one if they had left it.

use crate::ai;
use crate::audio;
use crate::backgrounds;
use crate::chat::{self, Chat, Message};
use crate::clock::{self, Clock};
use crate::crashlog;
use crate::ctrl;
use crate::display;
use crate::gfx::{self, Font, Tex};
use crate::hud::Minimap;
use crate::menu::{GameType, MapInfo};
use crate::net::{self, ConnId, Event as NetEvent, Msg, Net};
use crate::online::Hosting;
use crate::sdl::{self, Rect};
use crate::settings;
use crate::terrain::Terrain;
use crate::unit;
use crate::world::*;
use std::collections::BTreeMap;

/// Test / automation switches, read from environment variables.
#[derive(Clone, Default)]
pub struct Hooks {
    /// end the program after this many (real) milliseconds of game
    pub quit_after: Option<u32>,
    /// (milliseconds, file) screenshots
    pub shots: Vec<(u32, String)>,
    /// the local player is played by the AI
    pub autoplay: bool,
    /// a host starts the match by itself after this many milliseconds
    pub autostart: Option<u32>,
    /// print a status line every N milliseconds
    pub stats: Option<u32>,
    /// no winner/loser screen
    pub skip_end: bool,
    /// a chat line to say once the game runs
    pub say: Option<String>,
    /// (server / single player) the local player's igloos go to an AI
    /// after this many milliseconds: a quick defeat for tests
    pub lose_after: Option<u32>,
    pub chill_after: Option<u32>,
    pub give_power: Option<String>,
    pub wall_test_done: bool,
    /// (host) end each match after this many milliseconds, like End match
    pub end_after: Option<u32>,
    /// (host) SNOWBALLZ_AI_RICH=1: every igloo gets fish, snow and ice at
    /// the start (the computer players' buildings sooner, for tests)
    pub rich_done: bool,
}

impl Hooks {
    pub fn from_env() -> Hooks {
        let num = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u32>().ok());
        let shots = std::env::var("SNOWBALLZ_SHOTS")
            .ok()
            .map(|v| {
                v.split(',')
                    .filter_map(|s| s.split_once(':'))
                    .filter_map(|(t, p)| t.trim().parse().ok().map(|t| (t, p.trim().to_string())))
                    .collect()
            })
            .unwrap_or_default();
        Hooks {
            quit_after: num("SNOWBALLZ_QUIT_AFTER"),
            shots,
            autoplay: std::env::var("SNOWBALLZ_AUTOPLAY").is_ok(),
            autostart: num("SNOWBALLZ_AUTOSTART"),
            stats: num("SNOWBALLZ_STATS"),
            skip_end: std::env::var("SNOWBALLZ_SKIP_END").is_ok(),
            say: std::env::var("SNOWBALLZ_SAY").ok(),
            lose_after: num("SNOWBALLZ_LOSE_AFTER"),
            chill_after: num("SNOWBALLZ_CHILL_AFTER"),
            give_power: std::env::var("SNOWBALLZ_GIVE_POWER").ok(),
            wall_test_done: false,
            end_after: num("SNOWBALLZ_END_AFTER"),
            rich_done: false,
        }
    }
}

/// The parts of a running match that aren't the world.
pub struct Session {
    /// time of day: 0 = midnight, 44 = noon, wraps at 88
    pub time: i32,
    pub last_time_tick: u32,
    pub terrain: Terrain,
    pub loading_alpha: f32,
    pub fps: f64,
    pub last_ai_tick: u32,
    pub last_alert_tick: u32,
    pub cursor: Tex,
    pub use_cursor: bool,
    pub minimap: Minimap,
    /// the Escape menu, while it is open
    pub game_menu: Option<crate::game_menu::GameMenu>,
    /// a single player game (the Escape menu pauses it)
    pub single: bool,
    /// hosting an online game (ending the match ends it for everybody)
    pub hosting_online: bool,
    /// the player chose Quit game / End match / Leave match
    pub quit_requested: bool,
    /// The start countdown: game time stands still until this (real)
    /// time, then "Go!" shows until `go_until`.
    pub countdown_until: Option<u32>,
    pub go_until: Option<u32>,
}

/// The countdown before a match (3, 2, 1) ...
pub const COUNTDOWN_MS: u32 = 3000;
/// ... and how long "Go!" stays.
pub const GO_MS: u32 = 900;

/// The host's id in the lobby (players get the next free ones; computer
/// players get `FIRST_AI_ID` and up, so they never take a player's id).
pub const HOST_ID: Pid = 1;
const FIRST_AI_ID: Pid = 100;
/// The most players in a lobby.
pub const MAX_MEMBERS: usize = 12;
/// A new connection that doesn't say hello this soon is dropped.
const HELLO_MS: u32 = 10_000;
/// The host waits this long for everybody to load a match.
pub const LOAD_WAIT_MS: u32 = 60_000;

/// A map's own music, written out of the map's zip to a temporary file
/// (its path), so that it can be played.
fn unpack_map_music(map: &str) -> Option<String> {
    let z = crate::zip::Zip::open(&crate::settings::map_path(map)).ok()?;
    let data = z.read(crate::editmap::MAP_MUSIC_FILE).ok()?;
    let safe: String = map.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let p = std::env::temp_dir().join(format!("snowballz-music-{}.ogg", safe));
    std::fs::write(&p, data).ok()?;
    Some(p.to_string_lossy().into_owned())
}

/// Where somebody in the lobby is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MemberState {
    Lobby = 0,
    Loading = 1,
    Playing = 2,
}

impl MemberState {
    fn from_u8(v: u8) -> MemberState {
        match v {
            1 => MemberState::Loading,
            2 => MemberState::Playing,
            _ => MemberState::Lobby,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            MemberState::Lobby => "in the lobby",
            MemberState::Loading => "loading...",
            MemberState::Playing => "in the match",
        }
    }
}

/// Somebody in the lobby.
pub struct Member {
    pub id: Pid,
    pub name: String,
    pub color: [u8; 3],
    /// (host) their connection; None: the host itself
    pub conn: Option<ConnId>,
    pub state: MemberState,
    /// round trip time in ms
    pub ping: u16,
    /// (host) their snowballers for the next match (None: the map's mix)
    pub loadout: Option<u16>,
}

impl Member {
    pub fn glcolor(&self) -> [f32; 3] {
        self.color.map(|c| c as f32 / 255.0)
    }
}

/// Where the session is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Lobby,
    /// the match is loaded: waiting for the others (or the host)
    Waiting,
    Playing,
}

pub struct Game {
    pub kind: GameType,
    /// the map of the match (in the lobby: of the next one)
    pub mapname: String,
    pub world: Option<World>,
    pub session: Option<Session>,
    pub(crate) phase: Phase,
    /// the network while no match holds it (in a match: `world.net`)
    pub(crate) net: Option<Net>,
    /// (online) my id, and who is in the lobby
    pub(crate) me: Pid,
    pub(crate) members: BTreeMap<Pid, Member>,
    /// (host) connections that haven't said hello yet, and since when
    pending: Vec<(ConnId, u32)>,
    /// the lobby's chat (a match takes it over and hands it back)
    pub(crate) chat: Chat,
    pub(crate) log: Vec<Message>,
    pub(crate) maps: Vec<MapInfo>,
    /// (host) the start key was pressed
    pub(crate) start_requested: bool,
    /// the match goes on
    running: bool,
    /// leave the online session (back to the menu)
    pub(crate) leave: bool,
    /// (host) when the match was loaded (the wait for the others)
    pub(crate) waiting_since: u32,
    pub(crate) clock: Clock,
    cursor: Tex,
    hooks: Hooks,
    frame_errors: u32,
    pub error: Option<String>,
    started: u32,
    said: bool,
    last_stats: u32,
    last_pings: u32,
    /// my choice of snowballers for `mapname` (None: the map's mix)
    pub(crate) loadout: Option<u16>,
    /// hosting: the router's port forwarding and the addresses to share
    pub(crate) hosting: Option<Hosting>,
    /// the lobby screen's buttons and such
    pub(crate) ui: crate::lobby::Ui,
    /// when the lobby opened (the autostart hook)
    opened: u32,
}

pub fn fonts() -> (Font, Font) {
    let f = gfx::load_font("data/TSCu_Comic.ttf", 20).expect("font");
    (f, f.with_size(16))
}

/// Play: a single player match, or an online session (from its lobby
/// until the player leaves it).
pub fn play(kind: GameType, mapname: &str) -> Result<(), String> {
    let mut g = Game::new(kind.clone(), mapname)?;
    match kind {
        GameType::Single => g.single(),
        _ => g.online(),
    }
    g.shutdown();
    match g.error.take() {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

impl Game {
    fn new(kind: GameType, mapname: &str) -> Result<Game, String> {
        let (mut net, mut hosting, mut me) = (None, None, HOST_ID);
        match &kind {
            GameType::Single => {}
            GameType::Server => {
                let s = net::Server::start(net::PORT)?;
                println!("Hosting a lobby on port {}", net::PORT);
                hosting = Some(Hosting::start(net::PORT, s.has_ipv6()));
                net = Some(Net::Server(s));
            }
            GameType::Client(host) => {
                let c = net::Client::connect(host, net::PORT, &settings::player_name())?;
                println!("Joined the lobby at {} as player {}", host, c.player_id);
                me = c.player_id;
                net = Some(Net::Client(c));
            }
        }
        let maps = if kind == GameType::Single { Vec::new() } else { crate::menu::list_maps() };
        // (a host whose map is gone: the first one)
        let mapname = if kind == GameType::Server && !maps.iter().any(|m| m.filename == mapname) {
            maps.first().map(|m| m.filename.clone()).unwrap_or_default()
        } else {
            mapname.to_string()
        };
        let mut g = Game {
            loadout: settings::loadout(&mapname),
            kind,
            mapname,
            world: None,
            session: None,
            phase: Phase::Lobby,
            net,
            me,
            members: BTreeMap::new(),
            pending: Vec::new(),
            chat: Chat::default(),
            log: Vec::new(),
            maps,
            start_requested: false,
            running: false,
            leave: false,
            waiting_since: 0,
            clock: Clock::new(),
            cursor: gfx::texture_sized("data/mouse_cursor.png", 64),
            hooks: Hooks::from_env(),
            frame_errors: 0,
            error: None,
            started: sdl::ticks(),
            said: false,
            last_stats: 0,
            last_pings: 0,
            hosting,
            ui: Default::default(),
            opened: sdl::ticks(),
        };
        if g.kind == GameType::Server {
            let color = free_color(g.members.values().map(|m| m.color).collect(), &mut crate::rng::Rng::from_time());
            let me = Member { id: HOST_ID, name: settings::player_name(), color, conn: None, state: MemberState::Lobby, ping: 0, loadout: g.loadout };
            g.members.insert(HOST_ID, me);
        }
        Ok(g)
    }

    pub(crate) fn is_server(&self) -> bool {
        !matches!(self.kind, GameType::Client(_))
    }

    fn role(&self) -> Role {
        match self.kind {
            GameType::Single => Role::Local,
            GameType::Server => Role::Server,
            GameType::Client(_) => Role::Client,
        }
    }

    /// A match is loaded (waiting to start, or running).
    pub(crate) fn in_match(&self) -> bool {
        self.phase != Phase::Lobby && self.world.is_some()
    }

    pub(crate) fn net_mut(&mut self) -> Option<&mut Net> {
        match self.world.as_mut().and_then(|w| w.net.as_mut()) {
            Some(n) => Some(n),
            None => self.net.as_mut(),
        }
    }

    pub(crate) fn server(&mut self) -> Option<&mut net::Server> {
        match self.net_mut() {
            Some(Net::Server(s)) => Some(s),
            _ => None,
        }
    }

    /// To everybody in the lobby (host) / to the host (player).
    pub(crate) fn broadcast(&mut self, m: Msg) {
        if let Some(n) = self.net_mut() {
            n.send(&m);
        }
    }

    fn send_to(&mut self, c: ConnId, m: Msg) {
        if let Some(s) = self.server() {
            s.send(&m, Some(&[c]), &[]);
        }
    }

    fn shutdown(&mut self) {
        let reason = if self.kind == GameType::Server { "The host closed the lobby" } else { "left the lobby" };
        if let Some(w) = self.world.as_mut() {
            w.shutdown_net(reason);
        }
        if let Some(mut n) = self.net.take() {
            n.shutdown(reason);
        }
        // close the port on the router again
        self.hosting.take();
    }

    fn loading_progress(&self, fraction: f32) {
        let _ = gfx::events();
        let (sw, sh) = gfx::screen_size();
        gfx::clear((0, 0, 0));
        backgrounds::draw("loading", 1.0);
        let (bw, bh) = ((sw as f32 * 0.4) as i32, (sh / 70).max(10));
        let (x, y) = ((sw - bw) / 2, (sh as f32 * 0.9) as i32);
        gfx::fill_screen_rect(Rect::new(x - 3, y - 3, bw + 6, bh + 6), (255, 255, 255, 255));
        gfx::fill_screen_rect(Rect::new(x, y, bw, bh), (40, 40, 60, 255));
        gfx::fill_screen_rect(Rect::new(x, y, (bw as f32 * fraction) as i32, bh), (220, 30, 30, 255));
        gfx::present();
    }

    /// Load a map for a match (the network moves into the world, and the
    /// lobby's chat with it).
    fn load_data(&mut self, mapname: &str) -> Result<(), String> {
        backgrounds::preload("loading");
        self.loading_progress(0.1);
        let (sw, sh) = gfx::screen_size();
        let view = View { x: 0.0, y: 0.0, w: sw, h: sh, zoom: settings::game_zoom(sh) };
        let (chat_font, stat_font) = fonts();
        let mut w = World::load(mapname, self.role(), None, view, chat_font, stat_font)?;
        w.net = self.net.take();
        w.messages = std::mem::take(&mut self.log);
        self.chat = Chat::default();
        self.loading_progress(0.7);
        let terrain = Terrain::new(&w);
        let minimap = Minimap::new(&w);
        self.loading_progress(1.0);
        let use_cursor = settings::get_option("cursor") == "1";
        sdl::show_cursor(!use_cursor);
        self.session = Some(Session {
            time: 45,
            last_time_tick: clock::now(),
            terrain,
            loading_alpha: 1.0,
            fps: 0.0,
            last_ai_tick: 0,
            last_alert_tick: clock::now(),
            cursor: self.cursor,
            use_cursor,
            minimap,
            game_menu: None,
            single: self.kind == GameType::Single,
            hosting_online: self.kind == GameType::Server,
            quit_requested: false,
            countdown_until: None,
            go_until: None,
        });
        self.mapname = mapname.to_string();
        self.world = Some(w);
        Ok(())
    }

    // -- single player ---------------------------------------------------------

    fn single(&mut self) {
        let map = self.mapname.clone();
        if let Err(e) = self.load_data(&map) {
            self.error = Some(format!("Could not load the map '{}': {}", map, e));
            return;
        }
        let w = self.world.as_mut().unwrap();
        let color = free_color(Vec::new(), &mut w.rng);
        let Some(me) = add_player(w, HOST_ID, &settings::player_name(), color) else {
            self.error = Some("The map has no igloo for you".into());
            return;
        };
        w.me = Some(me);
        let p = w.players.get_mut(&me).unwrap();
        p.loading = false;
        p.loadout = self.loadout;
        if self.hooks.autoplay {
            p.kind = PlayerKind::Ai;
        }
        self.phase = Phase::Playing;
        self.run();
    }

    // -- online ----------------------------------------------------------------

    fn online(&mut self) {
        crate::menu_music();
        while !self.leave {
            match self.phase {
                Phase::Lobby if self.start_requested => {
                    self.start_requested = false;
                    self.host_match();
                }
                Phase::Lobby => self.lobby_frame(),
                Phase::Waiting => self.waiting_frame(),
                Phase::Playing => {
                    self.run();
                    self.after_match();
                }
            }
        }
    }

    /// (host) Load the lobby's map and give everybody an igloo; the match
    /// starts once they have loaded it.
    fn host_match(&mut self) {
        let map = self.mapname.clone();
        if !self.maps.iter().any(|m| m.filename == map) {
            self.lobby_notice("Pick a map first");
            return;
        }
        println!("Loading a match on {}", map);
        self.broadcast(Msg::MatchLoad { mapname: map.clone() });
        let ids: Vec<Pid> = self.members.keys().copied().collect();
        for &id in &ids {
            let m = self.members.get_mut(&id).unwrap();
            m.state = if m.conn.is_some() { MemberState::Loading } else { MemberState::Playing };
            self.send_member(id);
        }
        if let Err(e) = self.load_data(&map) {
            self.lobby_notice(&format!("Could not load the map '{}': {}", map, e));
            self.back_to_lobby();
            return;
        }
        let w = self.world.as_mut().unwrap();
        // everybody in the lobby, the host first (igloos at random)
        for id in ids {
            let m = &self.members[&id];
            match add_player(w, id, &m.name, m.color) {
                Some(p) => {
                    let pl = w.players.get_mut(&p).unwrap();
                    pl.connection = m.conn;
                    pl.loading = m.conn.is_some();
                    pl.loadout = if m.conn.is_some() { m.loadout } else { self.loadout };
                    if id == HOST_ID {
                        w.me = Some(p);
                        if self.hooks.autoplay {
                            pl.kind = PlayerKind::Ai;
                        }
                    }
                }
                None => {
                    let name = m.name.clone();
                    w.notice(&format!("{} watches: every igloo of the map is taken", name));
                }
            }
        }
        self.waiting_since = sdl::ticks();
        self.phase = Phase::Waiting;
    }

    /// (host) Everybody has loaded (or the host doesn't wait any longer):
    /// the computer players join and the match starts.
    pub(crate) fn start_match(&mut self) {
        let w = self.world.as_mut().unwrap();
        apply_loadouts(w);
        add_map_players(w);
        crate::ai::send_levels(w);
        // (players still loading get the match as it stands when done)
        w.send(Msg::GameStart);
        println!("The match starts ({} players)", w.players.len());
        self.phase = Phase::Playing;
    }

    /// (player) Load the match the host started.
    fn client_load(&mut self, mapname: &str) {
        println!("Loading the match on {}", mapname);
        if let Err(e) = self.load_data(mapname) {
            self.lobby_notice(&format!("Could not load the map '{}': {} - you need the same maps as the host", mapname, e));
            self.broadcast(Msg::MatchLeave);
            self.world = None;
            self.session = None;
            return;
        }
        let me = self.me;
        self.world.as_mut().unwrap().send(Msg::ClientFinishedLoading { player_id: me });
        self.waiting_since = sdl::ticks();
        self.phase = Phase::Waiting;
    }

    /// The match is over (or left): the network and the chat go back to
    /// the lobby, the winner / loser screen shows, and the lobby opens.
    fn after_match(&mut self) {
        let quit = self.session.as_ref().is_some_and(|s| s.quit_requested);
        let ended = self.world.as_ref().is_some_and(|w| w.players.values().any(|p| p.victory == Some(true)));
        if let Some(w) = self.world.as_mut() {
            self.net = w.net.take();
            self.log = std::mem::take(&mut w.messages);
            w.chat = Chat::default();
        }
        if self.is_server() {
            if !self.leave {
                self.broadcast(Msg::MatchEnd);
            }
        } else if quit && !self.leave {
            self.broadcast(Msg::MatchLeave);
        }
        self.phase = Phase::Lobby;
        if !self.is_server() {
            if let Some(m) = self.members.get_mut(&self.me) {
                m.state = MemberState::Lobby;
            }
        }
        if ended && !quit && !self.leave {
            self.end_screen();
        }
        self.back_to_lobby();
    }

    /// Back in the lobby: no match, everybody in the lobby.
    pub(crate) fn back_to_lobby(&mut self) {
        if let Some(w) = self.world.as_mut() {
            if self.net.is_none() {
                self.net = w.net.take();
            }
            if self.log.is_empty() {
                self.log = std::mem::take(&mut w.messages);
            }
        }
        if self.world.is_some() {
            println!("Back in the lobby");
        }
        self.world = None;
        self.session = None;
        self.phase = Phase::Lobby;
        self.opened = sdl::ticks();
        clock::set_paused(false);
        sdl::show_cursor(true);
        if self.is_server() {
            let ids: Vec<Pid> = self.members.keys().copied().collect();
            for id in ids {
                self.members.get_mut(&id).unwrap().state = MemberState::Lobby;
                self.send_member(id);
            }
        }
        if !self.leave {
            crate::menu_music();
        }
    }

    // -- the match ---------------------------------------------------------------

    fn run(&mut self) {
        {
            let w = self.world.as_mut().unwrap();
            let mut names = Vec::new();
            match w.config.get("map", "music").map(|m| m.trim()) {
                // the map's own music: out of the map into a temporary file
                Some(crate::editmap::MAP_MUSIC_REF) => {
                    if let Some(p) = unpack_map_music(&w.map_name) {
                        names.push(p);
                    }
                }
                Some(m) if !m.is_empty() => names.push(m.to_string()),
                _ => {}
            }
            names.push("snowballz2.ogg".into());
            names.push("main_menu.ogg".into());
            audio::play(&names, -1);
            let now = clock::now();
            let s = self.session.as_mut().unwrap();
            s.time = 45;
            s.last_time_tick = now;
            s.last_alert_tick = now;
        }
        self.started = sdl::ticks();
        self.running = true;
        if self.kind == GameType::Single {
            let w = self.world.as_mut().unwrap();
            apply_loadouts(w);
            add_map_players(w);
        }
        {
            let w = self.world.as_mut().unwrap();
            w.started = true;
            w.started_at = clock::now();
            if w.me.is_none() {
                w.spectating = true;
            }
        }
        look_at_starting_igloo(self.world.as_mut().unwrap());
        test_look(self.world.as_mut().unwrap());
        // 3, 2, 1, go! (game time stands still meanwhile: the view can
        // move and orders can be given, nobody moves yet)
        if std::env::var("SNOWBALLZ_NO_COUNTDOWN").is_err() {
            let s = self.session.as_mut().unwrap();
            s.countdown_until = Some(sdl::ticks().wrapping_add(COUNTDOWN_MS));
            clock::set_paused(true);
        }
        if let Some(a) = self.hosting.as_ref().and_then(|h| h.best_address()) {
            // a reminder of the address, for friends who are late
            self.world.as_mut().unwrap().notice_copy(&format!("Friends can still join during the match: {}", a), &a);
        }
        while self.running && !self.leave && self.phase == Phase::Playing {
            let fps_cap = settings::fps_cap();
            if self.is_server() {
                self.guarded(|g| g.ai_loop());
            }
            if self.kind != GameType::Single {
                self.guarded(|g| g.handle_network());
            }
            if self.world.is_none() {
                break;
            }
            self.frame(fps_cap);
            // the match is over when somebody has won; a defeated player
            // keeps watching (and the host keeps the match going)
            let w = self.world.as_mut().unwrap();
            if w.players.values().any(|p| p.victory == Some(true)) {
                self.running = false;
            } else if let Some(me) = w.me {
                if w.players.get(&me).and_then(|p| p.victory) == Some(false) && !w.spectating {
                    w.spectating = true;
                    for &u in &w.selected {
                        w.units[u].selected = false;
                    }
                    w.selected.clear();
                    w.notice("You were defeated. You can keep watching the match; press Esc for the menu.");
                }
            }
        }
        clock::set_paused(false);
        audio::fade_out(1000);
        if self.kind == GameType::Single {
            let quit = self.session.as_ref().map(|s| s.quit_requested).unwrap_or(false);
            if !quit {
                self.end_screen();
            }
        }
    }

    /// Run a step; a panic in it is logged and the game carries on (only a
    /// step that keeps failing ends the game).
    pub(crate) fn guarded(&mut self, f: impl FnOnce(&mut Game)) {
        crashlog::set_guarded(true);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self)));
        crashlog::set_guarded(false);
        match r {
            Ok(()) => self.frame_errors = 0,
            Err(e) => {
                self.frame_errors += 1;
                if crashlog::guarded_errors() <= 5 {
                    if let Some(w) = self.world.as_mut() {
                        w.notice("An error happened (see the crash log)");
                    }
                }
                if self.frame_errors > 30 {
                    std::panic::resume_unwind(e);
                }
            }
        }
    }

    fn frame(&mut self, fps_cap: u32) {
        // the start countdown
        if let Some(s) = self.session.as_mut() {
            if let Some(t) = s.countdown_until {
                let now = sdl::ticks();
                if (now.wrapping_sub(t) as i32) >= 0 {
                    s.countdown_until = None;
                    s.go_until = Some(now.wrapping_add(GO_MS));
                    if s.game_menu.is_none() || !s.single {
                        clock::set_paused(false);
                    }
                } else if !clock::is_paused() {
                    // (the Escape menu was closed meanwhile)
                    clock::set_paused(true);
                }
            }
        }
        let mut dt = self.clock.tick(fps_cap).min(144);
        // a paused single player game stands still
        if clock::is_paused() {
            dt = 0;
        }
        let fps = self.clock.fps();
        self.hooks_tick();
        self.guarded(|g| {
            let w = g.world.as_mut().unwrap();
            let s = g.session.as_mut().unwrap();
            s.fps = fps;
            if !ctrl::handle_events(w, s, dt) {
                g.running = false;
            } else {
                display::draw(s, w, dt);
            }
        });
    }

    fn hooks_tick(&mut self) {
        let elapsed = sdl::ticks().wrapping_sub(self.started);
        if let Some(text) = self.hooks.say.clone() {
            if !self.said && elapsed > 1500 {
                if let Some(w) = self.world.as_mut() {
                    if let Some(me) = w.me {
                        self.said = true;
                        w.player_send_msg(me, &text);
                    }
                }
            }
        }
        if let Some(i) = self.hooks.shots.iter().position(|(t, _)| elapsed >= *t) {
            let (_, path) = self.hooks.shots.remove(i);
            // draw the frame again and save it before it is shown
            if let (Some(w), Some(s)) = (self.world.as_mut(), self.session.as_mut()) {
                s.loading_alpha = 0.0;
                test_look(w);
                crate::gfx::set_present_hook(Some(path));
                display::draw(s, w, 0);
            }
        }
        if let Some(every) = self.hooks.stats {
            if elapsed.wrapping_sub(self.last_stats) >= every {
                self.last_stats = elapsed;
                if let Some(w) = self.world.as_ref() {
                    println!("STATS t={} {}", elapsed, stats_line(w));
                }
            }
        }
        if elapsed > 4000 && std::env::var("SNOWBALLZ_WALL_TEST").is_ok() && !self.hooks.wall_test_done {
            // test hook: (hosting) ice for me, finished walls around
            // the other igloos, and my snowballers sent at the nearest one;
            // (a player) my workers sent to build a wall by my igloo
            self.hooks.wall_test_done = true;
            let server = self.is_server();
            if let Some(w) = self.world.as_mut() {
                if server {
                    crate::wall::test_setup(w);
                } else {
                    crate::wall::test_request(w);
                }
            }
        }
        if std::env::var("SNOWBALLZ_SNOW_TEST").is_ok() && self.is_server() {
            // test hook: my workers sent to the snow mounds; their snow,
            // then a wall planned with it
            if let Some(w) = self.world.as_mut() {
                unit::snow_test(w, elapsed);
            }
        }
        if std::env::var("SNOWBALLZ_ICE_TEST").is_ok() && self.is_server() {
            // test hook: my workers sent to the ice blocks or mounds
            if let Some(w) = self.world.as_mut() {
                unit::ice_test(w, elapsed);
            }
        }
        if std::env::var("SNOWBALLZ_PATH_TEST").is_ok() && self.is_server() {
            // test hook: a wall (a cup, open the far side) between my
            // penguins and a spot they are sent to; how many get there
            if let Some(w) = self.world.as_mut() {
                crate::path::test_hook(w, elapsed);
            }
        }
        if std::env::var("SNOWBALLZ_SEND_TEST").is_ok() && self.is_server() {
            // test hook: one snowballer and one worker each sent alone to a
            // spot 6 tiles below my igloo; then, every second, how far from
            // it they are and whether they moved
            use std::sync::atomic::{AtomicU32, Ordering};
            static SENT: AtomicU32 = AtomicU32::new(0);
            static LAST: std::sync::Mutex<Vec<(usize, (i32, i32))>> = std::sync::Mutex::new(Vec::new());
            if let Some(w) = self.world.as_mut() {
                let me = w.me;
                let Some(b) = (0..w.buildings.len()).find(|&b| w.buildings[b].player == me && me.is_some()) else { return };
                let spot = (w.buildings[b].x + 1, w.buildings[b].y + 8);
                let out = |w: &World, k: UnitKind| (0..w.units.len()).find(|&u| w.igloo_player(u) == me && w.units[u].kind == k && w.units[u].state != State::InBuilding);
                let mut last = LAST.lock().unwrap();
                if elapsed > 4000 && SENT.load(Ordering::Relaxed) == 0 {
                    SENT.store(1, Ordering::Relaxed);
                    for k in [UnitKind::Snowballer, UnitKind::Worker] {
                        if let Some(u) = out(w, k) {
                            let target = (spot.0 + if k == UnitKind::Worker { 3 } else { 0 }, spot.1);
                            unit::set_job(w, u, target, false, 1);
                            last.push((u, target));
                        }
                    }
                    ctrl::look_at(w, (spot.0 * 32) as f64, (spot.1 * 32) as f64);
                } else if elapsed % 1000 < 20 && !last.is_empty() {
                    let line: Vec<String> = last.iter().map(|&(u, t)| format!("{:?} {} tiles away", w.units[u].kind, (w.units[u].x - t.0).abs().max((w.units[u].y - t.1).abs()))).collect();
                    println!("SENDTEST t={} {}", elapsed, line.join(", "));
                }
            }
        }
        if std::env::var("SNOWBALLZ_STOP_TEST").is_ok() && self.is_server() {
            // test hook: my penguins out on the snow stopped (O); a wall
            // planned right through one of them; then, every second, how
            // far the wall got and how many stopped penguins moved
            use std::sync::atomic::{AtomicU32, Ordering};
            static STEP: AtomicU32 = AtomicU32::new(0);
            static LINE: AtomicU32 = AtomicU32::new(0);
            if let Some(w) = self.world.as_mut() {
                let out: Vec<usize> = (0..w.units.len()).filter(|&u| w.igloo_player(u) == w.me && !matches!(w.units[u].state, State::InBuilding | State::Entering)).collect();
                let step = STEP.load(Ordering::Relaxed);
                if elapsed > 5000 && step == 0 {
                    STEP.store(1, Ordering::Relaxed);
                    for &u in &out {
                        w.units[u].selected = true;
                        w.selected.insert(u);
                    }
                    if std::env::var("SNOWBALLZ_STOP_TEST").is_ok_and(|v| v == "idle") {
                        // (no orders at all: to compare with)
                        for &u in &out {
                            w.units[u].selected = false;
                        }
                    } else {
                        ctrl::disban_units(w);
                    }
                    w.selected.clear();
                    // a line through the first snowballer stopped, across
                    let Some(&v) = out.iter().find(|&&u| w.units[u].kind == UnitKind::Snowballer) else { return };
                    let (x, y) = (w.units[v].x, w.units[v].y);
                    let workers: Vec<usize> = out.iter().copied().filter(|&u| w.units[u].kind == UnitKind::Worker).collect();
                    let no_wall = std::env::var("SNOWBALLZ_STOP_TEST").is_ok_and(|v| v == "nowall" || v == "idle");
                    // (the wall's snow)
                    if let Some(b) = (0..w.buildings.len()).find(|&b| w.buildings[b].player == w.me && w.me.is_some()) {
                        w.add_storage(b, ResKind::Snow, 7 * crate::wall::SNOW_PER_TILE);
                    }
                    let n = if no_wall { 0 } else { crate::wall::plan(w, w.me, (x - 3, y), (x + 3, y), (0, 1), &workers) };
                    LINE.store(((x as u32) << 16) | y as u32, Ordering::Relaxed);
                    ctrl::look_at(w, (x * 32) as f64, (y * 32) as f64);
                    println!("STOPTEST stopped {}, wall of {} through unit {} at {:?} ({} workers)", out.len(), n, v, (x, y), workers.len());
                }
                if step == 1 && elapsed % 1000 < 20 {
                    let l = LINE.load(Ordering::Relaxed);
                    let (lx, ly) = ((l >> 16) as i32, (l & 0xffff) as i32);
                    let built = w.walls.iter().filter(|s| s.built() && s.y == ly && (s.x - lx).abs() <= 3).count();
                    let on = (0..w.units.len()).filter(|&u| w.units[u].y == ly && (w.units[u].x - lx).abs() <= 3 && w.units[u].state != State::InBuilding).count();
                    let walking = out.iter().filter(|&&u| w.units[u].moving && w.units[u].kind == UnitKind::Snowballer).count();
                    let working: Vec<usize> = (0..w.units.len()).filter(|&u| w.units[u].state == State::Gathering && w.units[u].build_wall.is_some()).collect();
                    let front = working.iter().filter(|&&u| w.units[u].build_wall.is_some_and(|i| w.walls[i].in_front((w.units[u].x, w.units[u].y)))).count();
                    // (steps the stopped snowballers took since the last line)
                    static LAST: std::sync::Mutex<Vec<(usize, (i32, i32))>> = std::sync::Mutex::new(Vec::new());
                    let sb: Vec<(usize, (i32, i32))> = out.iter().filter(|&&u| w.units[u].kind == UnitKind::Snowballer).map(|&u| (u, (w.units[u].x, w.units[u].y))).collect();
                    let mut last = LAST.lock().unwrap();
                    let steps = sb.iter().filter(|(u, p)| last.iter().any(|(v, q)| v == u && q != p)).count();
                    if std::env::var("SNOWBALLZ_STOP_TEST").is_ok_and(|v| v == "2") {
                        for (u, p) in sb.iter().filter(|(u, p)| last.iter().any(|(v, q)| v == u && q != p)) {
                            let un = &w.units[*u];
                            println!("STOPTEST   moved {} {:?} warmth {} target {:?} sr {} hunt {:?} gtb {:?} snowballs {}", u, un.state, un.warmth, un.target_pos.map(|t| (t.0 - p.0, t.1 - p.1)), un.stray_range, un.hunt, un.go_to_building(), un.snowballs);
                        }
                    }
                    *last = sb.clone();
                    println!("STOPTEST t={} wall built {}/7, penguins on the line {}, walking {}, building from behind {} / in front {}, snowballers moved {} of {}", elapsed, built, on, walking, working.len() - front, front, steps, sb.len());
                }
            }
        }
        if std::env::var("SNOWBALLZ_RING_TEST").is_ok() && self.is_server() {
            // test hook: a ring of two layers round my igloo; do the
            // builders wall themselves in?
            if let Some(w) = self.world.as_mut() {
                crate::wall::test_rings(w, elapsed);
            }
        }
        if std::env::var("SNOWBALLZ_TOWER_TEST").is_ok() && self.is_server() {
            // test hook: a tower built, manned and (maybe) taken
            if let Some(w) = self.world.as_mut() {
                crate::tower::test(w, elapsed);
            }
        }
        if std::env::var("SNOWBALLZ_AI_RICH").is_ok() && self.is_server() && !self.hooks.rich_done {
            // test hook: plenty of everything in every igloo
            self.hooks.rich_done = true;
            if let Some(w) = self.world.as_mut() {
                for b in 0..w.buildings.len() {
                    if w.buildings[b].player.is_some() {
                        w.add_storage(b, ResKind::Fish, 100);
                        w.add_storage(b, ResKind::Snow, 100);
                        w.add_storage(b, ResKind::Ice, 60);
                    }
                }
            }
        }
        if std::env::var("SNOWBALLZ_RAID_TEST").is_ok() && self.is_server() {
            // test hook: an enemy tower by my igloo (my computer player
            // should take it)
            if let Some(w) = self.world.as_mut() {
                crate::ai::raid_test(w, elapsed);
            }
        }
        if std::env::var("SNOWBALLZ_HALL_TEST").is_ok() {
            // test hook: a school and a training camp put up by my igloo
            // (and, =online, by every player's; their games use them)
            let server = self.is_server();
            if let Some(w) = self.world.as_mut() {
                if server {
                    crate::hall::test(w, elapsed);
                } else {
                    crate::hall::client_test(w, elapsed);
                }
            }
        }
        if std::env::var("SNOWBALLZ_HUNT_TEST").is_ok() && self.is_server() {
            // test hook: my snowballers sent after the nearest enemy penguin
            if let Some(w) = self.world.as_mut() {
                crate::unit::hunt_test(w, elapsed);
            }
        }
        if self.hooks.give_power.is_some() && elapsed > 2000 && self.is_server() {
            // test hook: power-ups for my snowballers
            let kind = self.hooks.give_power.take().unwrap();
            if let Some(w) = self.world.as_mut() {
                let me = w.me;
                crate::plugins::test_give(w, &kind, me);
            }
        }
        if let Some(t) = self.hooks.chill_after {
            // test hook: chill every penguin of mine (half frozen, half cold)
            if elapsed > t && self.is_server() {
                self.hooks.chill_after = None;
                if let Some(w) = self.world.as_mut() {
                    let mine: Vec<usize> = (0..w.units.len())
                        .filter(|&u| w.igloo_player(u) == w.me && !matches!(w.units[u].state, State::InBuilding | State::Entering))
                        .collect();
                    for (i, u) in mine.into_iter().enumerate() {
                        // (SNOWBALLZ_CHILL_TO=n: everybody to n instead)
                        let to = std::env::var("SNOWBALLZ_CHILL_TO").ok().and_then(|v| v.parse().ok());
                        w.set_warmth(u, to.unwrap_or(if i % 2 == 0 { 0 } else { 3 }));
                    }
                }
            }
        }
        if let Some(t) = self.hooks.lose_after {
            if elapsed > t && self.is_server() {
                self.hooks.lose_after = None;
                if let Some(w) = self.world.as_mut() {
                    let ai = w.players.values().filter(|p| p.kind == PlayerKind::Ai).map(|p| p.id).min();
                    let mine: Vec<usize> = (0..w.regions.len()).filter(|&r| w.regions[r].player.is_some() && w.regions[r].player == w.me).collect();
                    for r in mine {
                        w.set_region_player(r, ai);
                    }
                }
            }
        }
        if let Some(t) = self.hooks.end_after {
            if elapsed > t && self.is_server() && self.kind != GameType::Single {
                println!("END MATCH (test hook)");
                self.running = false;
                if let Some(s) = self.session.as_mut() {
                    s.quit_requested = true;
                }
            }
        }
        if let Some(q) = self.hooks.quit_after {
            if elapsed > q {
                if let Some(w) = self.world.as_ref() {
                    println!("SUMMARY {}", stats_line(w));
                }
                self.shutdown();
                crate::quit(0);
            }
        }
    }

    /// (test hook) The host starts the match by itself (each time the
    /// lobby opens).
    pub(crate) fn autostart_due(&mut self) -> bool {
        self.hooks.autostart.is_some_and(|t| sdl::ticks().wrapping_sub(self.opened) > t)
    }

    fn ai_loop(&mut self) {
        let w = self.world.as_mut().unwrap();
        let s = self.session.as_mut().unwrap();
        let now = clock::now();
        crate::plugins::tick(w);
        crate::igloo::tick(w);
        crate::unit::regen_tick(w);
        crate::alliance::tick(w);
        crate::wall::tick(w);
        crate::tower::tick(w);
        crate::hall::tick(w);
        crate::school::tick(w);
        // (each computer player thinks at its level's pace: see ai::run)
        if now > s.last_ai_tick.wrapping_add(250) {
            s.last_ai_tick = now;
            let ids: Vec<Pid> = w.players.values().filter(|p| p.kind == PlayerKind::Ai).map(|p| p.id).collect();
            for p in ids {
                if w.is_alive(p) {
                    ai::run(w, p);
                }
            }
        }
        // alert tiles fade
        if now > s.last_alert_tick.wrapping_add(3000) {
            s.last_alert_tick = now;
            for p in w.players.values_mut() {
                for e in p.alert_tiles.iter_mut() {
                    if e.1 != 0 {
                        e.1 -= 1;
                    }
                }
                p.alert_tiles.retain(|e| e.1 != 0);
            }
        }
    }

    fn end_screen(&mut self) {
        if self.hooks.skip_end {
            if let Some(w) = self.world.as_ref() {
                println!("SUMMARY {}", stats_line(w));
            }
            return;
        }
        let Some(w) = self.world.as_ref() else { return };
        let won = w.me.and_then(|p| w.players.get(&p)).and_then(|p| p.victory).unwrap_or(false);
        let name = if won { "winner" } else { "loser" };
        sdl::show_cursor(true);
        let _ = gfx::events();
        let mut alpha = 0.0f32;
        let shown = sdl::ticks();
        // (screenshot hook: SNOWBALLZ_END_SHOT=path)
        let mut shot = std::env::var("SNOWBALLZ_END_SHOT").ok();
        let online = self.kind != GameType::Single;
        loop {
            self.clock.tick(35);
            // (the lobby keeps going meanwhile: players join, the next
            // match may start)
            if online {
                self.guarded(|g| g.handle_network());
                if self.phase != Phase::Lobby || self.leave || self.world.is_none() {
                    return;
                }
            }
            // (a moment before a key or click counts, so the last order of
            // the match doesn't skip the screen)
            let ready = sdl::ticks().wrapping_sub(shown) > 1200;
            let mut done = false;
            for e in gfx::events() {
                match e.kind() {
                    sdl::QUIT => crate::quit(0),
                    sdl::KEYUP | sdl::MOUSEBUTTONUP if ready => done = true,
                    _ => {}
                }
            }
            if done {
                break;
            }
            alpha = (alpha + 0.05).min(1.0);
            gfx::clear((0, 0, 0));
            backgrounds::draw(name, alpha);
            let w = self.world.as_ref().unwrap();
            crate::stats::draw_screen(w, won, ((alpha - 0.3) / 0.7).max(0.0));
            if online && ready {
                let (font, _) = fonts();
                let t = "Click or press a key to go back to the lobby";
                let (sw, sh) = gfx::screen_size();
                let tw = crate::glass::text_w(font, t);
                let (x, top) = ((sw as f64 - tw) / 2.0, sh as f64 - 64.0);
                crate::glass::panel(x - 16.0, top - 8.0, tw + 32.0, 40.0);
                crate::glass::text(font, x, top, t, crate::glass::TEXT);
            }
            if ready && alpha >= 1.0 {
                if let Some(p) = shot.take() {
                    crate::gfx::set_present_hook(Some(p));
                    gfx::present();
                    crate::quit(0);
                }
            }
            gfx::present();
        }
    }

    // -- network -------------------------------------------------------------------

    /// New connections, messages and disconnections since the last frame
    /// (in the lobby and in a match).
    pub(crate) fn handle_network(&mut self) {
        let now = sdl::ticks();
        let (new_conns, events) = match self.net_mut() {
            Some(Net::Server(s)) => (s.accept(), s.poll()),
            Some(n) => (Vec::new(), n.poll()),
            None => return,
        };
        for c in new_conns {
            self.pending.push((c, now));
        }
        // (newcomers that never say hello are dropped)
        let late: Vec<ConnId> = self.pending.iter().filter(|p| now.wrapping_sub(p.1) > HELLO_MS).map(|p| p.0).collect();
        for c in late {
            self.pending.retain(|p| p.0 != c);
            if let Some(s) = self.server() {
                if let Some(conn) = s.get(c) {
                    conn.close_now();
                }
                s.drop_connection(c);
            }
        }
        for e in events {
            match e {
                NetEvent::Disconnected(c, reason) => self.disconnected(c, &reason),
                NetEvent::Msg(m, c) => {
                    if self.is_server() {
                        self.host_message(m, c);
                    } else {
                        self.player_message(m);
                    }
                }
            }
            if self.leave {
                return;
            }
        }
        if self.is_server() && now.wrapping_sub(self.last_pings) > 2000 {
            self.last_pings = now;
            self.refresh_pings();
        }
    }

    /// (host) Everybody's ping, to everybody (when it changed much).
    fn refresh_pings(&mut self) {
        let mut changed = Vec::new();
        let conns: Vec<(Pid, ConnId)> = self.members.values().filter_map(|m| m.conn.map(|c| (m.id, c))).collect();
        for (id, c) in conns {
            let Some(p) = self.server().and_then(|s| s.get(c)).and_then(|conn| conn.ping()) else { continue };
            let m = self.members.get_mut(&id).unwrap();
            let p = p.min(9999) as u16;
            if (p as i32 - m.ping as i32).abs() >= 5 {
                m.ping = p;
                changed.push(id);
            }
        }
        for id in changed {
            self.send_member(id);
        }
    }

    /// (host) Tell everybody how a lobby member is.
    pub(crate) fn send_member(&mut self, id: Pid) {
        if let Some(m) = self.members.get(&id) {
            let msg = Msg::LobbyPlayer { player_id: id, name: m.name.clone(), color: m.color, state: m.state as u8, ping: m.ping };
            self.broadcast(msg);
        }
    }

    /// A line in the chat (the match's, in a match).
    pub(crate) fn lobby_notice(&mut self, text: &str) {
        let now = clock::now();
        let log = match self.world.as_mut().filter(|_| self.phase != Phase::Lobby) {
            Some(w) => &mut w.messages,
            None => &mut self.log,
        };
        chat::push(log, Message::notice(now, text));
    }

    fn disconnected(&mut self, c: ConnId, reason: &str) {
        if !self.is_server() {
            if !self.leave {
                println!("Lost the connection to the host: {}", reason);
                self.error = Some(format!("Lost the connection to the host: {}", reason));
                self.leave = true;
                self.running = false;
            }
            return;
        }
        self.pending.retain(|p| p.0 != c);
        if let Some(s) = self.server() {
            s.drop_connection(c);
        }
        let Some(id) = self.members.values().find(|m| m.conn == Some(c)).map(|m| m.id) else { return };
        let m = self.members.remove(&id).unwrap();
        println!("{} left ({})", m.name, reason);
        self.broadcast(Msg::LobbyLeft { player_id: id });
        if self.in_match() {
            self.ai_takes_over(c, "left the game");
        } else {
            self.lobby_notice(&format!("{} left", m.name));
        }
    }

    /// (host) The player on `c` is gone from the match: the AI plays on.
    fn ai_takes_over(&mut self, c: ConnId, why: &str) {
        let Some(w) = self.world.as_mut() else { return };
        let ids: Vec<Pid> = w.players.values().filter(|p| p.connection == Some(c)).map(|p| p.id).collect();
        for id in ids {
            let p = w.players.get_mut(&id).unwrap();
            p.connection = None;
            p.loading = false;
            if p.kind == PlayerKind::Human {
                p.kind = PlayerKind::Ai;
                let name = p.name.clone();
                w.notice(&format!("{} {} - the computer plays on for them", name, why));
                ai::setup(w, id);
            }
        }
    }

    /// (host) A message from the connection `c`.
    fn host_message(&mut self, m: Msg, c: ConnId) {
        if let Msg::Hello { protocol, version, name } = m {
            if self.pending.iter().any(|p| p.0 == c) {
                self.pending.retain(|p| p.0 != c);
                self.welcome(c, protocol, &version, &name);
            }
            return;
        }
        // (nothing counts before the hello)
        let Some(id) = self.members.values().find(|mb| mb.conn == Some(c)).map(|mb| mb.id) else { return };
        match m {
            Msg::Bye { reason } => self.disconnected(c, &reason),
            Msg::Loadout { snowballers, .. } => {
                self.members.get_mut(&id).unwrap().loadout = Some(snowballers);
                if let Some(w) = self.world.as_mut().filter(|w| !w.started) {
                    if let Some(p) = w.players.get_mut(&id) {
                        p.loadout = Some(snowballers);
                    }
                }
            }
            Msg::ChatMessage { msg, to_id, .. } => {
                let to = (to_id != 0xffff).then_some(to_id);
                self.relay_chat(&msg, id, to, Some(c));
            }
            Msg::MatchJoin => {
                if self.in_match() && self.members[&id].state == MemberState::Lobby {
                    let map = self.mapname.clone();
                    self.send_to(c, Msg::MatchLoad { mapname: map });
                    self.members.get_mut(&id).unwrap().state = MemberState::Loading;
                    self.send_member(id);
                }
            }
            Msg::MatchLeave => {
                if self.in_match() {
                    self.ai_takes_over(c, "left the match");
                }
                self.members.get_mut(&id).unwrap().state = MemberState::Lobby;
                self.send_member(id);
            }
            Msg::ClientFinishedLoading { .. } => {
                if self.in_match() && self.members[&id].state != MemberState::Lobby {
                    self.enter_match(c, id);
                }
            }
            m => {
                if self.in_match() && self.members[&id].state == MemberState::Playing {
                    server_message(self.world.as_mut().unwrap(), m, c);
                }
            }
        }
    }

    /// (host) Somebody says hello: let them in (or say why not).
    fn welcome(&mut self, c: ConnId, protocol: u16, version: &str, name: &str) {
        let refuse = |g: &mut Game, reason: String| {
            println!("Refused a player: {}", reason);
            if let Some(s) = g.server() {
                if let Some(conn) = s.get(c) {
                    conn.close_with(&Msg::Refused { reason });
                }
            }
        };
        if protocol != net::PROTOCOL {
            let r = format!("you have Snowballz {} and the host has {}: both need the same version", version, crashlog::version());
            refuse(self, r);
            return;
        }
        if self.members.len() >= MAX_MEMBERS {
            refuse(self, format!("the lobby is full ({} players)", MAX_MEMBERS));
            return;
        }
        // a name nobody has
        let base: String = name.trim().chars().filter(|c| !c.is_control()).take(24).collect();
        let base = if base.is_empty() { "Snowballer".to_string() } else { base };
        let mut name = base.clone();
        let mut k = 1;
        while self.members.values().any(|m| m.name.eq_ignore_ascii_case(&name)) {
            k += 1;
            name = format!("{}{}", base, k);
        }
        // their old id when they come back to a match they left (they get
        // their igloo back), else a new one
        let back = self.world.as_ref().filter(|_| self.in_match()).and_then(|w| {
            w.players.values().find(|p| p.name == name && p.kind == PlayerKind::Ai && p.id < FIRST_AI_ID && !self.members.contains_key(&p.id)).map(|p| (p.id, p.color))
        });
        let (id, color) = match back {
            Some(b) => b,
            None => {
                let id = (2..FIRST_AI_ID).find(|i| !self.members.contains_key(i) && !self.world.as_ref().is_some_and(|w| w.players.contains_key(i))).unwrap_or(FIRST_AI_ID - 1);
                let taken: Vec<[u8; 3]> = self.members.values().map(|m| m.color).collect();
                (id, free_color(taken, &mut crate::rng::Rng::from_time()))
            }
        };
        if let Some(s) = self.server() {
            s.join(c);
        }
        self.send_to(c, Msg::Welcome { player_id: id });
        self.members.insert(id, Member { id, name: name.clone(), color, conn: Some(c), state: MemberState::Lobby, ping: 0, loadout: None });
        // what the lobby looks like
        let roster: Vec<Msg> = self.members.values().map(|m| Msg::LobbyPlayer { player_id: m.id, name: m.name.clone(), color: m.color, state: m.state as u8, ping: m.ping }).collect();
        for r in roster {
            self.send_to(c, r);
        }
        let map = self.mapname.clone();
        self.send_to(c, Msg::LobbyMap { mapname: map.clone() });
        self.send_member(id);
        println!("{} joined the lobby", name);
        self.lobby_notice(&format!("{} joined", name));
        // a match runs: straight in
        if self.in_match() {
            self.send_to(c, Msg::MatchLoad { mapname: map });
            self.members.get_mut(&id).unwrap().state = MemberState::Loading;
            self.send_member(id);
        }
    }

    /// (host) A player has loaded the match: their igloo (or back their
    /// old one), and the match as it stands.
    fn enter_match(&mut self, c: ConnId, id: Pid) {
        let (name, color) = (self.members[&id].name.clone(), self.members[&id].color);
        let w = self.world.as_mut().unwrap();
        let player = match w.players.get_mut(&id) {
            Some(p) => {
                p.kind = PlayerKind::Human;
                p.connection = Some(c);
                p.loading = false;
                Some(id)
            }
            None => add_player(w, id, &name, color).inspect(|&p| {
                let pl = w.players.get_mut(&p).unwrap();
                pl.connection = Some(c);
                pl.loading = false;
            }),
        };
        if player.is_none() {
            w.notice(&format!("{} watches: every igloo is taken", name));
        } else if w.started {
            w.notice(&format!("{} joined the match", name));
        }
        send_match_state(w, c, player);
        w.send(Msg::ClientFinishedLoading { player_id: id });
        self.members.get_mut(&id).unwrap().state = MemberState::Playing;
        self.send_member(id);
    }

    /// Show a chat line here and pass it on (host).
    pub(crate) fn relay_chat(&mut self, msg: &str, from: Pid, to: Option<Pid>, except: Option<ConnId>) {
        if to.is_some_and(|t| !self.members.contains_key(&t) && !self.world.as_ref().is_some_and(|w| w.players.contains_key(&t))) {
            return;
        }
        self.show_chat(msg, from, to);
        let m = Msg::ChatMessage { msg: msg.to_string(), from_id: from, to_id: to.unwrap_or(0xffff) };
        match to {
            Some(t) => {
                if let Some(c) = self.members.get(&t).and_then(|m| m.conn) {
                    self.send_to(c, m);
                }
            }
            None => {
                let ex: Vec<ConnId> = except.into_iter().collect();
                if let Some(s) = self.server() {
                    s.send(&m, None, &ex);
                }
            }
        }
    }

    /// Show a chat line here (in the match's chat when the sender plays).
    pub(crate) fn show_chat(&mut self, msg: &str, from: Pid, to: Option<Pid>) {
        use crate::chat::Kind;
        let in_match = self.in_match();
        if let Some(w) = self.world.as_mut().filter(|_| in_match) {
            if w.players.contains_key(&from) {
                w.display_chat(msg, from, to);
                return;
            }
        }
        let Some(sender) = self.members.get(&from) else { return };
        let (name, color) = (sender.name.clone(), sender.glcolor());
        let me = self.me;
        let now = clock::now();
        let line = match to {
            None => Message::chat(now, Kind::Say, &name, msg, color),
            Some(t) if t == me => {
                self.chat.last_received_from = name.clone();
                Message::chat(now, Kind::WhisperFrom, &name, msg, color)
            }
            Some(t) if from == me => {
                let Some(tm) = self.members.get(&t) else { return };
                Message::chat(now, Kind::WhisperTo, &tm.name.clone(), msg, tm.glcolor())
            }
            Some(_) => return,
        };
        let log = match self.world.as_mut().filter(|_| in_match) {
            Some(w) => &mut w.messages,
            None => &mut self.log,
        };
        chat::push(log, line);
    }

    /// I typed a line in the lobby: "text" or ">name text".
    pub(crate) fn lobby_say(&mut self, line: &str) {
        let (to, text) = match line.strip_prefix('>') {
            Some(rest) => {
                let mut it = rest.splitn(2, ' ');
                let name = it.next().unwrap_or("");
                let Some(t) = self.members.values().find(|m| m.name.eq_ignore_ascii_case(name)).map(|m| m.id) else {
                    self.lobby_notice(&format!("Nobody called '{}' is here", name));
                    return;
                };
                (Some(t), it.next().unwrap_or("").trim().to_string())
            }
            None => (None, line.to_string()),
        };
        if text.is_empty() {
            return;
        }
        let me = self.me;
        if self.is_server() {
            self.relay_chat(&text, me, to, None);
        } else {
            self.show_chat(&text, me, to);
            self.broadcast(Msg::ChatMessage { msg: text, from_id: me, to_id: to.unwrap_or(0xffff) });
        }
    }

    /// (player) A message from the host.
    fn player_message(&mut self, m: Msg) {
        match m {
            Msg::Bye { reason } => {
                self.error = Some(reason);
                self.leave = true;
                self.running = false;
            }
            Msg::LobbyPlayer { player_id, name, color, state, ping } => {
                let state = MemberState::from_u8(state);
                let new = !self.members.contains_key(&player_id);
                let e = self.members.entry(player_id).or_insert(Member { id: player_id, name: name.clone(), color, conn: None, state, ping, loadout: None });
                e.name = name.clone();
                e.color = color;
                e.state = state;
                e.ping = ping;
                // (not for those already here when I came in)
                if new && player_id != self.me && sdl::ticks().wrapping_sub(self.opened) > 2000 {
                    self.lobby_notice(&format!("{} joined", name));
                }
            }
            Msg::LobbyLeft { player_id } => {
                if let Some(m) = self.members.remove(&player_id) {
                    self.lobby_notice(&format!("{} left", m.name));
                }
            }
            Msg::LobbyMap { mapname } => {
                if mapname != self.mapname {
                    self.mapname = mapname;
                    self.loadout = settings::loadout(&self.mapname);
                    if let Some(n) = self.loadout {
                        self.broadcast(Msg::Loadout { building_id: 0xffff, snowballers: n });
                    }
                }
            }
            Msg::MatchLoad { mapname } => {
                if self.world.is_none() {
                    self.client_load(&mapname);
                }
            }
            Msg::MatchEnd => {
                if self.in_match() {
                    self.running = false;
                    if self.phase == Phase::Waiting {
                        self.back_to_lobby();
                    }
                }
            }
            Msg::GameStart => {
                if self.phase == Phase::Waiting {
                    println!("The match starts");
                    self.phase = Phase::Playing;
                }
            }
            Msg::ChatMessage { msg, from_id, to_id } => {
                let to = (to_id != 0xffff).then_some(to_id);
                self.show_chat(&msg, from_id, to);
            }
            Msg::WhoYouAre { player_id } => {
                if let Some(w) = self.world.as_mut() {
                    if w.players.contains_key(&player_id) {
                        w.me = Some(player_id);
                        look_at_starting_igloo(w);
                    }
                }
            }
            m => {
                if let Some(w) = self.world.as_mut() {
                    client_message(w, m);
                }
            }
        }
    }
}

/// One status line for tests.
fn stats_line(w: &World) -> String {
    let mut parts = Vec::new();
    for p in w.players.values() {
        let regions = w.regions.iter().filter(|r| r.player == Some(p.id) && r.igloo.is_some()).count();
        let units = (0..w.units.len()).filter(|&u| w.igloo_player(u) == Some(p.id)).count();
        let sb = (0..w.units.len()).filter(|&u| w.igloo_player(u) == Some(p.id) && w.units[u].kind == UnitKind::Snowballer).count();
        let v = match p.victory {
            Some(true) => "won",
            Some(false) => "lost",
            None => "-",
        };
        let storage: i32 = w.buildings.iter().filter(|b| b.player == Some(p.id)).map(|b| b.storage[1]).sum();
        let snow: i32 = w.buildings.iter().filter(|b| b.player == Some(p.id)).map(|b| b.storage[2]).sum();
        let walls = w.walls.iter().filter(|s| s.alive && s.builder == Some(p.id)).count();
        parts.push(format!("{}[{}]:igloos={},units={}({}sb/{}wk),crystal={},snow={},walls={},{}", p.name, p.id, regions, units, sb, units - sb, storage, snow, walls, v));
    }
    let frozen = w.units.iter().filter(|u| u.state == State::Frozen).count();
    let inside = w.units.iter().filter(|u| u.state == State::InBuilding).count();
    let cold = w.units.iter().filter(|u| u.warmth > 0 && u.warmth < 5 && !matches!(u.state, State::InBuilding | State::Entering)).count();
    let me = w.me.map(|m| m.to_string()).unwrap_or("-".into());
    // my snowballers out on the snow: "power:snowballs in hand" counts
    let mut held: std::collections::BTreeMap<String, usize> = Default::default();
    for u in 0..w.units.len() {
        if w.igloo_player(u) == w.me && w.units[u].kind == UnitKind::Snowballer && !matches!(w.units[u].state, State::InBuilding | State::Entering | State::Frozen) {
            let p = match crate::plugins::power_of(w, u) {
                Some(k) => format!("{:?}", k),
                None => "none".into(),
            };
            *held.entry(format!("{}:{}", p, w.units[u].snowballs)).or_default() += 1;
        }
    }
    let held: Vec<String> = held.iter().map(|(k, v)| format!("{}x{}", k, v)).collect();
    let dmos = w.dmos.iter().filter(|d| !d.hidden).count();
    let mine: Vec<usize> = (0..w.units.len()).filter(|&u| w.igloo_player(u) == w.me).collect();
    let my_workers = mine.iter().filter(|&&u| w.units[u].kind == UnitKind::Worker).count();
    let my_pending = mine.iter().filter(|&&u| w.units[u].switch_pending).count();
    let my_fish: i32 = (0..w.buildings.len()).filter(|&b| w.buildings[b].player == w.me).map(|b| w.num_storage(b, crate::world::ResKind::Fish)).sum();
    let walls = w.walls.iter().filter(|s| s.built()).count();
    format!("mine: workers={} snowballers={} pending={} fish={} || me={} frozen={} inside={} cold={} snowballs={} walls={} held=[{}] dmos_shown={} | {} | powerups {}", my_workers, mine.len() - my_workers, my_pending, my_fish, me, frozen, inside, cold, w.snowballs.len(), walls, held.join(" "), dmos, parts.join(" "), crate::plugins::summary(w))
}

/// Team colours: every player gets one of these at random (not the colour
/// of their igloo's region in the map).
const TEAM_COLORS: [[u8; 3]; 12] = [
    [220, 40, 40],   // red
    [40, 90, 230],   // blue
    [40, 170, 60],   // green
    [240, 200, 30],  // yellow
    [150, 60, 200],  // purple
    [250, 130, 20],  // orange
    [30, 190, 200],  // cyan
    [235, 90, 170],  // pink
    [120, 70, 30],   // brown
    [140, 220, 40],  // lime
    [20, 40, 120],   // navy
    [130, 130, 30],  // olive
];

/// A team colour nobody of `taken` has yet (any one if all are taken).
fn free_color(taken: Vec<[u8; 3]>, rng: &mut crate::rng::Rng) -> [u8; 3] {
    let free: Vec<[u8; 3]> = TEAM_COLORS.iter().copied().filter(|c| !taken.contains(c)).collect();
    let from = if free.is_empty() { TEAM_COLORS.to_vec() } else { free };
    from[rng.randint(0, from.len() as i32 - 1) as usize]
}

/// A computer player's id (`FIRST_AI_ID` and up).
fn new_ai_id(w: &World) -> Pid {
    let mut id = FIRST_AI_ID;
    while w.players.contains_key(&id) {
        id += 1;
    }
    id
}

/// A human player `id` joins: give them a free igloo, or one played by the
/// computer (never another human's).
pub fn add_player(w: &mut World, id: Pid, name: &str, color: [u8; 3]) -> Option<Pid> {
    let mut idx: Vec<usize> = (0..w.regions.len()).collect();
    w.rng.shuffle(&mut idx);
    let ri = idx.into_iter().find(|&ri| {
        let r = &w.regions[ri];
        r.igloo.is_some() && r.player.map(|p| w.players.get(&p).map(|p| p.kind == PlayerKind::Ai && p.id >= FIRST_AI_ID).unwrap_or(true)).unwrap_or(true)
    })?;
    let old = w.regions[ri].player;
    let mut p = Player::new(id, name, PlayerKind::Human, color);
    p.loading = true;
    w.players.insert(id, p);
    w.send(Msg::NewPlayer { player_id: id, name: name.to_string(), color, loading: true });
    w.set_region_player(ri, Some(id));
    // (a computer player left without igloos is gone)
    if let Some(o) = old {
        if !w.is_alive(o) {
            w.players.remove(&o);
        }
    }
    Some(id)
}

/// At the start: give every player's igloo the penguins they chose, and
/// tell the players (host / single player).
fn apply_loadouts(w: &mut World) {
    let chosen: Vec<(Pid, u16)> = w.players.values().filter_map(|p| p.loadout.map(|n| (p.id, n))).collect();
    for (pid, n) in chosen {
        let igloos: Vec<usize> = (0..w.buildings.len()).filter(|&b| w.buildings[b].player == Some(pid)).collect();
        for b in igloos {
            w.apply_loadout(b, n);
            let n = w.buildings[b].loadout.unwrap_or(n);
            w.send(Msg::Loadout { building_id: b as u16, snowballers: n });
        }
    }
}

/// The AI takes every igloo nobody plays.
pub fn add_map_players(w: &mut World) {
    for ri in 0..w.regions.len() {
        if w.regions[ri].player.is_some() || w.regions[ri].igloo.is_none() {
            continue;
        }
        let id = new_ai_id(w);
        let name = format!("ai{}", w.players.len());
        let taken: Vec<[u8; 3]> = w.players.values().map(|p| p.color).collect();
        let color = free_color(taken, &mut w.rng);
        let mut pl = Player::new(id, &name, PlayerKind::Ai, color);
        pl.ai_level = ai::default_level();
        w.players.insert(id, pl);
        w.send(Msg::NewPlayer { player_id: id, name, color, loading: false });
        w.set_region_player(ri, Some(id));
        // each AI its own mix of snowballers and workers (from a quarter
        // to four fifths snowballers), told to everybody like a player's
        if let Some(b) = w.regions[ri].igloo {
            let total = w.buildings[b].start_units.len() as i32;
            if total > 0 {
                let lo = (total as f64 * 0.25).round() as i32;
                let hi = ((total as f64 * 0.8).round() as i32).max(lo);
                let n = w.rng.randint(lo, hi) as u16;
                w.apply_loadout(b, n);
                w.send(Msg::Loadout { building_id: b as u16, snowballers: n });
                ai::setup(w, id);
            }
        }
    }
}

pub fn look_at_starting_igloo(w: &mut World) {
    ctrl::look_at_home(w);
}

/// Test hook: SNOWBALLZ_LOOK=fx,fy[,zoom] looks at a spot (fractions of the
/// map), zoomed (at the start, and again for each screenshot).
fn test_look(w: &mut World) {
    // (SNOWBALLZ_SELECT=1: my penguins out on the map are selected, to see
    // the command bar)
    if std::env::var("SNOWBALLZ_SELECT").is_ok_and(|v| v == "1") && w.me.is_some() {
        for u in 0..w.units.len() {
            if w.igloo_player(u) == w.me && w.units[u].state != crate::world::State::InBuilding {
                w.units[u].selected = true;
                w.selected.insert(u);
            }
        }
    }
    let Ok(look) = std::env::var("SNOWBALLZ_LOOK") else { return };
    let f: Vec<f64> = look.split(',').filter_map(|v| v.parse().ok()).collect();
    if f.len() < 2 {
        return;
    }
    if let Some(&z) = f.get(2) {
        ctrl::change_zoom(w, z - w.view.zoom, None);
    }
    ctrl::look_at(w, f[0] * (w.size.0 * 32) as f64, f[1] * (w.size.1 * 32) as f64);
}

/// The units of a player's order that really belong to that player.
fn units_of_sender(w: &World, ids: &[u16], c: ConnId) -> Vec<usize> {
    ids.iter()
        .map(|&i| i as usize)
        .filter(|&i| i < w.units.len())
        .filter(|&i| w.igloo_player(i).and_then(|p| w.players.get(&p)).map(|p| p.connection == Some(c)).unwrap_or(false))
        .collect()
}

/// (host) The whole match as it stands, for a player who has just loaded
/// it (`player`: their id in it; None: they watch).
fn send_match_state(w: &mut World, c: ConnId, player: Option<Pid>) {
    let mut out: Vec<Msg> = Vec::new();
    for p in w.players.values() {
        out.push(Msg::NewPlayer { player_id: p.id, name: p.name.clone(), color: p.color, loading: p.loading });
    }
    for (i, b) in w.buildings.iter().enumerate() {
        if let Some(p) = b.player {
            out.push(Msg::BuildingOwner { building_id: i as u16, player_id: p });
        }
        if let Some(n) = b.loadout {
            out.push(Msg::Loadout { building_id: i as u16, snowballers: n });
        }
        out.push(Msg::BuildingStorage { building_id: i as u16, fish: net::clamp_i16(b.storage[0] as f64), crystal: net::clamp_i16(b.storage[1] as f64), snow: net::clamp_i16(b.storage[2] as f64), ice: net::clamp_i16(b.storage[3] as f64) });
        if b.jeopardy {
            out.push(crate::world::siege_msg(i, b, w.now()));
        }
    }
    if let Some(p) = player {
        out.push(Msg::WhoYouAre { player_id: p });
    }
    for (i, d) in w.dmos.iter().enumerate() {
        out.push(Msg::CreateDmo {
            dmo_id: i as u16,
            image_name: d.image_name.clone(),
            position: (d.position.0 as u16, d.position.1 as u16),
            obstruction: d.obstruction,
            hidden: d.hidden,
            minimapimage: d.minimapimage.clone().unwrap_or_default(),
        });
    }
    for r in &w.resources {
        if r.kind.gatherable() {
            let t = &w.tiles[r.tile];
            out.push(Msg::ResourceQuantity { tx: t.x as i16, ty: t.y as i16, q: net::clamp_i16(r.quantity as f64) });
        }
    }
    for (i, u) in w.units.iter().enumerate() {
        out.push(Msg::UnitSnapshot {
            unit_id: i as u16,
            x: u.x as i16,
            y: u.y as i16,
            dir_x: u.direction.0 as i8,
            dir_y: u.direction.1 as i8,
            state_id: u.state.index(),
            holding_id: ResKind::holding_id(u.holding),
            warmth: net::clamp_i16(u.warmth as f64),
            igloo: u.igloo as u16,
            snowballer: u.kind == UnitKind::Snowballer,
            snowballs: net::clamp_i16(u.snowballs as f64),
        });
        for e in &u.emblems {
            out.push(Msg::UnitAddEmblem { unit_id: i as u16, image_name: e.image_name.clone(), animate: e.animate, offset: (e.offset.0 as i16, e.offset.1 as i16) });
        }
    }
    for p in w.players.values() {
        if p.victory.is_some() {
            out.push(Msg::PlayerVictory { player_id: p.id, victory: p.victory });
        }
    }
    for m in out {
        w.send_to(m, &[c], &[]);
    }
    if let Some(ms) = crate::plugins::next_drop_in(w) {
        crate::plugins::announce(w, ms, false, Some(c));
    }
    crate::alliance::send_state_to(w, c);
    crate::wall::send_state_to(w, c);
    crate::tower::send_state_to(w, c);
    crate::hall::send_state_to(w, c);
    crate::school::send_state_to(w, c);
    crate::ai::send_levels_to(w, c);
    // (a match that already runs: straight in)
    if w.started {
        w.send_to(Msg::GameStart, &[c], &[]);
    }
}

/// (host) A match message from a player.
fn server_message(w: &mut World, m: Msg, c: ConnId) {
    match m {
        Msg::SetJob { pos, run_mode, unit_ids } => {
            let pos = (pos.0 as i32, pos.1 as i32);
            if w.tile_index(pos.0, pos.1).is_none() {
                return;
            }
            let us = units_of_sender(w, &unit_ids, c);
            crate::formation::order(w, &us, pos, run_mode);
        }
        Msg::DisbanUnits { unit_ids } => {
            for u in units_of_sender(w, &unit_ids, c) {
                unit::disban(w, u);
            }
        }
        Msg::Control { text } => {
            let sender = w.players.iter().find(|(_, p)| p.connection == Some(c)).map(|(&id, _)| id);
            crate::plugins::host_control(w, &text, sender);
        }
        _ => {}
    }
}

/// (player) A match message from the host.
fn client_message(w: &mut World, m: Msg) {
    match m {
        Msg::NewPlayer { player_id, name, color, loading } => {
            let mut p = Player::new(player_id, &name, PlayerKind::Human, color);
            p.loading = loading;
            if let Some(old) = w.players.get(&player_id) {
                p.ai_level = old.ai_level;
                p.victory = old.victory;
            }
            w.players.insert(player_id, p);
        }
        Msg::ClientFinishedLoading { player_id } => {
            if let Some(p) = w.players.get_mut(&player_id) {
                p.loading = false;
            }
        }
        Msg::Loadout { building_id, snowballers } => w.apply_loadout(building_id as usize, snowballers),
        Msg::CreateDmo { dmo_id, image_name, position, obstruction, hidden, minimapimage } => {
            let mm = if minimapimage.is_empty() { None } else { Some(minimapimage) };
            let d = Dmo::new(&image_name, (position.0 as i32, position.1 as i32), hidden, obstruction, mm, false);
            match (dmo_id as usize).cmp(&w.dmos.len()) {
                std::cmp::Ordering::Equal => w.dmos.push(d),
                std::cmp::Ordering::Less => w.dmos[dmo_id as usize] = d,
                std::cmp::Ordering::Greater => {}
            }
        }
        Msg::Control { text } => crate::plugins::client_control(w, &text),
        Msg::ResourceQuantity { tx, ty, q } => {
            if let Some(r) = w.tile(tx as i32, ty as i32).and_then(|t| t.resource) {
                w.resources[r].quantity = q as i32;
            }
        }
        Msg::UnitPosition { unit_id, x, y, dir_x, dir_y, state_id, holding_id } => {
            let ui = unit_id as usize;
            if ui < w.units.len() && w.tile_index(x as i32, y as i32).is_some() {
                unit::handle_position(w, ui, x as i32, y as i32, (dir_x as i32, dir_y as i32), State::from_index(state_id), ResKind::from_holding_id(holding_id));
            }
        }
        Msg::UnitSnapshot { unit_id, x, y, dir_x, dir_y, state_id, holding_id, warmth, igloo, snowballer, snowballs } => {
            let ui = unit_id as usize;
            let kind = if snowballer { UnitKind::Snowballer } else { UnitKind::Worker };
            // (one the match made after it started: a training camp's)
            if ui >= w.units.len() {
                crate::camp::make_unit(w, ui, kind, (x as i32, y as i32), igloo as usize);
            }
            if ui < w.units.len() && w.tile_index(x as i32, y as i32).is_some() && (igloo as usize) < w.buildings.len() {
                let snap = unit::Snapshot {
                    pos: (x as i32, y as i32),
                    dir: (dir_x as i32, dir_y as i32),
                    state: State::from_index(state_id),
                    holding: ResKind::from_holding_id(holding_id),
                    warmth: warmth as i32,
                    igloo: igloo as usize,
                    kind,
                    snowballs: snowballs as i32,
                };
                unit::apply_snapshot(w, ui, snap);
            }
        }
        Msg::Snowball { unit_id, .. } => {
            let ui = unit_id as usize;
            if ui < w.units.len() {
                unit::handle_snowball(w, ui, &m);
            }
        }
        Msg::Warmth { unit_id, warmth } => {
            if let Some(u) = w.units.get_mut(unit_id as usize) {
                u.warmth = warmth as i32;
            }
        }
        Msg::UnitIglooChange { unit_id, building_id } => {
            if (building_id as usize) < w.buildings.len() {
                if let Some(u) = w.units.get_mut(unit_id as usize) {
                    u.igloo = building_id as usize;
                }
            }
        }
        Msg::UnitAddEmblem { unit_id, image_name, animate, offset } => {
            let ui = unit_id as usize;
            if ui < w.units.len() {
                w.add_emblem(ui, Emblem::new(&image_name, animate, (offset.0 as i32, offset.1 as i32)));
            }
        }
        Msg::UnitRemoveEmblem { unit_id } => {
            if let Some(u) = w.units.get_mut(unit_id as usize) {
                u.emblems.clear();
            }
        }
        Msg::BuildingOwner { building_id, player_id } => {
            let bi = building_id as usize;
            if bi < w.buildings.len() && w.players.contains_key(&player_id) && w.buildings[bi].player != Some(player_id) {
                w.set_building_player(bi, Some(player_id));
                let r = w.buildings[bi].region;
                w.set_region_player(r, Some(player_id));
            }
        }
        Msg::BuildingJeopardy { building_id, jeopardy, player_taking_over_id, progress, rising, counts } => {
            let now = w.now();
            if let Some(b) = w.buildings.get_mut(building_id as usize) {
                b.jeopardy = jeopardy != 0;
                b.player_taking_over = Some(player_taking_over_id);
                b.siege_ms = (progress as u32).min(TAKEOVER_TIME);
                b.siege_at = now;
                b.siege_rising = rising;
                b.siege_counts = counts.chunks_exact(2).map(|c| (c[0], c[1])).collect();
            }
        }
        Msg::BuildingStorage { building_id, fish, crystal, snow, ice } => {
            if let Some(b) = w.buildings.get_mut(building_id as usize) {
                b.storage = [fish as i32, crystal as i32, snow as i32, ice as i32];
            }
        }
        Msg::DmoHidden { dmo_id, hidden } => {
            if let Some(d) = w.dmos.get_mut(dmo_id as usize) {
                d.hidden = hidden != 0;
            }
        }
        Msg::PlayerVictory { player_id, victory } => {
            if let Some(p) = w.players.get_mut(&player_id) {
                p.victory = victory;
            }
        }
        _ => {}
    }
}
