//! The game world (data.py + map.py + player.py of the Python version):
//! tiles, regions, igloos, penguins, resources and players, the map loader,
//! and the setters that also tell the network about a change (what the
//! Master* classes did).

use crate::ai::Ai;
use crate::clock;
use crate::effects::{ImprintSet, SnowParticles, Snowflakes};
use crate::gfx::{self, Font, Tex};
use crate::image::Image;
use crate::ini::Ini;
use crate::net::{self, ConnId, Msg, Net};
use crate::plugins::{self, Event, Plugins};
use crate::rng::Rng;
use crate::settings;
use crate::snowball::Snowball;
use crate::zip::Zip;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub type Pid = u16;

pub const ELEV_MULT: f64 = 4.0;
pub const IGLOO_SIZE: i32 = 4;
pub const IGLOO_RANGE: i32 = 10;
pub const TAKEOVER_TIME: u32 = 30000;
/// A snow mound's top left tile in a map's resources picture.
pub const SNOW_COLOR: [u8; 4] = [255, 255, 255, 255];
/// A block of ice (1 x 1, runs out) in a map's resources picture.
pub const ICE_COLOR: [u8; 4] = [128, 192, 255, 255];
/// An ice mound's top left tile in a map's resources picture.
pub const ICE_MOUND_COLOR: [u8; 4] = [64, 128, 255, 255];
pub const SMOKE_START: (f64, f64) = (101.0, 30.0);

/// The takeover's progress (ms, 0..=TAKEOVER_TIME) at time `now`: it goes
/// up while the invaders in the lead outnumber the defenders, else down,
/// at the same speed.
pub fn siege_progress(b: &Building, now: u32) -> u32 {
    let dt = now.wrapping_sub(b.siege_at);
    let dt = if (dt as i32) < 0 { 0 } else { dt };
    if !b.jeopardy {
        0
    } else if b.siege_rising {
        b.siege_ms.saturating_add(dt).min(TAKEOVER_TIME)
    } else {
        b.siege_ms.saturating_sub(dt)
    }
}

/// The message with an igloo's invasion as it stands (the counts as
/// [team, penguins, team, penguins, ...]).
pub fn siege_msg(bi: usize, b: &Building, now: u32) -> Msg {
    Msg::BuildingJeopardy {
        building_id: bi as u16,
        jeopardy: b.jeopardy as u8,
        player_taking_over_id: b.player_taking_over.unwrap_or(0),
        progress: siege_progress(b, now).min(u16::MAX as u32) as u16,
        rising: b.siege_rising,
        counts: b.siege_counts.iter().flat_map(|&(p, n)| [p, n]).collect(),
    }
}

/// The 8 directions in sprite sheet row order.
pub const DIRECTIONS: [(i32, i32); 8] = [(0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1), (1, 0), (1, 1)];

pub fn dir_index(d: (i32, i32)) -> usize {
    DIRECTIONS.iter().position(|&x| x == d).unwrap_or(0)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    /// single player
    Local,
    Server,
    Client,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TileKind {
    Snow,
    Ice,
}

pub struct Tile {
    pub x: i32,
    pub y: i32,
    pub kind: TileKind,
    pub building: Option<usize>,
    pub building_root: bool,
    pub resource: Option<usize>,
    pub region: usize,
    pub elevation: f64,
    /// a snow wall section on it (`World::walls`)
    pub wall: Option<usize>,
    /// a tower on it (`World::towers`)
    pub tower: Option<usize>,
    /// a school or training camp on it (`World::halls`)
    pub hall: Option<usize>,
}

pub struct Region {
    pub player: Option<Pid>,
    pub tiles: Vec<usize>,
    pub igloo: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, PartialOrd, Ord)]
pub enum ResKind {
    Tree,
    IcePinnacle,
    Fish,
    Crystal,
    /// a snow mound (`SNOW_SIZE` x `SNOW_SIZE` tiles, never runs out)
    Snow,
    /// a block of ice (1 x 1, runs out and comes back at midnight)
    Ice,
    /// an ice mound (`SNOW_SIZE` x `SNOW_SIZE` tiles, never runs out); what
    /// it gives is ice
    IceMound,
}

/// A snow mound's size in tiles (each side).
pub const SNOW_SIZE: i32 = 3;
/// What a worker brings home from a snow mound in one trip.
pub const SNOW_LOAD: i32 = 5;
/// Gathering snow takes the gathering time divided by this.
pub const SNOW_GATHER_DIV: u32 = 2;
/// A snow mound's quantity (it never goes down).
const SNOW_QUANTITY: i32 = 999;
/// Gathering takes the gathering time times this, in percent: a block of
/// ice a little slower than snow (50) but quicker than crystal (100); an
/// ice mound slower than crystal.
pub const ICE_GATHER_PCT: u32 = 60;
pub const ICE_MOUND_GATHER_PCT: u32 = 125;

impl ResKind {
    pub fn name(&self) -> &'static str {
        match self {
            ResKind::Tree => "tree",
            ResKind::IcePinnacle => "icepinnacle",
            ResKind::Fish => "fish",
            ResKind::Crystal => "crystal",
            ResKind::Snow => "snow",
            ResKind::Ice => "ice",
            ResKind::IceMound => "icemound",
        }
    }
    pub fn from_name(s: &str) -> Option<ResKind> {
        match s.trim() {
            "tree" => Some(ResKind::Tree),
            "icepinnacle" => Some(ResKind::IcePinnacle),
            "fish" => Some(ResKind::Fish),
            "crystal" => Some(ResKind::Crystal),
            "snow" => Some(ResKind::Snow),
            "ice" => Some(ResKind::Ice),
            "icemound" => Some(ResKind::IceMound),
            _ => None,
        }
    }
    pub fn gatherable(&self) -> bool {
        matches!(self, ResKind::Fish | ResKind::Crystal | ResKind::Snow | ResKind::Ice | ResKind::IceMound)
    }
    /// Never runs out (and is not refilled at midnight): the mounds.
    pub fn endless(&self) -> bool {
        matches!(self, ResKind::Snow | ResKind::IceMound)
    }
    /// What a worker carries home from it.
    pub fn carried(&self) -> ResKind {
        if *self == ResKind::IceMound { ResKind::Ice } else { *self }
    }
    /// Its place in an igloo's storage (fish, crystal, snow, ice).
    pub fn storage_index(&self) -> usize {
        match self {
            ResKind::Crystal => 1,
            ResKind::Snow => 2,
            ResKind::Ice | ResKind::IceMound => 3,
            _ => 0,
        }
    }
    /// How many tiles each side it covers.
    pub fn size(&self) -> i32 {
        if matches!(self, ResKind::Snow | ResKind::IceMound) { SNOW_SIZE } else { 1 }
    }
    /// index in the network's holding list [None, fish, crystal, snow, ice]
    pub fn holding_id(h: Option<ResKind>) -> u8 {
        match h {
            Some(ResKind::Fish) => 1,
            Some(ResKind::Crystal) => 2,
            Some(ResKind::Snow) => 3,
            Some(ResKind::Ice | ResKind::IceMound) => 4,
            _ => 0,
        }
    }
    pub fn from_holding_id(i: u8) -> Option<ResKind> {
        match i {
            1 => Some(ResKind::Fish),
            2 => Some(ResKind::Crystal),
            3 => Some(ResKind::Snow),
            4 => Some(ResKind::Ice),
            _ => None,
        }
    }
}

pub struct Resource {
    pub tile: usize,
    pub kind: ResKind,
    pub quantity: i32,
    pub image: Tex,
    pub empty_image: Option<Tex>,
    pub x: f64,
    pub y: f64,
}

impl Resource {
    pub fn texture(&self) -> Tex {
        match self.empty_image {
            Some(e) if self.quantity <= 0 => e,
            _ => self.image,
        }
    }
}

/// Dynamic map objects (the power-ups on the map).
pub struct Dmo {
    pub image_name: String,
    pub position: (i32, i32),
    pub hidden: bool,
    pub obstruction: bool,
    pub minimapimage: Option<String>,
    pub animate: bool,
    pub alpha: f64,
    pub speed: f64,
}

impl Dmo {
    pub fn new(image_name: &str, position: (i32, i32), hidden: bool, obstruction: bool, minimapimage: Option<String>, animate: bool) -> Dmo {
        Dmo {
            image_name: image_name.to_string(),
            position,
            hidden,
            obstruction,
            minimapimage,
            animate,
            alpha: if animate { 0.7 } else { 1.0 },
            speed: 0.012,
        }
    }

    pub fn doanimate(&mut self) {
        if self.animate {
            self.alpha += self.speed;
            // (a gentle pulse, see-through enough not to hide things)
            if self.alpha > 0.85 {
                self.alpha = 0.85;
                self.speed = -self.speed;
            } else if self.alpha < 0.45 {
                self.alpha = 0.45;
                self.speed = -self.speed;
            }
        }
    }
}

/// An igloo.
pub struct Building {
    pub x: i32,
    pub y: i32,
    pub tile: usize,
    pub region: usize,
    pub construction: i32,
    /// fish, crystal, snow
    pub storage: [i32; 4],
    pub units: BTreeSet<usize>,
    pub units_in_building: BTreeSet<usize>,
    pub player: Option<Pid>,
    /// being invaded (enemy penguins inside)
    pub jeopardy: bool,
    /// the invading team in the lead (the one the takeover is for)
    pub player_taking_over: Option<Pid>,
    /// the takeover's progress (0..=TAKEOVER_TIME ms) at `siege_at`
    pub siege_ms: u32,
    pub siege_at: u32,
    /// the progress goes up (else down) from `siege_at` on
    pub siege_rising: bool,
    /// penguins inside per team while invaded: the owner first, then the
    /// invaders (the one in the lead first)
    pub siege_counts: Vec<(Pid, u16)>,
    /// (host) when a penguin of each team last went in
    pub entered_at: BTreeMap<Pid, u32>,
    pub smoke: Vec<((f64, f64), i32)>,
    pub smoke_counter: u32,
    /// the penguins this igloo started the match with (in creation order)
    pub start_units: Vec<usize>,
    /// the snowballers its owner chose for the start (None: the map's mix)
    pub loadout: Option<u16>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnitKind {
    Worker,
    Snowballer,
}

impl UnitKind {
    pub fn name(&self) -> &'static str {
        match self {
            UnitKind::Worker => "worker",
            UnitKind::Snowballer => "snowballer",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Idle,
    Walking,
    Frozen,
    Throwing,
    Gathering,
    Entering,
    InBuilding,
    Unloading,
    GettingSnowball,
    Stray,
}

const STATES: [State; 10] = [
    State::Idle,
    State::Walking,
    State::Frozen,
    State::Throwing,
    State::Gathering,
    State::Entering,
    State::InBuilding,
    State::Unloading,
    State::GettingSnowball,
    State::Stray,
];

impl State {
    pub fn index(&self) -> u8 {
        STATES.iter().position(|s| s == self).unwrap_or(9) as u8
    }
    pub fn from_index(i: u8) -> State {
        *STATES.get(i as usize).unwrap_or(&State::Stray)
    }
}

/// What a penguin's brain answers: walk one tile, wait (try again next
/// frame) or "can't" (wait a little before trying again).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Go(i32, i32),
    Wait,
    Fail,
}

impl Step {
    pub fn is_go(&self) -> bool {
        matches!(self, Step::Go(..))
    }
}

#[derive(Clone, Debug)]
pub struct Emblem {
    pub image_name: String,
    pub animate: bool,
    pub offset: (i32, i32),
    pub alpha: f64,
}

impl Emblem {
    pub fn new(image_name: &str, animate: bool, offset: (i32, i32)) -> Emblem {
        // (power-up icons over a carrier: a little see-through, so they
        // don't hide what's behind them)
        Emblem { image_name: image_name.to_string(), animate, offset, alpha: if animate { 0.7 } else { 1.0 } }
    }
}

/// What a penguin was doing when it went to warm up.
#[derive(Clone, Copy, Debug)]
pub struct ColdJob {
    pub target_pos: Option<(i32, i32)>,
    pub target_resource: Option<usize>,
    pub stray_range: i32,
    pub igloo: usize,
}

pub struct Unit {
    #[allow(dead_code)]
    pub id: usize,
    pub kind: UnitKind,
    pub x: i32,
    pub y: i32,
    pub draw_x: f64,
    pub draw_y: f64,
    pub current_frame: i32,
    pub anim_time: f64,
    pub group: Option<u8>,
    pub selected: bool,
    pub warmth: i32,
    pub max_warmth: i32,
    pub prv_node: Option<(i32, i32)>,
    pub igloo: usize,
    pub target_pos: Option<(i32, i32)>,
    pub stray_range: i32,
    pub(crate) gtb: Option<usize>,
    pub state: State,
    pub holding: Option<ResKind>,
    pub targeted_unit: Option<usize>,
    /// the enemy penguin it was sent after (right-clicked)
    pub hunt: Option<usize>,
    pub moving: bool,
    pub direction: (i32, i32),
    pub target_resource: Option<usize>,
    pub last_tiles: Vec<(i32, i32)>,
    pub counter: u32,
    pub fail_time: u32,
    pub run_mode: bool,
    pub emblems: Vec<Emblem>,
    pub sx: crate::effects::Lerp,
    pub sy: crate::effects::Lerp,
    pub snowballs: i32,
    pub going_for: Option<ResKind>,
    pub gathering_from: Option<usize>,
    pub player: Option<Pid>,
    pub frozen_since: Option<u32>,
    pub next_position: Option<((i32, i32), (i32, i32), State, Option<ResKind>)>,
    pub next_snowball: Option<(f64, f64, f64, f64, usize)>,
    pub last_state_sent: State,
    /// Sent home to change class (worker <-> snowballer).
    pub switch_pending: bool,
    /// Inside, changing class: done at this time.
    pub switch_done_at: Option<u32>,
    /// The warmth last drawn, and when it last went down (a hit: the
    /// penguin flashes blue for a moment).
    pub drawn_warmth: i32,
    pub hit_at: Option<u32>,
    /// (host) when it last threw or was hit; out of combat for
    /// `unit::REGEN_AFTER_MS` it slowly warms up (`unit::regen_tick`)
    pub last_combat: u32,
    /// (host) when it last warmed up that way
    pub last_regen: u32,
    /// (wandering) it stands about until this time
    pub rest_until: u32,
    /// (workers) the wall tile it builds / turns into ice / patches up /
    /// takes down, and where it stands to do it
    pub build_wall: Option<usize>,
    pub wall_spot: Option<(i32, i32)>,
    /// (the walls, `World::wall_version`, its place was chosen for)
    pub wall_spot_version: u32,
    /// (snowballers) the wall tile it was sent to knock down
    pub wall_target: Option<usize>,
    /// (snowballers) the tower it is up on, and the one it is going up
    pub tower: Option<usize>,
    pub go_tower: Option<usize>,
    /// (workers) the tower it builds
    pub build_tower: Option<usize>,
    /// (workers) the school or training camp it builds
    pub build_hall: Option<usize>,
    /// (snowballers) the power-up it is on its way to a school for, or
    /// learning there (everybody knows it; the host keeps the rest of the
    /// trip in `lesson`)
    pub trip: Option<crate::plugins::PowerKind>,
    /// (snowballers) inside that school for the lesson (out of sight and
    /// out of reach), and when it comes out (game time)
    pub in_hall: Option<usize>,
    pub in_hall_until: u32,
    /// (host) its school trip: which school, who paid, where it goes after
    pub lesson: Option<crate::school::Lesson>,
    /// (on a tower) when it went up, on its way down (and, host, when it is
    /// down), and where it is on the deck (drawing)
    pub tower_since: u32,
    pub tower_leaving: bool,
    pub tower_leave_at: Option<u32>,
    pub deck: crate::tower::Deck,
    /// The way round walls (see `path`): the tiles still to go, where to,
    /// and the walls it was found for (`World::wall_version`); `blocked`:
    /// the walls close the way there off (it ends short of it).
    pub path: Vec<(i32, i32)>,
    pub path_goal: Option<(i32, i32)>,
    pub path_version: u32,
    pub path_blocked: bool,
    /// (drawing) how far a gathering penguin is drawn from its tile: onto
    /// a ring round what it gathers, sprung there and back; its speed; and
    /// last frame's feet in its sprite and whether it was gathering then
    /// (a new sprite keeps its feet where they were)
    pub gather_shift: (f64, f64),
    pub gather_vel: (f64, f64),
    pub drawn_feet: Option<(f64, f64)>,
    pub drawn_gathering: bool,
    /// (host) gone to warm up: the job it left (where it was sent, the
    /// resource it worked, how far it may stray there) and the igloo it
    /// went to; taken up again once it is warm (`unit::resume_job`)
    pub cold_job: Option<ColdJob>,
    /// (snowballers) keeps its place in its group's formation when ordered
    /// about (see `formation`)
    pub formation: bool,
}

impl Unit {
    pub fn go_to_building(&self) -> Option<usize> {
        self.gtb
    }

    /// (the old property setter: a penguin that is entering, or is inside
    /// with somewhere to go, keeps its building)
    pub fn set_go_to_building(&mut self, b: Option<usize>) {
        if self.state != State::Entering && (self.state != State::InBuilding || self.gtb.is_none()) {
            self.gtb = b;
        }
    }

    pub fn sprite_xy(&self, t: u32) -> (f64, f64) {
        (self.sx.get(t), self.sy.get(t))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlayerKind {
    Human,
    Ai,
}

pub struct Player {
    pub id: Pid,
    pub name: String,
    pub kind: PlayerKind,
    pub color: [u8; 3],
    pub glcolor: [f32; 3],
    pub connection: Option<ConnId>,
    pub loading: bool,
    /// tile -> how long it stays interesting (in AI ticks), insertion order
    pub alert_tiles: Vec<((i32, i32), i32)>,
    pub snowballer_alert_range: f64,
    pub open_resources: BTreeSet<usize>,
    pub victory: Option<bool>,
    pub ai: Ai,
    /// how many of the starting penguins should be snowballers (the rest
    /// are workers); None keeps the map's mix
    pub loadout: Option<u16>,
    /// (computer players) how well it plays
    pub ai_level: crate::ai::AiLevel,
}

impl Player {
    pub fn new(id: Pid, name: &str, kind: PlayerKind, color: [u8; 3]) -> Player {
        // (components of exactly 0 or 1 were taken as already being 0..1)
        let glcolor = color.map(|c| if c > 1 { c as f32 / 255.0 } else { c as f32 });
        Player {
            id,
            name: name.to_string(),
            kind,
            color,
            glcolor,
            connection: None,
            loading: false,
            alert_tiles: Vec::new(),
            snowballer_alert_range: 40.0,
            open_resources: BTreeSet::new(),
            victory: None,
            ai: Ai::new(id),
            loadout: None,
            ai_level: crate::ai::AiLevel::Normal,
        }
    }

    pub fn set_alert(&mut self, pos: (i32, i32), v: i32) {
        match self.alert_tiles.iter_mut().find(|(p, _)| *p == pos) {
            Some(e) => e.1 = v,
            None => self.alert_tiles.push((pos, v)),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct View {
    pub x: f64,
    pub y: f64,
    pub w: i32,
    pub h: i32,
    pub zoom: f64,
}

impl View {
    pub fn scale_w(&self) -> i32 {
        (self.w as f64 / self.zoom).floor() as i32
    }
    pub fn scale_h(&self) -> i32 {
        (self.h as f64 / self.zoom).floor() as i32
    }
}

#[derive(Clone, Copy, Debug)]
pub struct UnitCfg {
    pub max_warmth: i32,
    pub gather_time: u32,
    pub create_snowball_time: u32,
}

impl Default for UnitCfg {
    fn default() -> Self {
        UnitCfg { max_warmth: 10, gather_time: 20000, create_snowball_time: 3000 }
    }
}

#[derive(Clone, Debug, Default)]
pub struct AiCfg {
    pub gather: Option<ResKind>,
    pub guard_pos: Option<(i32, i32)>,
    pub gather_force: i32,
}

pub struct Penguins {
    pub cells: Vec<[Tex; 11]>,
    /// per direction, in a 32 x 32 cell: where the penguin stands (the
    /// middle of it, just above its lowest pixel)
    pub feet: [(f64, f64); 8],
    /// and, per frame (gathering sheets only), where the orange tool it
    /// holds (a fishing rod, a pick's handle) ends, reaching out the way it
    /// faces
    pub tip: [[Option<(f64, f64)>; 10]; 8],
}

impl Penguins {
    fn load(path: &str) -> Penguins {
        let big = gfx::texture_sized(path, 512);
        let mut cells = Vec::new();
        for dc in 0..8 {
            let mut row = [big; 11];
            for (i, c) in row.iter_mut().enumerate() {
                *c = big.sub(32 * i as i32, (256 - 32) - 32 * dc, 32, 32);
            }
            cells.push(row);
        }
        let mut feet = [(16.0, 26.0); 8];
        let mut tip = [[None; 10]; 8];
        if let Ok(img) = Image::load(path) {
            let tools = path.contains("gather");
            for d in 0..8 {
                for f in 0..if tools { 10 } else { 1 } {
                    if let Some((ft, t)) = measure_cell(&img, d, f) {
                        // (the feet of the first frame: steady)
                        if f == 0 {
                            feet[d] = ft;
                        }
                        tip[d][f] = t;
                    }
                }
            }
        }
        Penguins { cells, feet, tip }
    }

    /// frame 0-9, or 10 for "idle"
    pub fn get(&self, frame: usize, dir: (i32, i32)) -> Tex {
        self.cells[dir_index(dir)][frame.min(10)]
    }
}

/// Frame `f` of direction `d` of a sheet (512 x 256 game pixels at any
/// scale): its feet and tool tip, as in `Penguins`.
fn measure_cell(img: &Image, d: usize, f: usize) -> Option<((f64, f64), Option<(f64, f64)>)> {
    let k = img.w / 512;
    if k == 0 || img.h < 256 * k {
        return None;
    }
    let (cell, x0, y0) = (32 * k, 32 * k * f, 32 * k * d);
    let (mut n, mut sx, mut bottom) = (0usize, 0usize, 0usize);
    let mut orange = Vec::new();
    for y in 0..cell {
        for x in 0..cell {
            let [r, g, b, a] = img.get(x0 + x, y0 + y).map(|v| v as i32);
            if a > 128 {
                n += 1;
                sx += x;
                bottom = bottom.max(y);
                if a > 150 && r > 150 && r - b > 90 && g < r - 30 && g > 50 {
                    orange.push((x, y));
                }
            }
        }
    }
    if n == 0 {
        return None;
    }
    let s = k as f64;
    let feet = (sx as f64 / n as f64, bottom as f64 - 2.0 * s);
    // the tip: far from its feet and out the way it faces (not its orange
    // flippers: nothing within 7 game pixels of its feet)
    let (dx, dy) = DIRECTIONS[d];
    let dn = ((dx * dx + dy * dy) as f64).sqrt();
    let score = |&(x, y): &(usize, usize)| {
        let (x, y) = (x as f64, y as f64);
        (x * dx as f64 + y * dy as f64) / dn + ((x - feet.0).powi(2) + (y - feet.1).powi(2)).sqrt()
    };
    let tip = orange
        .iter()
        .filter(|&&(x, y)| ((x as f64 - feet.0).powi(2) + (y as f64 - feet.1).powi(2)).sqrt() > 7.0 * s)
        .max_by(|a, b| score(a).total_cmp(&score(b)))
        .map(|&(tx, ty)| {
            // (a little way in from its very end, in the middle of the rod:
            // the line stays on it at any zoom)
            let near: Vec<_> = orange.iter().filter(|&&(x, y)| (x as f64 - tx as f64).powi(2) + (y as f64 - ty as f64).powi(2) < (2.5 * s).powi(2)).collect();
            let m = near.len() as f64;
            (near.iter().map(|p| p.0 as f64).sum::<f64>() / m / s, near.iter().map(|p| p.1 as f64).sum::<f64>() / m / s)
        });
    Some(((feet.0 / s, feet.1 / s), tip))
}

pub struct Textures {
    pub penguins: HashMap<&'static str, Penguins>,
    /// by unit kind: the penguin in its ice block, and its outfit
    pub frozen: HashMap<&'static str, (Tex, Tex)>,
    pub trees: Vec<Tex>,
    pub icepinnacle: Vec<Tex>,
    pub fish: Tex,
    pub fish_empty: Tex,
    pub crystal: Tex,
    pub crystal_empty: Tex,
    /// the two snow mounds
    pub snow: [Tex; 2],
    pub ice: Tex,
    pub ice_empty: Tex,
    pub ice_mound: Tex,
    pub snowball: [Tex; 2],
    pub snowparticle: Tex,
    pub smoke: Tex,
    pub selected: Tex,
    pub marker: Tex,
    pub frozen_flag: Tex,
    pub jeopardy_marker: Tex,
    pub igloo: Tex,
    /// the tower, finished and going up
    pub tower: Tex,
    pub tower_build: Tex,
    /// its roof alone: drawn over the penguins on its deck
    pub tower_roof: Tex,
    /// its pillars, each alone (drawn in front of penguins behind them)
    pub tower_pillars: Vec<Tex>,
    /// the school and the training camp, finished and going up
    pub school: Tex,
    pub school_build: Tex,
    pub training_camp: Tex,
    pub training_camp_build: Tex,
}

impl Textures {
    pub fn load() -> Textures {
        let mut penguins = HashMap::new();
        for (k, f) in [
            ("walk", "walk"),
            ("workerwalk", "workerwalk"),
            ("snowballerwalk", "snowballerwalk"),
            ("throwing", "throw"),
            ("snowballerthrowing", "snowballerthrow"),
            ("getting_snowball", "gathersnow"),
            ("snowballergetting_snowball", "snowballergathersnow"),
            ("unloadfish", "unloadfish"),
            ("workerunloadfish", "workerunloadfish"),
            ("unloadcrystal", "unloadcrystal"),
            ("workerunloadcrystal", "workerunloadcrystal"),
            ("gathering", "gatherfish"),
            ("workergathering", "workergatherfish"),
            ("gatheringcrystal", "gathercrystal"),
            ("workergatheringcrystal", "workergathercrystal"),
            ("walkfish", "walkfish"),
            ("workerwalkfish", "workerwalkfish"),
            ("walkcrystal", "walkcrystal"),
            ("workerwalkcrystal", "workerwalkfish"),
            ("unloadsnow", "unloadsnow"),
            ("workerunloadsnow", "workerunloadsnow"),
            ("walksnow", "walksnow"),
            ("workerwalksnow", "workerwalksnow"),
            ("unloadice", "unloadice"),
            ("workerunloadice", "workerunloadice"),
            ("walkice", "walkice"),
            ("workerwalkice", "workerwalkice"),
        ] {
            penguins.insert(k, Penguins::load(&format!("data/{}.png", f)));
        }
        let tt = gfx::texture_sized("data/trees.png", 256);
        let it = gfx::texture_sized("data/icepinnacles.png", 256);
        let ss = gfx::texture_sized("data/snowball.png", 16);
        Textures {
            penguins,
            frozen: ["worker", "snowballer"]
                .into_iter()
                .map(|k| (k, (gfx::texture_sized(&format!("data/frozen{}.png", k), 32), gfx::texture_sized(&format!("data/frozen{}outfit.png", k), 32))))
                .collect(),
            trees: vec![tt.sub(0, 0, 64, 64), tt.sub(64, 0, 64, 64), tt.sub(0, 64, 64, 64), tt.sub(64, 64, 64, 64)],
            icepinnacle: vec![it.sub(0, 0, 64, 64), it.sub(64, 0, 64, 64), it.sub(0, 64, 64, 64)],
            fish: gfx::texture_sized("data/fish.png", 32),
            fish_empty: gfx::texture_sized("data/fishempty.png", 32),
            crystal: gfx::texture_sized("data/crystal.png", 32),
            crystal_empty: gfx::texture_sized("data/crystalempty.png", 32),
            snow: [gfx::texture_sized("data/snowmound.png", 96), gfx::texture_sized("data/snowmound2.png", 96)],
            ice: gfx::texture_sized("data/iceblock.png", 32),
            ice_empty: gfx::texture_sized("data/iceblockempty.png", 32),
            ice_mound: gfx::texture_sized("data/icemound.png", 96),
            snowball: [ss.sub(0, 0, 8, 8), ss.sub(8, 0, 8, 8)],
            snowparticle: gfx::texture_sized("data/snowparticle.png", 4),
            smoke: gfx::texture_sized("data/smoke.png", 8),
            selected: gfx::texture_sized("data/selected.png", 32),
            marker: gfx::texture_sized("data/marker.png", 32),
            frozen_flag: gfx::texture_sized("data/frozen_flag.png", 32),
            jeopardy_marker: gfx::texture_sized("data/jeopardy_marker.png", 32),
            igloo: gfx::texture_sized("data/igloo.png", 128),
            tower: gfx::texture_sized("data/tower.png", 128),
            tower_build: gfx::texture_sized("data/towerbuild.png", 128),
            tower_roof: gfx::texture_sized("data/towerroof.png", 128),
            tower_pillars: {
                let sheet = gfx::texture_sized("data/towerpillars.png", 128 * 7);
                (0..7).map(|i| sheet.sub(i * 128, 0, 128, 256)).collect()
            },
            school: gfx::texture_sized("data/school.png", 128),
            school_build: gfx::texture_sized("data/schoolbuild.png", 128),
            training_camp: gfx::texture_sized("data/trainingcamp.png", 128),
            training_camp_build: gfx::texture_sized("data/trainingcampbuild.png", 128),
        }
    }
}

pub use crate::chat::{Chat, Message};

pub struct Imprints {
    pub snowball: ImprintSet,
    pub snowball_ice: ImprintSet,
    pub foot: ImprintSet,
    pub moves: ImprintSet,
    pub run_moves: ImprintSet,
    pub gather_moves: ImprintSet,
}

/// Something to draw in the depth-sorted draw buffer.
pub enum DrawItem {
    Tex { tex: Tex, x: f64, y: f64, color: [f32; 4] },
    /// (`width` in game pixels)
    Line { from: (f64, f64), to: (f64, f64), width: f64, color: [f32; 4] },
}

pub struct Rendered {
    pub key: (i32, f64, f64),
    pub item: DrawItem,
}

impl Rendered {
    pub fn tex(tex: Tex, x: f64, y: f64, z: i32, color: [f32; 4]) -> Rendered {
        Rendered { key: (z, y + tex.h as f64, -x), item: DrawItem::Tex { tex, x, y, color } }
    }
}

pub struct World {
    #[allow(dead_code)]
    pub map_name: String,
    pub config: Ini,
    pub size: (i32, i32),
    pub tiles: Vec<Tile>,
    pub regions: Vec<Region>,
    pub units: Vec<Unit>,
    pub buildings: Vec<Building>,
    pub resources: Vec<Resource>,
    pub dmos: Vec<Dmo>,
    pub unit_nodes: HashMap<(i32, i32), BTreeSet<usize>>,
    pub players: BTreeMap<Pid, Player>,
    pub me: Option<Pid>,
    /// set when the match starts (loadouts can be chosen until then)
    pub started: bool,
    pub role: Role,
    pub net: Option<Net>,
    pub snowballs: Vec<Snowball>,
    pub particles: Vec<SnowParticles>,
    pub selected: BTreeSet<usize>,
    pub select_box_start: Option<(f64, f64)>,
    pub select_box_end: Option<(f64, f64)>,
    /// The minimap shows (Space hides it), and the mouse is dragging on it.
    pub draw_minimap: bool,
    pub minimap_drag: bool,
    pub show_fps: bool,
    pub view: View,
    pub messages: Vec<Message>,
    pub chat: Chat,
    pub groups: [BTreeSet<usize>; 10],
    pub imprints: Imprints,
    pub flakes: Snowflakes,
    pub plugins: Plugins,
    pub ai_cfg: AiCfg,
    pub worker_cfg: UnitCfg,
    pub snowballer_cfg: UnitCfg,
    pub footprints: bool,
    /// the flags beside frozen penguins (a display setting)
    pub frozen_flags: bool,
    pub rng: Rng,
    pub tex: Textures,
    pub chat_font: Font,
    pub stat_font: Font,
    pub draw_buffer: Vec<Rendered>,
    /// the local player was defeated and watches the rest of the game
    pub spectating: bool,
    /// The frozen penguin clicked last (its thaw countdown stays shown).
    pub inspected: Option<usize>,
    /// When the player last sent penguins somewhere, and which ones (a
    /// second order soon after makes them run past the enemies).
    pub last_order: Option<(u32, BTreeSet<usize>)>,
    /// When the next power-ups drop (game time), and when the last ones
    /// did (for the countdown on the screen).
    pub powerup_drop_at: Option<u32>,
    /// The squad key / button pressed last, and when (double tap: look).
    pub last_squad_tap: Option<(usize, u32)>,
    /// Alliances: each allied player's team (players without one are on
    /// their own), the offers waiting for an answer (from, to, when) and
    /// whether the alliances panel is open.
    /// who made an alliance with whom (the smaller id first)
    pub alliances: BTreeSet<(Pid, Pid)>,
    pub offers: Vec<(Pid, Pid, u32)>,
    pub diplomacy_open: bool,
    /// "Break alliance" clicked once: with whom, when (real time)
    pub break_confirm: Option<(Pid, u32)>,
    pub powerup_dropped_at: Option<u32>,
    pub holding_mouse: bool,
    /// Snow wall tiles, and planning them: the mode (B / U / T) and the
    /// mouse drag (a wall's line, or a box round tiles).
    pub walls: Vec<crate::wall::Wall>,
    /// the towers (`tower`), and when the host last moved their building on
    pub towers: Vec<crate::tower::Tower>,
    pub tower_tick_at: u32,
    /// the schools and training camps (`hall`), and when the host last
    /// moved their building on
    pub halls: Vec<crate::hall::Hall>,
    pub hall_tick_at: u32,
    /// The school or training camp clicked on: its panel takes the
    /// command bar's place (only while no penguins are selected).
    pub selected_hall: Option<usize>,
    /// (host) news from the schools and training camps for their players,
    /// gathered for a moment so a crowd makes one line (`school::news`)
    pub hall_news: Vec<crate::school::News>,
    /// Goes up whenever a wall tile goes up or comes down (paths round the
    /// walls are found again).
    pub wall_version: u32,
    /// Match statistics per player (counted by the host, sent to everybody
    /// at the end), when the match started (game time) and how long it ran
    /// (as the host says).
    pub stats: BTreeMap<Pid, crate::stats::Stats>,
    /// Alerts and the sounds of the fight (see `alerts`).
    pub watch: crate::alerts::Watch,
    pub started_at: u32,
    pub match_ms: Option<u32>,
    pub wall_mode: Option<crate::wall::WallMode>,
    pub wall_drag: Option<crate::wall::Drag>,
}

pub const UNIT_NODE: i32 = 7;

impl World {
    pub fn now(&self) -> u32 {
        clock::now()
    }

    pub fn is_server(&self) -> bool {
        self.role != Role::Client
    }

    pub fn tile_index(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || y < 0 || x >= self.size.0 || y >= self.size.1 {
            None
        } else {
            Some((y * self.size.0 + x) as usize)
        }
    }

    pub fn tile(&self, x: i32, y: i32) -> Option<&Tile> {
        self.tile_index(x, y).map(|i| &self.tiles[i])
    }

    pub fn elevation(&self, x: i32, y: i32) -> f64 {
        self.tile(x, y).map(|t| t.elevation).unwrap_or(0.0)
    }

    pub fn unit_cfg(&self, k: UnitKind) -> UnitCfg {
        match k {
            UnitKind::Worker => self.worker_cfg,
            UnitKind::Snowballer => self.snowballer_cfg,
        }
    }

    // -- the map ------------------------------------------------------------

    /// Load maps/<name>.zip.  Plugins are only started on a server (or in
    /// single player); clients get their state from the server.
    pub fn load(name: &str, role: Role, net: Option<Net>, view: View, chat_font: Font, stat_font: Font) -> Result<World, String> {
        let z = Zip::open(&settings::map_path(name))?;
        let config = Ini::parse(&String::from_utf8_lossy(&z.read("settings.ini")?));
        let get = |k: &str| config.get("map", k).map(|s| s.to_string());
        let img = |k: &str| -> Result<Option<Image>, String> {
            match get(k) {
                Some(f) => Ok(Some(Image::decode(&z.read(&f)?).map_err(|e| format!("{}: {}", f, e))?)),
                None => Ok(None),
            }
        };
        let simage = img("resources")?.ok_or("the map has no resources image")?;
        let rimage = img("regions")?.ok_or("the map has no regions image")?;
        let timage = img("terrain")?;
        let land = img("land")?;
        let size = (rimage.w as i32, rimage.h as i32);

        let mut w = World {
            map_name: name.to_string(),
            config: config.clone(),
            size,
            tiles: Vec::new(),
            regions: Vec::new(),
            units: Vec::new(),
            buildings: Vec::new(),
            resources: Vec::new(),
            dmos: Vec::new(),
            unit_nodes: HashMap::new(),
            players: BTreeMap::new(),
            me: None,
            started: false,
            role,
            net,
            snowballs: Vec::new(),
            particles: Vec::new(),
            selected: BTreeSet::new(),
            select_box_start: None,
            select_box_end: None,
            draw_minimap: true,
            minimap_drag: false,
            show_fps: false,
            view,
            messages: Vec::new(),
            chat: Chat::default(),
            groups: Default::default(),
            imprints: Imprints {
                snowball: ImprintSet::new(gfx::texture_sized("data/snowballimprent.png", 8), 2.0),
                snowball_ice: ImprintSet::new(gfx::texture_sized("data/snowball_ice_imprent.png", 8), 2.0),
                foot: ImprintSet::new(gfx::texture_sized("data/footprint.png", 8), 4.0),
                moves: ImprintSet::new(gfx::texture_sized("data/marker.png", 32), 0.3),
                run_moves: ImprintSet::new(gfx::texture_sized("data/marker_run.png", 32), 0.3),
                gather_moves: ImprintSet::new(gfx::texture_sized("data/marker_gather.png", 32), 0.3),
            },
            flakes: Snowflakes::new(),
            plugins: Plugins::default(),
            ai_cfg: AiCfg::default(),
            worker_cfg: UnitCfg::default(),
            snowballer_cfg: UnitCfg { max_warmth: 10, ..Default::default() },
            footprints: settings::get_option("footprints") != "0",
            frozen_flags: settings::get_option("flags") != "0",
            rng: Rng::from_time(),
            tex: Textures::load(),
            chat_font,
            stat_font,
            draw_buffer: Vec::new(),
            spectating: false,
            inspected: None,
            last_order: None,
            powerup_drop_at: None,
            last_squad_tap: None,
            alliances: BTreeSet::new(),
            offers: Vec::new(),
            diplomacy_open: false,
            break_confirm: None,
            powerup_dropped_at: None,
            holding_mouse: false,
            walls: Vec::new(),
            towers: Vec::new(),
            tower_tick_at: 0,
            halls: Vec::new(),
            hall_tick_at: 0,
            selected_hall: None,
            hall_news: Vec::new(),
            wall_version: 0,
            stats: BTreeMap::new(),
            watch: Default::default(),
            started_at: 0,
            match_ms: None,
            wall_mode: None,
            wall_drag: None,
        };

        // regions and terrain (regions in the order the Python version made
        // them: column by column)
        let mut region_of: HashMap<[u8; 3], usize> = HashMap::new();
        let mut tiles: Vec<Option<Tile>> = (0..size.0 * size.1).map(|_| None).collect();
        for x in 0..size.0 {
            for y in 0..size.1 {
                let p = rimage.get(x as usize, y as usize);
                let rn = [p[0], p[1], p[2]];
                let ri = *region_of.entry(rn).or_insert_with(|| {
                    w.regions.push(Region { player: None, tiles: Vec::new(), igloo: None });
                    w.regions.len() - 1
                });
                let mut kind = TileKind::Snow;
                if let Some(l) = &land {
                    if (x as usize) < l.w && (y as usize) < l.h && l.get(x as usize, y as usize) == [0, 255, 255, 255] {
                        kind = TileKind::Ice;
                    }
                }
                let mut elevation = 0.0;
                if let Some(t) = &timage {
                    if (x as usize) < t.w && (y as usize) < t.h {
                        elevation = t.get(x as usize, y as usize)[0] as f64 / 255.0 * 30.0;
                    }
                }
                let idx = (y * size.0 + x) as usize;
                w.regions[ri].tiles.push(idx);
                tiles[idx] = Some(Tile { x, y, kind, building: None, building_root: false, resource: None, region: ri, elevation, wall: None, tower: None, hall: None });
            }
        }
        w.tiles = tiles.into_iter().map(|t| t.unwrap()).collect();

        // unit settings
        for (sec, cfg) in [("snowballers", &mut w.snowballer_cfg), ("workers", &mut w.worker_cfg)] {
            for (k, v) in config.items(sec) {
                let v: i64 = v.trim().parse().unwrap_or(0);
                match k.as_str() {
                    "max_warmth" => cfg.max_warmth = v as i32,
                    "gather_time" => cfg.gather_time = v as u32,
                    "create_snowball_time" => cfg.create_snowball_time = v as u32,
                    _ => {}
                }
            }
        }

        // AI settings
        if let Some(g) = config.get("ai", "gather") {
            w.ai_cfg.gather = ResKind::from_name(g);
        }
        if let Some(g) = config.get("ai", "guard") {
            let p: Vec<i32> = g.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if p.len() == 2 {
                w.ai_cfg.guard_pos = Some((p[0], p[1]));
            }
        }
        if let Some(f) = config.get_int("ai", "gather_force") {
            w.ai_cfg.gather_force = f as i32;
        }

        // igloos (and their penguins)
        for (_, pos) in config.items("igloos") {
            let p: Vec<i32> = pos.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if p.len() != 2 {
                return Err(format!("bad igloo position '{}'", pos));
            }
            w.add_igloo(p[0], p[1])?;
        }

        // resources
        for x in 0..size.0 {
            for y in 0..size.1 {
                let ti = w.tile_index(x, y).unwrap();
                if w.tiles[ti].building.is_some() || w.tiles[ti].resource.is_some() {
                    continue;
                }
                let c = if (x as usize) < simage.w && (y as usize) < simage.h { simage.get(x as usize, y as usize) } else { [0; 4] };
                let kind = w.tiles[ti].kind;
                let r = if c == [0, 255, 0, 255] && kind == TileKind::Snow {
                    let i = w.rng.randint(0, 3) as usize;
                    Some((ResKind::Tree, 10, w.tex.trees[i], None))
                } else if c == [0, 0, 255, 255] && kind == TileKind::Ice {
                    let i = w.rng.randint(0, 2) as usize;
                    Some((ResKind::IcePinnacle, 10, w.tex.icepinnacle[i], None))
                } else if c == [0, 255, 255, 255] {
                    Some((ResKind::Fish, 7, w.tex.fish, Some(w.tex.fish_empty)))
                } else if c == [255, 0, 255, 255] {
                    Some((ResKind::Crystal, 7, w.tex.crystal, Some(w.tex.crystal_empty)))
                } else if c == ICE_COLOR {
                    Some((ResKind::Ice, 7, w.tex.ice, Some(w.tex.ice_empty)))
                } else if c == SNOW_COLOR {
                    // (the top left tile of a mound)
                    w.add_snow(x, y);
                    None
                } else if c == ICE_MOUND_COLOR {
                    w.add_mound(x, y, ResKind::IceMound);
                    None
                } else {
                    None
                };
                if let Some((kind, q, image, empty)) = r {
                    let t = &w.tiles[ti];
                    let rx = (t.x * 32) as f64;
                    let ry = (t.y * 32) as f64 - image.h as f64 + 32.0 - t.elevation * ELEV_MULT;
                    w.resources.push(Resource { tile: ti, kind, quantity: q, image, empty_image: empty, x: rx, y: ry });
                    w.tiles[ti].resource = Some(w.resources.len() - 1);
                }
            }
        }
        // (a map without snow mounds: one between each two neighbouring
        // igloos, so walls can be built; an odd igloo out shares one more
        // with its nearest neighbour)
        if !w.resources.iter().any(|r| r.kind == ResKind::Snow) {
            for (a, b) in w.snow_pairs() {
                if let Some((x, y)) = w.snow_spot_between(a, b) {
                    w.add_snow(x, y);
                }
            }
        }

        // plugins
        if w.is_server() {
            w.plugins = plugins::init(&mut w)?;
        }
        Ok(w)
    }

    /// Can a snow mound have its top left tile here?
    pub fn snow_fits(&self, x: i32, y: i32) -> bool {
        self.mound_fits(x, y, ResKind::Snow)
    }

    /// Can a mound (snow: on snow; ice: on snow or ice) have its top left
    /// tile here?
    pub fn mound_fits(&self, x: i32, y: i32, kind: ResKind) -> bool {
        for yy in 0..SNOW_SIZE {
            for xx in 0..SNOW_SIZE {
                let Some(ti) = self.tile_index(x + xx, y + yy) else { return false };
                let t = &self.tiles[ti];
                if (kind == ResKind::Snow && t.kind != TileKind::Snow) || t.building.is_some() || t.resource.is_some() {
                    return false;
                }
            }
        }
        true
    }

    /// Put a snow mound with its top left tile at (x, y) (if it fits).
    pub fn add_snow(&mut self, x: i32, y: i32) {
        self.add_mound(x, y, ResKind::Snow)
    }

    /// Put a mound (snow or ice) with its top left tile at (x, y) (if it fits).
    pub fn add_mound(&mut self, x: i32, y: i32, kind: ResKind) {
        if !self.mound_fits(x, y, kind) {
            return;
        }
        let root = self.tile_index(x, y).unwrap();
        // (the two snow mounds, mixed by place: the same in every player's game)
        let image = if kind == ResKind::IceMound { self.tex.ice_mound } else { self.tex.snow[((x * 7 + y * 3) & 1) as usize] };
        // its picture stands on the middle of its tiles, on the ground of
        // its bottom row
        let low = self.tile_index(x + SNOW_SIZE / 2, y + SNOW_SIZE - 1).map(|t| self.tiles[t].elevation).unwrap_or(0.0);
        let rx = (x * 32) as f64 + (SNOW_SIZE * 32) as f64 / 2.0 - image.w as f64 / 2.0;
        let ry = ((y + SNOW_SIZE) * 32) as f64 - image.h as f64 - low * ELEV_MULT;
        let ri = self.resources.len();
        self.resources.push(Resource { tile: root, kind, quantity: SNOW_QUANTITY, image, empty_image: None, x: rx, y: ry });
        for yy in 0..SNOW_SIZE {
            for xx in 0..SNOW_SIZE {
                let ti = self.tile_index(x + xx, y + yy).unwrap();
                self.tiles[ti].resource = Some(ri);
            }
        }
    }

    /// The igloos that share a snow mound on a map without any: every
    /// igloo paired with a neighbour (with an odd number, the one left out
    /// gets a pair of its own with its nearest neighbour),
    /// the pairs chosen so their distances (squared) add up to the least,
    /// so no two igloos far apart are left to share one.
    fn snow_pairs(&self) -> Vec<(usize, usize)> {
        let n = self.buildings.len();
        let door = |b: usize| (self.buildings[b].x as i64, self.buildings[b].y as i64);
        let cost = |a: usize, b: usize| {
            let (p, q) = (door(a), door(b));
            (p.0 - q.0).pow(2) + (p.1 - q.1).pow(2)
        };
        if n < 2 {
            return Vec::new();
        }
        if n > 16 {
            // (a lot of igloos: the nearest two first)
            let mut all: Vec<(i64, usize, usize)> = (0..n).flat_map(|a| (a + 1..n).map(move |b| (a, b))).map(|(a, b)| (cost(a, b), a, b)).collect();
            all.sort();
            let mut used = vec![false; n];
            let mut pairs = Vec::new();
            for (_, a, b) in all {
                if !used[a] && !used[b] {
                    used[a] = true;
                    used[b] = true;
                    pairs.push((a, b));
                }
            }
            Self::odd_one_out(&mut pairs, n, &cost);
            return pairs;
        }
        // the best pairing of the igloos not in `mask` (`skip`: one may
        // still be left out), by their lowest number first
        fn best(mask: usize, skip: bool, n: usize, cost: &dyn Fn(usize, usize) -> i64, memo: &mut std::collections::HashMap<(usize, bool), (i64, Vec<(usize, usize)>)>) -> (i64, Vec<(usize, usize)>) {
            let full = (1 << n) - 1;
            if mask == full {
                return (0, Vec::new());
            }
            if let Some(r) = memo.get(&(mask, skip)) {
                return r.clone();
            }
            let i = (0..n).find(|&i| mask & (1 << i) == 0).unwrap();
            let mut out: Option<(i64, Vec<(usize, usize)>)> = None;
            if skip {
                out = Some(best(mask | (1 << i), false, n, cost, memo));
            }
            for j in i + 1..n {
                if mask & (1 << j) == 0 {
                    let (c, mut p) = best(mask | (1 << i) | (1 << j), skip, n, cost, memo);
                    let c = c + cost(i, j);
                    if out.as_ref().is_none_or(|o| c < o.0) {
                        p.insert(0, (i, j));
                        out = Some((c, p));
                    }
                }
            }
            let r = out.unwrap_or((i64::MAX / 4, Vec::new()));
            memo.insert((mask, skip), r.clone());
            r
        }
        let mut pairs = best(0, n % 2 == 1, n, &cost, &mut std::collections::HashMap::new()).1;
        Self::odd_one_out(&mut pairs, n, &cost);
        pairs
    }

    /// With an odd number of igloos, the one left out shares a mound with
    /// its nearest neighbour too.
    fn odd_one_out(pairs: &mut Vec<(usize, usize)>, n: usize, cost: &dyn Fn(usize, usize) -> i64) {
        let Some(k) = (0..n).find(|&k| !pairs.iter().any(|&(a, b)| a == k || b == k)) else { return };
        if let Some(j) = (0..n).filter(|&j| j != k).min_by_key(|&j| cost(k, j)) {
            pairs.push((k.min(j), k.max(j)));
        }
    }

    /// Where the snow mound two igloos share goes: on snow about halfway
    /// between their doors, as near the same way from both as the ground
    /// allows (the top left tile).
    fn snow_spot_between(&self, a: usize, b: usize) -> Option<(i32, i32)> {
        let (pa, pb) = ((self.buildings[a].x, self.buildings[a].y), (self.buildings[b].x, self.buildings[b].y));
        let mid = ((pa.0 + pb.0) as f64 / 2.0, (pa.1 + pb.1) as f64 / 2.0);
        let d = |p: (i32, i32), q: (f64, f64)| ((p.0 as f64 - q.0).powi(2) + (p.1 as f64 - q.1).powi(2)).sqrt();
        let r = (d(pa, (pb.0 as f64, pb.1 as f64)) / 2.0).max(12.0) as i32;
        let (mx, my) = (mid.0.round() as i32, mid.1.round() as i32);
        let mut best: Option<(f64, (i32, i32))> = None;
        for y in (my - r)..=(my + r) {
            for x in (mx - r)..=(mx + r) {
                let c = (x + SNOW_SIZE / 2, y + SNOW_SIZE / 2);
                let (da, db) = (d(c, (pa.0 as f64, pa.1 as f64)), d(c, (pb.0 as f64, pb.1 as f64)));
                // (the same way from both counts most, then near the middle)
                let score = (da - db).abs() * 3.0 + d(c, mid);
                if best.is_some_and(|(s, _)| s <= score) || !self.snow_fits(x, y) {
                    continue;
                }
                // (clear round it, so penguins can get to it and past it,
                // and off every igloo door)
                let clear = (x - 1..x + SNOW_SIZE + 1).all(|xx| (y - 1..y + SNOW_SIZE + 1).all(|yy| self.tile(xx, yy).is_some_and(|t| t.building.is_none() && t.resource.is_none())));
                let off_doors = !self.buildings.iter().any(|o| (o.x - c.0).abs().max((o.y - c.1).abs()) < 5);
                if clear && off_doors {
                    best = Some((score, (x, y)));
                }
            }
        }
        best.map(|b| b.1)
    }

    fn add_igloo(&mut self, x: i32, y: i32) -> Result<(), String> {
        let root = self.tile_index(x, y).ok_or(format!("igloo at {},{} is outside the map", x, y))?;
        let region = self.tiles[root].region;
        if self.regions[region].igloo.is_some() {
            return Err("You can only have 1 igloo per region!".into());
        }
        let mut tiles = Vec::new();
        for xx in 0..IGLOO_SIZE {
            for yy in 0..IGLOO_SIZE {
                let ti = self.tile_index(x + xx, y + yy).ok_or("igloo outside the map")?;
                let t = &self.tiles[ti];
                if t.building.is_none() && t.kind == TileKind::Snow && t.resource.is_none() {
                    tiles.push(ti);
                } else {
                    return Err(format!("building already there! ({},{})", x, y));
                }
            }
        }
        let bi = self.buildings.len();
        self.buildings.push(Building {
            x,
            y,
            tile: root,
            region,
            construction: 100,
            storage: [0, 0, 0, 0],
            units: BTreeSet::new(),
            units_in_building: BTreeSet::new(),
            player: None,
            jeopardy: false,
            player_taking_over: None,
            siege_ms: 0,
            siege_at: 0,
            siege_rising: false,
            siege_counts: Vec::new(),
            entered_at: BTreeMap::new(),
            smoke: vec![(SMOKE_START, 40)],
            smoke_counter: self.now(),
            start_units: Vec::new(),
            loadout: None,
        });
        self.regions[region].igloo = Some(bi);
        self.tiles[root].building_root = true;
        for ti in tiles {
            self.tiles[ti].building = Some(bi);
        }
        let workers = self.config.get_int("igloo_settings", "workers").unwrap_or(0);
        let snowballers = self.config.get_int("igloo_settings", "snowballers").unwrap_or(0);
        for _ in 0..workers {
            self.new_unit(UnitKind::Worker, (x + 1, y + 1), bi);
        }
        for _ in 0..snowballers {
            self.new_unit(UnitKind::Snowballer, (x + 1, y + 1), bi);
        }
        self.buildings[bi].start_units = ((self.units.len() - (workers + snowballers).max(0) as usize)..self.units.len()).collect();
        Ok(())
    }

    /// Give an igloo's starting penguins the chosen mix: the last
    /// `snowballers` of them become snowballers, the others workers (so the
    /// map's own mix changes nothing).  Every computer in an online game applies
    /// the same loadouts to the same penguins.
    pub fn apply_loadout(&mut self, b: usize, snowballers: u16) {
        let Some(bld) = self.buildings.get_mut(b) else { return };
        let n = (snowballers as usize).min(bld.start_units.len());
        bld.loadout = Some(n as u16);
        let start = bld.start_units.clone();
        let first_snowballer = start.len() - n;
        for (i, &u) in start.iter().enumerate() {
            let kind = if i >= first_snowballer { UnitKind::Snowballer } else { UnitKind::Worker };
            self.set_unit_kind(u, kind);
        }
    }

    /// Turn a penguin (in its igloo) into another kind.
    pub fn set_unit_kind(&mut self, u: usize, kind: UnitKind) {
        if u >= self.units.len() || self.units[u].kind == kind {
            return;
        }
        let cfg = self.unit_cfg(kind);
        let unit = &mut self.units[u];
        unit.kind = kind;
        unit.max_warmth = cfg.max_warmth;
        unit.warmth = cfg.max_warmth;
        unit.holding = None;
        unit.snowballs = if kind == UnitKind::Snowballer { 1 } else { 0 };
        unit.going_for = if kind == UnitKind::Worker { Some(ResKind::Fish) } else { None };
        unit.target_resource = None;
        unit.gathering_from = None;
        unit.build_wall = None;
        unit.wall_spot = None;
        unit.wall_target = None;
        unit.hunt = None;
    }

    fn new_unit(&mut self, kind: UnitKind, pos: (i32, i32), igloo: usize) {
        let id = self.units.len();
        let cfg = self.unit_cfg(kind);
        let e = self.elevation(pos.0, pos.1);
        let (px, py) = ((pos.0 * 32) as f64, (pos.1 * 32) as f64 - e * ELEV_MULT);
        let frame = self.rng.randint(0, 9);
        self.units.push(Unit {
            id,
            kind,
            x: pos.0,
            y: pos.1,
            draw_x: 0.0,
            draw_y: 0.0,
            gather_shift: (0.0, 0.0),
            gather_vel: (0.0, 0.0),
            drawn_feet: None,
            drawn_gathering: false,
            cold_job: None,
            formation: false,
            current_frame: frame,
            anim_time: 0.0,
            group: None,
            selected: false,
            warmth: cfg.max_warmth,
            max_warmth: cfg.max_warmth,
            prv_node: None,
            igloo,
            target_pos: None,
            stray_range: 5,
            gtb: Some(igloo),
            state: State::InBuilding,
            holding: None,
            targeted_unit: None,
            hunt: None,
            moving: false,
            direction: (0, -1),
            target_resource: None,
            last_tiles: Vec::new(),
            counter: 0,
            fail_time: 0,
            run_mode: false,
            emblems: Vec::new(),
            sx: crate::effects::Lerp::fixed(px),
            sy: crate::effects::Lerp::fixed(py),
            snowballs: if kind == UnitKind::Snowballer { 1 } else { 0 },
            going_for: if kind == UnitKind::Worker { Some(ResKind::Fish) } else { None },
            gathering_from: None,
            player: None,
            frozen_since: None,
            next_position: None,
            next_snowball: None,
            last_state_sent: State::InBuilding,
            switch_pending: false,
            switch_done_at: None,
            drawn_warmth: cfg.max_warmth,
            hit_at: None,
            last_combat: 0,
            last_regen: 0,
            rest_until: 0,
            build_wall: None,
            tower: None,
            go_tower: None,
            build_tower: None,
            build_hall: None,
            trip: None,
            in_hall: None,
            in_hall_until: 0,
            lesson: None,
            tower_since: 0,
            tower_leaving: false,
            tower_leave_at: None,
            deck: Default::default(),
            wall_spot: None,
            wall_spot_version: 0,
            wall_target: None,
            path: Vec::new(),
            path_goal: None,
            path_version: 0,
            path_blocked: false,
        });
        self.buildings[igloo].units.insert(id);
        self.buildings[igloo].units_in_building.insert(id);
    }

    /// A new penguin out in the open at `pos`, at home in `igloo` (a
    /// training camp's snowballer; a player's game makes the ones the host
    /// tells it about).  Its index.
    pub fn spawn_unit(&mut self, kind: UnitKind, pos: (i32, i32), igloo: usize) -> usize {
        self.new_unit(kind, pos, igloo);
        let ui = self.units.len() - 1;
        self.buildings[igloo].units_in_building.remove(&ui);
        let owner = self.buildings[igloo].player;
        let u = &mut self.units[ui];
        u.state = State::Stray;
        u.last_state_sent = State::Stray;
        u.set_go_to_building(None);
        u.player = owner;
        u.direction = (0, 1);
        crate::unit::update_node(self, ui);
        ui
    }

    // -- network --------------------------------------------------------------

    /// Send to everybody (server) / to the server (client); nothing in
    /// single player.
    pub fn send(&mut self, m: Msg) {
        if let Some(n) = self.net.as_mut() {
            n.send(&m);
        }
    }

    pub fn send_to(&mut self, m: Msg, to: &[ConnId], exclude: &[ConnId]) {
        if let Some(Net::Server(s)) = self.net.as_mut() {
            s.send(&m, Some(to), exclude);
        }
    }

    pub fn send_except(&mut self, m: Msg, exclude: &[ConnId]) {
        if let Some(Net::Server(s)) = self.net.as_mut() {
            s.send(&m, None, exclude);
        }
    }

    // -- setters that also tell the clients ----------------------------------

    pub fn set_warmth(&mut self, ui: usize, v: i32) {
        self.units[ui].warmth = v;
        if self.role == Role::Server {
            self.send(Msg::Warmth { unit_id: ui as u16, warmth: net::clamp_i16(v as f64) });
        }
    }

    pub fn set_quantity(&mut self, ri: usize, q: i32) {
        self.resources[ri].quantity = q;
        if self.role == Role::Server {
            let t = &self.tiles[self.resources[ri].tile];
            let m = Msg::ResourceQuantity { tx: t.x as i16, ty: t.y as i16, q: net::clamp_i16(q as f64) };
            self.send(m);
        }
    }

    /// The owner of an igloo changes (its penguins change sides too).
    pub fn set_building_player(&mut self, bi: usize, p: Option<Pid>) {
        let Some(p) = p else { return };
        if self.buildings[bi].player == Some(p) {
            return;
        }
        if self.buildings[bi].player.is_some() {
            crate::stats::add(self, Some(p), |s| s.igloos += 1);
        }
        self.buildings[bi].player = Some(p);
        let units: Vec<usize> = self.buildings[bi].units.iter().copied().collect();
        for u in units {
            self.units[u].player = Some(p);
        }
        if self.role == Role::Server {
            self.send(Msg::BuildingOwner { building_id: bi as u16, player_id: p });
        }
    }

    /// Tell the players how an igloo's invasion stands.
    pub fn send_siege(&mut self, bi: usize) {
        if self.role == Role::Server {
            let m = siege_msg(bi, &self.buildings[bi], self.now());
            self.send(m);
        }
    }

    pub fn storage_changed(&mut self, bi: usize) {
        if self.role == Role::Server {
            let s = self.buildings[bi].storage;
            self.send(Msg::BuildingStorage { building_id: bi as u16, fish: net::clamp_i16(s[0] as f64), crystal: net::clamp_i16(s[1] as f64), snow: net::clamp_i16(s[2] as f64), ice: net::clamp_i16(s[3] as f64) });
        }
    }

    pub fn add_storage(&mut self, bi: usize, kind: ResKind, n: i32) {
        self.buildings[bi].storage[kind.storage_index()] += n;
        self.storage_changed(bi);
    }

    pub fn num_storage(&self, bi: usize, kind: ResKind) -> i32 {
        self.buildings[bi].storage[kind.storage_index()]
    }

    pub fn set_dmo_hidden(&mut self, di: usize, h: bool) {
        if self.dmos[di].hidden != h {
            self.dmos[di].hidden = h;
            if self.role == Role::Server {
                self.send(Msg::DmoHidden { dmo_id: di as u16, hidden: h as u8 });
            }
        }
    }

    pub fn set_victory(&mut self, pid: Pid, v: Option<bool>) {
        let Some(p) = self.players.get_mut(&pid) else { return };
        if p.victory != v {
            p.victory = v;
            // (the totals go out before the winner, for the after-match
            // screen)
            if self.role == Role::Server && v == Some(true) {
                crate::stats::broadcast(self);
            }
            if self.role == Role::Server {
                self.send(Msg::PlayerVictory { player_id: pid, victory: v });
            }
        }
    }

    pub fn add_emblem(&mut self, ui: usize, e: Emblem) {
        if self.role == Role::Server {
            let m = Msg::UnitAddEmblem {
                unit_id: ui as u16,
                image_name: e.image_name.clone(),
                animate: e.animate,
                offset: (e.offset.0 as i16, e.offset.1 as i16),
            };
            self.send(m);
        }
        if !self.units[ui].emblems.iter().any(|x| x.image_name == e.image_name) {
            self.units[ui].emblems.push(e);
        }
    }

    pub fn remove_emblem(&mut self, ui: usize, image_name: &str) {
        if self.units[ui].emblems.iter().any(|x| x.image_name == image_name) {
            if self.role == Role::Server {
                self.send(Msg::UnitRemoveEmblem { unit_id: ui as u16 });
            }
            self.units[ui].emblems.retain(|x| x.image_name != image_name);
        }
    }

    /// A region changes hands (with its igloo and resources).
    pub fn set_region_player(&mut self, ri: usize, p: Option<Pid>) {
        let old = self.regions[ri].player;
        self.regions[ri].player = p;
        plugins::fire(self, Event::RegionTakeover(ri, old));
        let tiles = self.regions[ri].tiles.clone();
        for ti in tiles {
            if let Some(res) = self.tiles[ti].resource {
                if let Some(o) = old {
                    if let Some(op) = self.players.get_mut(&o) {
                        op.open_resources.remove(&res);
                    }
                }
                if let Some(np) = p.and_then(|p| self.players.get_mut(&p)) {
                    np.open_resources.insert(res);
                }
            }
            let t = &self.tiles[ti];
            if t.building_root {
                if let Some(b) = t.building {
                    self.set_building_player(b, p);
                }
            }
        }
        let ais: Vec<Pid> = self.players.values().filter(|pl| pl.kind == PlayerKind::Ai).map(|pl| pl.id).collect();
        for a in ais {
            crate::ai::setup(self, a);
        }
    }

    pub fn is_alive(&self, pid: Pid) -> bool {
        self.regions.iter().any(|r| r.player == Some(pid))
    }

    pub fn glcolor(&self, pid: Option<Pid>) -> [f32; 3] {
        pid.and_then(|p| self.players.get(&p)).map(|p| p.glcolor).unwrap_or([1.0; 3])
    }

    pub fn me_color(&self) -> [f32; 3] {
        self.glcolor(self.me)
    }

    pub fn igloo_player(&self, ui: usize) -> Option<Pid> {
        self.buildings[self.units[ui].igloo].player
    }

    pub fn player_name(&self, pid: Pid) -> String {
        self.players.get(&pid).map(|p| p.name.clone()).unwrap_or_default()
    }

    // -- chat ----------------------------------------------------------------

    /// A message only shown on this computer.
    pub fn notice(&mut self, msg: &str) {
        if self.me.is_some() {
            let now = self.now();
            crate::chat::push(&mut self.messages, Message::notice(now, msg));
        }
    }

    /// A notice whose Ctrl+C copies `copy` ("" = not copyable).
    pub fn notice_copy(&mut self, msg: &str, copy: &str) {
        self.notice(msg);
        if self.me.is_some() {
            if let Some(m) = self.messages.last_mut() {
                m.copy = copy.to_string();
            }
        }
    }

    /// Show a chat message here.
    pub fn display_chat(&mut self, msg: &str, from: Pid, to: Option<Pid>) {
        use crate::chat::Kind;
        let now = self.now();
        let fc = self.glcolor(Some(from));
        let from_name = self.player_name(from);
        match to {
            Some(to) => {
                let to_name = self.player_name(to);
                if Some(from) == self.me {
                    let tc = self.glcolor(Some(to));
                    crate::chat::push(&mut self.messages, Message::chat(now, Kind::WhisperTo, &to_name, msg, tc));
                }
                if Some(to) == self.me {
                    crate::chat::push(&mut self.messages, Message::chat(now, Kind::WhisperFrom, &from_name, msg, fc));
                    self.chat.last_received_from = from_name.clone();
                }
                let to_ai = self.players.get(&to).map(|p| p.kind == PlayerKind::Ai).unwrap_or(false);
                let from_human = self.players.get(&from).map(|p| p.kind == PlayerKind::Human).unwrap_or(false);
                if to_ai && from_human {
                    let reply = crate::ai::reply(self, to, msg, &from_name);
                    if let Some(p) = self.players.get_mut(&to) {
                        if !p.ai.send_msgs.contains(&reply) {
                            p.ai.send_msgs.push(reply);
                        }
                    }
                }
            }
            None => crate::chat::push(&mut self.messages, Message::chat(now, Kind::Say, &from_name, msg, fc)),
        }
    }

    /// Show a chat message and send it on.
    pub fn send_chat(&mut self, msg: &str, from: Pid, to: Option<Pid>) {
        self.display_chat(msg, from, to);
        let m = Msg::ChatMessage { msg: msg.to_string(), from_id: from, to_id: to.unwrap_or(0xffff) };
        if self.is_server() {
            match to {
                Some(t) => {
                    if let Some(c) = self.players.get(&t).and_then(|p| p.connection) {
                        self.send_to(m, &[c], &[]);
                    }
                }
                None => {
                    let ex: Vec<ConnId> = self.players.get(&from).and_then(|p| p.connection).into_iter().collect();
                    self.send_except(m, &ex);
                }
            }
        } else {
            self.send(m);
        }
    }

    /// The other players' names (for completing them in the chat).
    pub fn other_names(&self) -> Vec<String> {
        self.players.values().filter(|p| Some(p.id) != self.me).map(|p| p.name.clone()).collect()
    }

    /// A player types a line: "/say text", ">name text" or just text.
    pub fn player_send_msg(&mut self, pid: Pid, msg: &str) {
        if msg.is_empty() {
            return;
        }
        let (cmd, text) = if msg.starts_with('/') || msg.starts_with('>') {
            let mut parts = msg.split_whitespace();
            let cmd = parts.next().unwrap_or("").to_string();
            (cmd, parts.collect::<Vec<_>>().join(" "))
        } else {
            ("/say".to_string(), msg.to_string())
        };
        if cmd == "/say" {
            self.send_chat(&text, pid, None);
        } else if let Some(name) = cmd.strip_prefix('>') {
            let to = self.players.values().find(|p| p.name == name).map(|p| p.id);
            if let Some(to) = to {
                self.send_chat(&text, pid, Some(to));
            }
        }
    }

    /// Map tile under a point of the screen (taking elevation into account).
    pub fn canvas_to_map(&self, x: f64, y: f64) -> (i32, i32) {
        let mx = self.view.x + x;
        let my = self.view.y + y;
        let tx = ((mx / 32.0).floor() as i32).clamp(0, self.size.0 - 1);
        let ty = ((my / 32.0).floor() as i32).clamp(0, self.size.1 - 1);
        let mut m = (tx, ty);
        for i in 1..4 {
            if let Some(t) = self.tile(tx, ty + i) {
                let py = (t.y * 32) as f64 - t.elevation * ELEV_MULT;
                if my > py {
                    m = (t.x, t.y);
                }
            }
        }
        m
    }

    /// Units around a tile (the 3x3 nodes of 7x7 tiles around it).
    /// The penguins in the nodes that cover `r` tiles around (x, y).
    pub fn units_within(&self, x: i32, y: i32, r: i32) -> Vec<usize> {
        let (nx0, nx1) = ((x - r).div_euclid(UNIT_NODE), (x + r).div_euclid(UNIT_NODE));
        let (ny0, ny1) = ((y - r).div_euclid(UNIT_NODE), (y + r).div_euclid(UNIT_NODE));
        let mut out = Vec::new();
        for ny in ny0..=ny1 {
            for nx in nx0..=nx1 {
                if let Some(n) = self.unit_nodes.get(&(nx, ny)) {
                    out.extend(n.iter().copied());
                }
            }
        }
        out
    }

    pub fn units_around(&self, x: i32, y: i32) -> Vec<usize> {
        let nx = x.div_euclid(UNIT_NODE);
        let ny = y.div_euclid(UNIT_NODE);
        let mut out = Vec::new();
        for (dx, dy) in [(0, 0), (-1, 0), (1, 0), (0, 1), (-1, 1), (1, 1), (0, -1), (-1, -1), (1, -1)] {
            if let Some(n) = self.unit_nodes.get(&(nx + dx, ny + dy)) {
                out.extend(n.iter().copied());
            }
        }
        out
    }

    pub fn shutdown_net(&mut self, reason: &str) {
        if let Some(mut n) = self.net.take() {
            n.shutdown(reason);
        }
    }
}
