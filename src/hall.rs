//! Halls: the school and the training camp.  Workers put one up (fish and
//! snow, then `BUILD_MS` of work) like a tower; while it goes up it shows
//! its construction picture, then the finished one.  Finished, a school
//! sells snowballers power-ups (`school`) and a training camp trains new
//! snowballers (`camp`).  Click one of yours: its panel takes the command
//! bar's place (`hud`), with what it is doing over it on the map.
//!
//! A hall goes with the igloo nearest to it (`closest_igloo`): whoever takes
//! that igloo takes the hall too (`igloo_taken`), finished or not.
//!
//! A hall stands on SIZE x SIZE tiles, like an igloo (the same camera and
//! picture size); its top row can be walked on (behind it, like an
//! igloo's), the rest can't.  Penguins go in and come out by its back door,
//! like an igloo's: its top left tile (`door`).

use crate::net::Msg;
use crate::plugins::PowerKind;
use crate::world::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HallKind {
    School,
    TrainingCamp,
}

impl HallKind {
    pub fn name(self) -> &'static str {
        match self {
            HallKind::School => "School",
            HallKind::TrainingCamp => "Training camp",
        }
    }

    /// (in messages)
    fn id(self) -> u8 {
        match self {
            HallKind::School => 0,
            HallKind::TrainingCamp => 1,
        }
    }

    fn from_id(s: &str) -> Option<HallKind> {
        match s {
            "0" => Some(HallKind::School),
            "1" => Some(HallKind::TrainingCamp),
            _ => None,
        }
    }

    /// What it costs, paid when it is placed: a school 10 fish, 20 snow and
    /// 10 ice; a training camp 30 snow and 10 ice.
    pub fn cost(self) -> &'static [(ResKind, i32)] {
        match self {
            HallKind::School => &[(ResKind::Fish, 10), (ResKind::Snow, 20), (ResKind::Ice, 10)],
            HallKind::TrainingCamp => &[(ResKind::Snow, 30), (ResKind::Ice, 10)],
        }
    }

    /// The middle of what its picture shows (finished or going up), in the
    /// picture (measured on the pictures: their opaque part's box).
    pub fn centre(self, built: bool) -> (f64, f64) {
        match (self, built) {
            (HallKind::School, true) => (69.0, 71.0),
            (HallKind::School, false) => (65.5, 76.0),
            (HallKind::TrainingCamp, true) => (69.5, 74.5),
            (HallKind::TrainingCamp, false) => (67.5, 69.5),
        }
    }

    pub fn tex(self, w: &World, built: bool) -> crate::gfx::Tex {
        match (self, built) {
            (HallKind::School, true) => w.tex.school,
            (HallKind::School, false) => w.tex.school_build,
            (HallKind::TrainingCamp, true) => w.tex.training_camp,
            (HallKind::TrainingCamp, false) => w.tex.training_camp_build,
        }
    }
}

/// It stands on SIZE x SIZE tiles (`x`, `y` is the top left one).
pub const SIZE: i32 = IGLOO_SIZE;
/// The work it takes: one worker this long, two half as long and so on.
pub const BUILD_MS: u32 = 90_000;

/// (host) the building's progress is sent this often
const SYNC_MS: u32 = 500;
/// Its picture (old pixels, drawn from its top left tile like an igloo's).
const PIC: f64 = 128.0;

pub struct Hall {
    pub kind: HallKind,
    pub x: i32,
    pub y: i32,
    pub owner: Option<Pid>,
    /// work done (ms); finished at BUILD_MS
    pub work: u32,
    pub alive: bool,
    /// (training camp) snowballers paid for and still to come, the first
    /// one in training; how far that one is (ms of `camp::TRAIN_MS`)
    pub queue: u32,
    pub train_ms: u32,
    /// (training camp) Repeat: another one whenever the queue runs out;
    /// `waiting`: on, but the fish isn't there
    pub repeat: bool,
    pub waiting: bool,
    /// (training camp) where the new ones go (None: they wait by it)
    pub rally: Option<(i32, i32)>,
    /// (training camp) the power-up the new ones fetch from a school first
    pub recruit: Option<PowerKind>,
    /// (a player's game) when the host last told about it (its training
    /// bar goes on from there)
    pub heard_at: u32,
    dirty: bool,
    urgent: bool,
    sent_at: u32,
}

impl Hall {
    fn new(kind: HallKind, x: i32, y: i32, owner: Option<Pid>) -> Hall {
        Hall { kind, x, y, owner, work: 0, alive: true, queue: 0, train_ms: 0, repeat: false, waiting: false, rally: None, recruit: None, heard_at: 0, dirty: true, urgent: true, sent_at: 0 }
    }

    pub fn built(&self) -> bool {
        self.work >= BUILD_MS
    }

    pub fn tiles(&self) -> Vec<(i32, i32)> {
        (0..SIZE).flat_map(|dy| (0..SIZE).map(move |dx| (self.x + dx, self.y + dy))).collect()
    }

    /// The tiles right round it, and its top row (where its builders
    /// stand), the bottom row first.
    pub fn ring(&self) -> Vec<(i32, i32)> {
        let (x0, y0, x1, y1) = (self.x - 1, self.y - 1, self.x + SIZE, self.y + SIZE);
        let mut out: Vec<(i32, i32)> = (x0..=x1).map(|x| (x, y1)).collect();
        for y in (y0 + 1..y1).rev() {
            out.push((x0, y));
            out.push((x1, y));
        }
        out.extend((self.x..self.x + SIZE).map(|x| (x, self.y)));
        out
    }

    /// Where its builders work from: right next to its solid part.
    pub fn next_to(&self, p: (i32, i32)) -> bool {
        let solid = (self.x, self.y + 1, self.x + SIZE - 1, self.y + SIZE - 1);
        let dx = (solid.0 - p.0).max(p.0 - solid.2);
        let dy = (solid.1 - p.1).max(p.1 - solid.3);
        dx.max(dy) == 1
    }

    /// (host) Tell the players about it soon (`urgent`: right away).
    pub(crate) fn touch(&mut self, urgent: bool) {
        self.dirty = true;
        self.urgent |= urgent;
    }
}

/// Its back door, like an igloo's: the top left tile, behind it.  School
/// pupils go in and come out there, and so do a training camp's new
/// snowballers.
pub fn door(h: &Hall) -> (i32, i32) {
    (h.x, h.y)
}

/// The tile in its middle (for distances).
pub fn middle(h: &Hall) -> (i32, i32) {
    (h.x + SIZE / 2, h.y + SIZE / 2)
}

/// The igloo nearest to a hall with its top left tile at (x, y) (the one
/// it goes with; the first one on a tie).
pub fn closest_igloo_to(w: &World, x: i32, y: i32) -> Option<usize> {
    let m = (x + SIZE / 2, y + SIZE / 2);
    (0..w.buildings.len()).min_by_key(|&b| {
        let c = (w.buildings[b].x + IGLOO_SIZE / 2, w.buildings[b].y + IGLOO_SIZE / 2);
        ((c.0 - m.0).pow(2) + (c.1 - m.1).pow(2), b)
    })
}

/// The igloo hall `hi` goes with: whoever takes it takes the hall.
pub fn closest_igloo(w: &World, hi: usize) -> Option<usize> {
    closest_igloo_to(w, w.halls[hi].x, w.halls[hi].y)
}

/// (host) Igloo `bi` was taken by `by`: the schools and training camps it
/// is the nearest igloo of go with it, finished or not.  What a camp was
/// training is called off (its old owner gets the fish back, if they have
/// an igloo left) and its settings start afresh; the old owner's pupils
/// and builders give up (see `school::trouble`, `unit_step`).
pub fn igloo_taken(w: &mut World, bi: usize, by: Pid) {
    for hi in 0..w.halls.len() {
        if !w.halls[hi].alive || w.halls[hi].owner == Some(by) || closest_igloo(w, hi) != Some(bi) {
            continue;
        }
        let old = w.halls[hi].owner;
        let queued = w.halls[hi].queue as i32;
        if let (Some(o), true) = (old, queued > 0) {
            crate::camp::refund(w, o, hi, queued * crate::camp::TRAIN_FISH);
        }
        let h = &mut w.halls[hi];
        h.owner = Some(by);
        h.queue = 0;
        h.train_ms = 0;
        h.repeat = false;
        h.waiting = false;
        h.rally = None;
        h.recruit = None;
        h.touch(true);
        if w.selected_hall == Some(hi) && w.me != Some(by) {
            w.selected_hall = None;
        }
        let what = w.halls[hi].kind.name().to_lowercase();
        let taker = w.player_name(by);
        if let Some(o) = old {
            let lost = if queued > 0 { format!(" ({} in training called off: {} fish back)", queued, queued * crate::camp::TRAIN_FISH) } else { String::new() };
            crate::school::note(w, o, &format!("{} took your {} with the igloo by it{}", taker, what, lost));
            let loser = w.player_name(o);
            crate::school::note(w, by, &format!("You took {}'s {} with the igloo by it", loser, what));
        } else {
            crate::school::note(w, by, &format!("You took a {} with the igloo by it", what));
        }
    }
}

/// The training camp's progress on its first snowballer, 0..1 (a player's
/// game goes on from what the host last said).
pub fn train_progress(w: &World, h: &Hall) -> f64 {
    let mut ms = h.train_ms;
    if !w.is_server() && h.queue > 0 && h.owner.is_some() {
        ms = ms.saturating_add(w.now().wrapping_sub(h.heard_at).min(crate::camp::TRAIN_MS));
    }
    (ms as f64 / crate::camp::TRAIN_MS as f64).clamp(0.0, 1.0)
}

/// The hall whose panel shows: the one clicked on, if it is still mine.
pub fn shown(w: &World) -> Option<usize> {
    let hi = w.selected_hall?;
    (hi < w.halls.len() && w.halls[hi].alive && w.me.is_some() && w.halls[hi].owner == w.me).then_some(hi)
}

/// The pupils inside school `hi`: how many, and how far the one nearest
/// to coming out is (0..1).
pub fn in_class(w: &World, hi: usize) -> (usize, f64) {
    let now = w.now();
    let pupils: Vec<&Unit> = w.units.iter().filter(|u| u.in_hall == Some(hi)).collect();
    let left = pupils.iter().map(|u| u.in_hall_until.wrapping_sub(now) as i32).min().unwrap_or(0).max(0) as f64;
    let lesson = crate::school::LESSON_MS as f64;
    (pupils.len(), if pupils.is_empty() { 0.0 } else { (1.0 - left / lesson).clamp(0.0, 1.0) })
}

// -- queries -----------------------------------------------------------------------

/// The hall standing (or going up) on this tile.
pub fn at(w: &World, x: i32, y: i32) -> Option<usize> {
    w.tile(x, y).and_then(|t| t.hall).filter(|&i| w.halls[i].alive)
}

/// A hall stands (or goes up) on this tile, and not on its top row:
/// nobody walks onto it.
pub fn blocks(w: &World, ti: usize) -> bool {
    w.tiles[ti].hall.is_some_and(|i| w.halls[i].alive && w.halls[i].y != w.tiles[ti].y)
}

/// What a player still needs for a hall of this kind ("" if it has it
/// all).
pub fn missing(w: &World, p: Pid, kind: HallKind) -> String {
    let stock = crate::tower::stock;
    let parts: Vec<String> = kind.cost().iter().filter(|&&(k, n)| stock(w, p, k) < n).map(|&(k, n)| format!("{} {}", n - stock(w, p, k), k.name())).collect();
    parts.join(", ")
}

pub fn cost_text(kind: HallKind) -> String {
    kind.cost().iter().map(|&(k, n)| format!("{} {}", n, k.name())).collect::<Vec<_>>().join(", ")
}

/// Short, for the action button ("10f 20s 10i", like the tower's).
pub fn cost_short(kind: HallKind) -> String {
    kind.cost().iter().map(|&(k, n)| format!("{}{}", n, &k.name()[..1])).collect::<Vec<_>>().join(" ")
}

fn no_room(kind: HallKind) -> String {
    format!("A {} doesn't fit there (it needs {} x {} free tiles, away from igloos, towers and other buildings)", kind.name().to_lowercase(), SIZE, SIZE)
}

/// Can a hall go up with its top left tile here?
pub fn can_place(w: &World, x: i32, y: i32) -> bool {
    for dy in 0..SIZE {
        for dx in 0..SIZE {
            let Some(ti) = w.tile_index(x + dx, y + dy) else { return false };
            let t = &w.tiles[ti];
            if t.building.is_some() || t.resource.is_some() || t.wall.is_some_and(|i| w.walls[i].alive) || crate::tower::blocks(w, ti) || at(w, x + dx, y + dy).is_some() {
                return false;
            }
            if w.dmos.iter().any(|o| o.obstruction && o.position == (x + dx, y + dy)) {
                return false;
            }
        }
    }
    // not right against an igloo, a tower or another hall (one tile
    // between, to walk round), nor by an igloo's door
    for yy in y - 1..=y + SIZE {
        for xx in x - 1..=x + SIZE {
            if w.tile(xx, yy).is_some_and(|t| t.building.is_some() || t.tower.is_some_and(|i| w.towers[i].alive)) || at(w, xx, yy).is_some() {
                return false;
            }
        }
    }
    let clear = crate::wall::DOOR_CLEAR;
    !w.buildings.iter().any(|b| (0..SIZE).any(|dy| (0..SIZE).any(|dx| (b.x - (x + dx)).abs() <= clear && (b.y - (y + dy)).abs() <= clear)))
}

/// The top left tile of a hall placed with the mouse at map pixel `m`
/// (its middle under the mouse).
pub fn origin_at(m: (f64, f64)) -> (i32, i32) {
    (((m.0 - PIC / 2.0) / 32.0).round() as i32, ((m.1 - PIC / 2.0) / 32.0).round() as i32)
}

fn pic_xy(w: &World, h: &Hall) -> (f64, f64) {
    ((h.x * 32) as f64, (h.y * 32) as f64 - w.elevation(h.x, h.y) * ELEV_MULT)
}

/// Its picture's depth: just in front of a penguin on its bottom row.
fn depth(w: &World, h: &Hall) -> f64 {
    ((h.y + SIZE) * 32) as f64 + 0.5 - w.elevation(h.x, h.y) * ELEV_MULT
}

/// The hall whose picture is at map pixel `p` (the middle of it).
pub fn pick(w: &World, p: (f64, f64)) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (i, h) in w.halls.iter().enumerate() {
        if !h.alive {
            continue;
        }
        let (x, y) = pic_xy(w, h);
        if p.0 >= x + 12.0 && p.0 < x + PIC - 12.0 && p.1 >= y + 16.0 && p.1 < y + PIC - 4.0 {
            let d = depth(w, h);
            if best.is_none_or(|(_, bd)| d > bd) {
                best = Some((i, d));
            }
        }
    }
    best.map(|b| b.0)
}

/// A hall's foot (the middle of its solid part, in its picture).
const BASE: (f64, f64) = (64.0, 80.0);
/// Where a hall's builders stand: how far from BASE their feet are, coming
/// from each way (every 360/64 degrees; 0: right, 90: down), as close as a
/// penguin gets to the half-built hall without any of it overlapping the
/// picture (its outline's convex hull, so nobody slips into a gap).  Measured
/// by tools/sprites/measure_halls.py: rerun it after rendering the pictures
/// again.
const EDGE_SCHOOL: [f64; 64] = [62.8, 63.2, 64.0, 65.8, 68.0, 69.0, 69.2, 69.0, 68.5, 67.5, 66.5, 65.0, 63.2, 61.8, 60.5, 59.8, 59.2, 59.8, 60.5, 62.0, 64.2, 67.0, 71.0, 73.0, 72.2, 72.2, 72.0, 68.0, 65.0, 62.8, 61.2, 58.8, 56.5, 55.2, 54.5, 53.8, 54.0, 54.8, 56.0, 58.0, 58.5, 57.5, 55.2, 52.0, 49.8, 47.5, 45.2, 43.2, 42.0, 41.2, 40.5, 40.5, 40.8, 41.5, 42.8, 44.2, 46.5, 49.8, 52.0, 54.0, 56.5, 59.0, 60.8, 62.2];
const EDGE_CAMP: [f64; 64] = [68.8, 69.2, 70.2, 72.0, 73.5, 74.2, 74.5, 73.8, 72.8, 71.5, 70.2, 68.8, 67.5, 66.2, 64.5, 63.8, 63.2, 63.8, 64.2, 65.0, 65.8, 66.5, 67.2, 68.0, 68.5, 69.0, 68.8, 68.0, 66.8, 64.8, 63.2, 62.5, 62.0, 62.2, 61.8, 61.2, 60.5, 60.0, 59.8, 58.2, 56.0, 54.2, 53.2, 52.8, 52.5, 53.0, 54.0, 55.2, 57.0, 60.2, 63.8, 66.0, 68.2, 70.0, 70.0, 67.8, 66.2, 65.2, 65.0, 65.8, 66.5, 68.0, 68.5, 69.0];
/// How far a builder is drawn from its tile at most (like round a tower).
pub const BUILD_REACH: f64 = 40.0;

/// How far a hall's construction picture reaches from its foot towards
/// `angle` (radians, y down).
fn edge(kind: HallKind, angle: f64) -> f64 {
    let e = match kind {
        HallKind::School => &EDGE_SCHOOL,
        HallKind::TrainingCamp => &EDGE_CAMP,
    };
    let n = e.len();
    let f = angle.to_degrees().rem_euclid(360.0) / (360.0 / n as f64);
    let i = (f.floor() as usize) % n;
    e[i] + (e[(i + 1) % n] - e[i]) * f.fract()
}

/// A worker building a hall (packing snow, facing it): where its feet go,
/// right outside the half-built hall on the side it works from (snapped like
/// round a crystal, a wall tile or a tower, but never into its walls), and
/// the hall's foot.  By the tile it faces, so a player's game knows it too.
pub fn build_spot(w: &World, u: &Unit) -> Option<((f64, f64), (f64, f64))> {
    let hi = at(w, u.x + u.direction.0, u.y + u.direction.1)?;
    let h = &w.halls[hi];
    if h.built() {
        return None;
    }
    let (px, py) = pic_xy(w, h);
    // (from its foot to the middle of the worker's tile, in the picture)
    let (vx, vy) = (((u.x - h.x) * 32 + 16) as f64 - BASE.0, ((u.y - h.y) * 32 + 24) as f64 - BASE.1);
    let n = (vx * vx + vy * vy).sqrt().max(1e-6);
    let (dx, dy) = (vx / n, vy / n);
    let r = edge(h.kind, dy.atan2(dx));
    let feet = (BASE.0 + dx * r, BASE.1 + dy * r);
    Some(((px + feet.0, py + feet.1), (px + BASE.0, py + BASE.1)))
}

// -- orders --------------------------------------------------------------------------

/// (host) Put a hall down, paid from the owner's igloos; `ids`' workers
/// go and build it.
pub fn place(w: &mut World, kind: HallKind, owner: Option<Pid>, x: i32, y: i32, ids: &[usize]) -> Result<usize, String> {
    let Some(p) = owner else { return Err("no player".into()) };
    if !can_place(w, x, y) {
        return Err(no_room(kind));
    }
    let short = missing(w, p, kind);
    if !short.is_empty() {
        return Err(format!("Not enough for a {} ({}): {} more needed", kind.name().to_lowercase(), cost_text(kind), short));
    }
    for &(k, n) in kind.cost() {
        crate::wall::pay(w, p, k, n);
    }
    let hi = w.halls.len();
    w.halls.push(Hall::new(kind, x, y, owner));
    set_tiles(w, hi, true);
    // penguins standing on it step off
    let tiles = w.halls[hi].tiles();
    for u in 0..w.units.len() {
        let pos = (w.units[u].x, w.units[u].y);
        if pos.1 != y && tiles.contains(&pos) && w.units[u].tower.is_none() && w.units[u].state != State::InBuilding {
            if let Some(spot) = free_spot(w, hi, pos) {
                crate::tower::set_position(w, u, spot);
            }
        }
    }
    for &u in ids {
        if u < w.units.len() && w.units[u].kind == UnitKind::Worker && w.igloo_player(u) == owner && w.units[u].warmth > 0 {
            crate::unit::set_job(w, u, (x, y + 1), false, 1);
        }
    }
    Ok(hi)
}

fn set_tiles(w: &mut World, hi: usize, on: bool) {
    for (tx, ty) in w.halls[hi].tiles() {
        if let Some(i) = w.tile_index(tx, ty) {
            w.tiles[i].hall = if on { Some(hi) } else { None };
        }
    }
    w.wall_version = w.wall_version.wrapping_add(1);
}

/// Can a penguin stand here?
pub(crate) fn open(w: &World, p: (i32, i32)) -> bool {
    let Some(ti) = w.tile_index(p.0, p.1) else { return false };
    let t = &w.tiles[ti];
    !(t.resource.is_some() || t.building.is_some_and(|b| w.buildings[b].y != p.1) || crate::wall::solid(w, ti) || crate::tower::blocks(w, ti) || blocks(w, ti))
}

/// The free tile round a hall nearest `from`.
pub(crate) fn free_spot(w: &World, hi: usize, from: (i32, i32)) -> Option<(i32, i32)> {
    w.halls[hi].ring().into_iter().filter(|&p| open(w, p)).min_by_key(|p| (p.0 - from.0).pow(2) + (p.1 - from.1).pow(2))
}

/// (host) A penguin sent to a hall's tile: the owner's workers build it
/// while it goes up.  False: not a job for it.
pub fn order(w: &mut World, ui: usize, hi: usize) -> bool {
    let h = &w.halls[hi];
    if w.units[ui].kind == UnitKind::Worker && !h.built() && w.igloo_player(ui) == h.owner {
        w.units[ui].build_hall = Some(hi);
        return true;
    }
    false
}

/// (host) A worker building a hall: to it, then packing snow, facing it.
pub fn unit_step(w: &mut World, ui: usize) -> Option<Step> {
    let hi = w.units[ui].build_hall?;
    let h = &w.halls[hi];
    if w.units[ui].warmth < 5 || !h.alive || h.built() || w.igloo_player(ui) != h.owner {
        let u = &mut w.units[ui];
        u.build_hall = None;
        if u.state == State::Gathering {
            u.state = State::Stray;
        }
        return None;
    }
    let me = (w.units[ui].x, w.units[ui].y);
    if h.next_to(me) {
        let c = (h.x as f64 + SIZE as f64 / 2.0 - 0.5, h.y as f64 + SIZE as f64 / 2.0);
        let now = w.now();
        let u = &mut w.units[ui];
        if u.state != State::Gathering {
            u.state = State::Gathering;
            u.direction = (((c.0 - me.0 as f64) / 2.0).round().clamp(-1.0, 1.0) as i32, ((c.1 - me.1 as f64) / 2.0).round().clamp(-1.0, 1.0) as i32);
            if u.direction == (0, 0) {
                u.direction = (0, 1);
            }
            u.counter = now;
            u.last_tiles.clear();
        }
        return Some(Step::Wait);
    }
    if w.units[ui].state == State::Gathering {
        w.units[ui].state = State::Stray;
    }
    let p = free_spot(w, hi, me).filter(|&p| w.halls[hi].next_to(p)).unwrap_or((h.x, h.y + SIZE));
    Some(crate::unit::find_next_tile_to_pos(w, ui, p.0, p.1))
}

// -- the host's work every frame -----------------------------------------------------

/// (host) Once a frame: the building goes on (each worker at it adds its
/// time), and the players hear about the changes.
pub fn tick(w: &mut World) {
    if !w.is_server() || !w.started {
        return;
    }
    let now = w.now();
    let dt = now.wrapping_sub(w.hall_tick_at).min(1000);
    w.hall_tick_at = now;
    for hi in 0..w.halls.len() {
        if !w.halls[hi].alive {
            continue;
        }
        if !w.halls[hi].built() {
            let h = &w.halls[hi];
            let working = (0..w.units.len())
                .filter(|&u| {
                    let un = &w.units[u];
                    un.build_hall == Some(hi) && un.state == State::Gathering && un.warmth > 0 && h.next_to((un.x, un.y)) && w.igloo_player(u) == h.owner
                })
                .count() as u32;
            if working > 0 {
                let h = &mut w.halls[hi];
                h.work = (h.work + dt * working).min(BUILD_MS);
                let done = h.built();
                h.touch(done);
                if done {
                    for u in 0..w.units.len() {
                        if w.units[u].build_hall == Some(hi) {
                            w.units[u].build_hall = None;
                            if w.units[u].state == State::Gathering {
                                w.units[u].state = State::Stray;
                            }
                        }
                    }
                    if let Some(p) = w.halls[hi].owner {
                        let what = match w.halls[hi].kind {
                            HallKind::School => format!("School finished: select snowballers and press {} / {} / {} for power-ups", crate::school::key(crate::school::POWERS[0]), crate::school::key(crate::school::POWERS[1]), crate::school::key(crate::school::POWERS[2])),
                            HallKind::TrainingCamp => "Training camp finished: click it to train snowballers".to_string(),
                        };
                        crate::school::note(w, p, &what);
                    }
                }
            }
        } else if w.halls[hi].kind == HallKind::TrainingCamp {
            crate::camp::tick(w, hi, dt);
        }
        let h = &w.halls[hi];
        if h.dirty && (h.urgent || now.wrapping_sub(h.sent_at) >= SYNC_MS) {
            let h = &mut w.halls[hi];
            h.dirty = false;
            h.urgent = false;
            h.sent_at = now;
            if w.role == Role::Server {
                let m = state_message(w, hi);
                w.send(m);
            }
        }
    }
}

// -- messages ------------------------------------------------------------------------

const STATE_PREFIX: &str = "#hall ";
const PLACE_PREFIX: &str = "#hall-place ";

/// "#hall ID KIND X Y OWNER|- WORK ALIVE QUEUE TRAIN_MS REPEAT WAITING
/// RALLY_X|- RALLY_Y|- RECRUIT|-"
fn state_message(w: &World, hi: usize) -> Msg {
    let h = &w.halls[hi];
    let owner = h.owner.map(|p| p.to_string()).unwrap_or_else(|| "-".into());
    let (rx, ry) = h.rally.map(|(x, y)| (x.to_string(), y.to_string())).unwrap_or_else(|| ("-".into(), "-".into()));
    let recruit = h.recruit.map(|p| p.id().to_string()).unwrap_or_else(|| "-".into());
    Msg::Control {
        text: format!(
            "{}{} {} {} {} {} {} {} {} {} {} {} {} {} {}",
            STATE_PREFIX,
            hi,
            h.kind.id(),
            h.x,
            h.y,
            owner,
            h.work,
            h.alive as u8,
            h.queue,
            h.train_ms,
            h.repeat as u8,
            h.waiting as u8,
            rx,
            ry,
            recruit
        ),
    }
}

/// Host: every hall, for a player who just joined.
pub fn send_state_to(w: &mut World, c: crate::net::ConnId) {
    for hi in 0..w.halls.len() {
        let m = state_message(w, hi);
        w.send_to(m, &[c], &[]);
    }
}

/// Put a hall down (single player and host: right away; a player: asks
/// the host).
pub fn request_place(w: &mut World, kind: HallKind, x: i32, y: i32, ids: &[usize]) -> Result<(), String> {
    if w.is_server() {
        let me = w.me;
        return place(w, kind, me, x, y, ids).map(|_| ());
    }
    // (checked here too, for the message; the host checks again)
    if let Some(p) = w.me {
        if !can_place(w, x, y) {
            return Err(no_room(kind));
        }
        let short = missing(w, p, kind);
        if !short.is_empty() {
            return Err(format!("Not enough for a {} ({}): {} more needed", kind.name().to_lowercase(), cost_text(kind), short));
        }
    }
    let ids = ids.iter().map(|u| u.to_string()).collect::<Vec<_>>().join(",");
    let ids = if ids.is_empty() { "-".to_string() } else { ids };
    w.send(Msg::Control { text: format!("{}{} {} {} {}", PLACE_PREFIX, kind.id(), x, y, ids) });
    Ok(())
}

/// The host heard from a player (true if it was about halls).
pub fn host_message(w: &mut World, msg: &str, from: Option<Pid>) -> bool {
    let Some(rest) = msg.strip_prefix(PLACE_PREFIX) else { return false };
    let v: Vec<&str> = rest.split(' ').collect();
    if v.len() == 4 && from.is_some() {
        if let (Some(kind), Ok(x), Ok(y)) = (HallKind::from_id(v[0]), v[1].parse(), v[2].parse()) {
            let ids: Vec<usize> = v[3].split(',').filter_map(|s| s.parse().ok()).collect();
            let _ = place(w, kind, from, x, y, &ids);
        }
    }
    true
}

/// A player's game heard from the host (true if it was about halls).
pub fn client_message(w: &mut World, msg: &str) -> bool {
    let Some(rest) = msg.strip_prefix(STATE_PREFIX) else { return false };
    let v: Vec<&str> = rest.split(' ').collect();
    if v.len() < 7 {
        return true;
    }
    let num = |i: usize| v[i].parse::<i64>().ok();
    let (Some(hi), Some(kind), Some(x), Some(y)) = (num(0), HallKind::from_id(v[1]), num(2), num(3)) else { return true };
    let (hi, x, y) = (hi as usize, x as i32, y as i32);
    if hi > 4096 || w.tile_index(x, y).is_none() {
        return true;
    }
    while w.halls.len() <= hi {
        let mut h = Hall::new(HallKind::School, 0, 0, None);
        h.alive = false;
        w.halls.push(h);
    }
    let alive = v[6] == "1";
    let h = &w.halls[hi];
    let moved = (h.x, h.y) != (x, y) || h.alive != alive;
    if moved && h.alive {
        set_tiles(w, hi, false);
    }
    let now = w.now();
    let h = &mut w.halls[hi];
    h.kind = kind;
    h.x = x;
    h.y = y;
    h.owner = v[4].parse().ok();
    h.work = num(5).unwrap_or(0).clamp(0, BUILD_MS as i64) as u32;
    h.alive = alive;
    if v.len() >= 14 {
        h.queue = num(7).unwrap_or(0).clamp(0, crate::camp::MAX_QUEUE as i64) as u32;
        h.train_ms = num(8).unwrap_or(0).clamp(0, crate::camp::TRAIN_MS as i64) as u32;
        h.repeat = v[9] == "1";
        h.waiting = v[10] == "1";
        h.rally = match (v[11].parse::<i32>(), v[12].parse::<i32>()) {
            (Ok(x), Ok(y)) => Some((x, y)),
            _ => None,
        };
        h.recruit = PowerKind::from_id(v[13]);
    }
    h.heard_at = now;
    if w.selected_hall == Some(hi) && (w.halls[hi].owner != w.me || !alive) {
        w.selected_hall = None;
    }
    if moved && alive {
        set_tiles(w, hi, true);
    }
    true
}

// -- drawing -------------------------------------------------------------------------

/// The halls (into the depth-sorted draw buffer).
pub fn draw(w: &mut World, view: (f64, f64, f64, f64)) {
    let (vx, vy, vw, vh) = view;
    for hi in 0..w.halls.len() {
        let h = &w.halls[hi];
        if !h.alive {
            continue;
        }
        let (x, y) = pic_xy(w, h);
        if x + PIC < vx || x > vx + vw || y + PIC < vy || y > vy + vh {
            continue;
        }
        let tex = h.kind.tex(w, h.built());
        let key = (1, depth(w, h), -x);
        w.draw_buffer.push(Rendered { key, item: DrawItem::Tex { tex, x, y, color: [1.0; 4] } });
        // its owner's marker at its foot (like an igloo's)
        let c = w.glcolor(h.owner);
        let (mx, my) = (x + PIC - 32.0, y + PIC - 32.0);
        let mk = (1, depth(w, h) + 0.01, -mx);
        w.draw_buffer.push(Rendered { key: mk, item: DrawItem::Tex { tex: w.tex.marker, x: mx, y: my, color: [c[0], c[1], c[2], 1.0] } });
    }
}

/// A little bar over a hall (map pixels).
fn status_bar(x: f64, y: f64, frac: f64, color: [f32; 4]) {
    let bw = 56.0;
    let bx = x + PIC / 2.0 - bw / 2.0;
    crate::gfx::fill_rect(bx - 1.0, y - 1.0, bw + 2.0, 6.0, Some([0.07, 0.09, 0.16, 0.8]));
    crate::gfx::fill_rect(bx, y, bw * frac.clamp(0.0, 1.0), 4.0, Some(color));
}

/// A word over a hall, its middle at map pixel (cx, y).
fn status_text(w: &World, cx: f64, y: f64, text: &str, color: [f32; 4]) {
    let f = &w.stat_font;
    let tw = f.size_of(text).0;
    let (px, py) = (crate::gfx::world_to_screen_x(cx) - tw / 2, crate::gfx::world_to_screen_y(y));
    f.draw_screen(px + 1, py + 1, text, [0.0, 0.0, 0.0, 0.8]);
    f.draw_screen(px, py, text, color);
}

/// Corners round a selected hall's picture.
fn draw_selected(x: f64, y: f64, color: [f32; 4]) {
    let (l, t, r, b) = (x + 2.0, y + 10.0, x + PIC - 2.0, y + PIC + 2.0);
    let k = 16.0;
    let line = |a: (f64, f64), c: (f64, f64)| crate::gfx::draw_line_smooth(a.0, a.1, c.0, c.1, 2.0, color);
    for (cx, cy, dx, dy) in [(l, t, 1.0, 1.0), (r, t, -1.0, 1.0), (l, b, 1.0, -1.0), (r, b, -1.0, -1.0)] {
        line((cx, cy), (cx + dx * k, cy));
        line((cx, cy), (cx, cy + dy * k));
    }
}

/// A dashed line (map pixels).
fn dashed(from: (f64, f64), to: (f64, f64), color: [f32; 4]) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let len = (dx * dx + dy * dy).sqrt();
    if len <= 1.0 {
        return;
    }
    let (ux, uy) = (dx / len, dy / len);
    let mut d = 0.0;
    while d < len {
        let e = (d + 8.0).min(len);
        crate::gfx::draw_line_smooth(from.0 + ux * d, from.1 + uy * d, from.0 + ux * e, from.1 + uy * e, 1.5, color);
        d += 14.0;
    }
}

/// A training camp's rally point: a dashed line from its front to the
/// point, and a marker there.
fn draw_rally(w: &World, h: &Hall, color: [f32; 3]) {
    let Some((rx, ry)) = h.rally else { return };
    let to = ((rx * 32 + 16) as f64, (ry * 32 + 16) as f64 - w.elevation(rx, ry) * ELEV_MULT);
    dashed(drawn_centre(w, h.kind, h.built(), h.x, h.y), to, [color[0], color[1], color[2], 0.8]);
    w.tex.marker.draw(to.0 - 16.0, to.1 - 26.0, [color[0], color[1], color[2], 1.0], 1.0);
}

/// The middle of a hall's picture as drawn (finished or going up), on the
/// map: where its lines start.
fn drawn_centre(w: &World, kind: HallKind, built: bool, x: i32, y: i32) -> (f64, f64) {
    let c = kind.centre(built);
    ((x * 32) as f64 + c.0, (y * 32) as f64 + c.1 - w.elevation(x, y) * ELEV_MULT)
}

/// The middle of an igloo's picture as drawn, on the map.
fn igloo_centre(w: &World, bi: usize) -> (f64, f64) {
    let b = &w.buildings[bi];
    ((b.x * 32) as f64 + IGLOO_CENTRE.0, (b.y * 32) as f64 + IGLOO_CENTRE.1 - w.elevation(b.x, b.y) * ELEV_MULT)
}

/// The middle of the igloo's picture (its opaque part is about 11 to 123
/// across and 25 to 121 down).
const IGLOO_CENTRE: (f64, f64) = (67.0, 73.0);

/// The igloo a hall (its top left tile at x, y) goes with: a faint dashed
/// line from the middle of the hall to the middle of the igloo, in the
/// igloo's owner's colour.  The igloo, if there is one.
fn draw_anchor(w: &World, kind: HallKind, built: bool, x: i32, y: i32) -> Option<usize> {
    let bi = closest_igloo_to(w, x, y)?;
    let c = w.glcolor(w.buildings[bi].player);
    dashed(drawn_centre(w, kind, built, x, y), igloo_centre(w, bi), [c[0], c[1], c[2], 0.45]);
    Some(bi)
}

/// After the draw buffer: a hall's building bar; what my finished ones
/// are doing (training, pupils inside); the one clicked on and its rally
/// point; the hall being placed.
pub fn draw_labels(w: &World, view: (f64, f64, f64, f64)) {
    let (vx, vy, vw, vh) = view;
    let shown = shown(w);
    for (hi, h) in w.halls.iter().enumerate() {
        if !h.alive {
            continue;
        }
        if shown == Some(hi) {
            let c = w.glcolor(h.owner);
            draw_anchor(w, h.kind, h.built(), h.x, h.y);
            draw_rally(w, h, c);
        }
        let (x, y) = pic_xy(w, h);
        if x + PIC < vx || x > vx + vw || y + PIC < vy || y > vy + vh {
            continue;
        }
        if shown == Some(hi) {
            draw_selected(x, y, [1.0, 1.0, 1.0, 0.85]);
        }
        if !h.built() {
            status_bar(x, y + 14.0, h.work as f64 / BUILD_MS as f64, [0.95, 0.97, 1.0, 1.0]);
            continue;
        }
        if h.owner.is_none() || h.owner != w.me {
            continue;
        }
        let cx = x + PIC / 2.0;
        match h.kind {
            HallKind::TrainingCamp if h.queue > 0 => {
                status_bar(x, y + 14.0, train_progress(w, h), [1.0, 0.85, 0.35, 1.0]);
                status_text(w, cx, y - 6.0, &format!("training: {}", h.queue), [1.0, 0.92, 0.7, 1.0]);
            }
            HallKind::TrainingCamp if h.waiting => status_text(w, cx, y - 6.0, "waiting for fish", [1.0, 0.6, 0.5, 1.0]),
            HallKind::School => {
                let (n, frac) = in_class(w, hi);
                if n > 0 {
                    status_bar(x, y + 14.0, frac, [0.5, 0.82, 1.0, 1.0]);
                    status_text(w, cx, y - 6.0, &format!("in class: {}", n), [0.8, 0.92, 1.0, 1.0]);
                }
            }
            _ => {}
        }
    }
    // placing one: its picture under the mouse, green where it fits
    if let Some(crate::wall::WallMode::Hall(kind)) = w.wall_mode {
        let (mx, my) = crate::gfx::mouse_pos();
        let m = (w.view.x + mx as f64 / w.view.zoom, w.view.y + my as f64 / w.view.zoom);
        let (ox, oy) = origin_at(m);
        let ok = can_place(w, ox, oy) && w.me.is_some_and(|p| missing(w, p, kind).is_empty());
        for dy in 0..SIZE {
            for dx in 0..SIZE {
                let (tx, ty) = (ox + dx, oy + dy);
                let e = w.elevation(tx, ty) * ELEV_MULT;
                let c = if ok { [0.3, 1.0, 0.45, 0.3] } else { [1.0, 0.35, 0.3, 0.3] };
                crate::gfx::fill_rect((tx * 32) as f64, (ty * 32) as f64 - e, 32.0, 32.0, Some(c));
            }
        }
        let probe = Hall::new(kind, ox, oy, None);
        let (x, y) = pic_xy(w, &probe);
        let c = if ok { [0.75, 1.0, 0.8, 0.6] } else { [1.0, 0.6, 0.55, 0.6] };
        kind.tex(w, true).draw(x, y, c, 1.0);
        // (whoever takes the igloo nearest to it takes it)
        if let Some(bi) = draw_anchor(w, kind, true, ox, oy) {
            let owner = w.buildings[bi].player;
            if owner != w.me {
                let whose = owner.map(|p| format!("{}'s", w.player_name(p))).unwrap_or_else(|| "a free".into());
                status_text(w, x + PIC / 2.0, y - 6.0, &format!("goes with {} igloo: whoever takes that igloo takes this", whose), [1.0, 0.7, 0.45, 1.0]);
            }
        }
    }
}

// -- test hook -----------------------------------------------------------------------

/// Test hook (SNOWBALLZ_HALL_TEST): my workers put up a school and a
/// training camp by my igloo (paid with what the hook gives me); every 2 s
/// how far they are.  `=play`: then the camp trains 3 snowballers that
/// fetch rapid fire first and go to a rally point, 3 of my snowballers go
/// to school for range (and are sent again: they have it coming), one
/// sent for defense is given new orders on the way (its fish comes back),
/// and later Repeat goes on and off and a queued one is cancelled.  For
/// screenshots the camp's panel shows for a while, then my snowballers'.
pub fn test(w: &mut World, elapsed: u32) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(2000);
    static STEP: AtomicU32 = AtomicU32::new(0);
    static AT: AtomicU32 = AtomicU32::new(0);
    if elapsed < NEXT.load(Ordering::Relaxed) {
        return;
    }
    NEXT.store(elapsed + 1000, Ordering::Relaxed);
    let Some(me) = w.me else { return };
    let play = std::env::var("SNOWBALLZ_HALL_TEST").as_deref() == Ok("play");
    let fish = |w: &World| crate::tower::stock(w, me, ResKind::Fish);
    let mine = |w: &World, k: UnitKind| -> Vec<usize> { (0..w.units.len()).filter(|&u| w.igloo_player(u) == Some(me) && w.units[u].kind == k).collect() };
    let step = STEP.load(Ordering::Relaxed);
    if step == 0 {
        // (once the match runs and my penguins are out of the igloo)
        let out = (0..w.units.len()).any(|u| w.igloo_player(u) == Some(me) && w.units[u].kind == UnitKind::Worker && w.units[u].state != State::InBuilding);
        if !w.started || !out {
            return;
        }
        STEP.store(1, Ordering::Relaxed);
        // (=online: every human player gets them, paid by the hook; the
        // players' games do the rest, see `client_test`)
        let online = std::env::var("SNOWBALLZ_HALL_TEST").as_deref() == Ok("online");
        let others: Vec<Pid> = w.players.values().filter(|p| online && p.kind == PlayerKind::Human && p.id != me).map(|p| p.id).collect();
        for p in others {
            let Some(bi) = (0..w.buildings.len()).find(|&b| w.buildings[b].player == Some(p)) else { continue };
            w.add_storage(bi, ResKind::Fish, 200);
            let workers: Vec<usize> = (0..w.units.len()).filter(|&u| w.igloo_player(u) == Some(p) && w.units[u].kind == UnitKind::Worker && w.units[u].warmth > 0).collect();
            let (half_a, half_b) = workers.split_at(workers.len() / 2);
            let (bx, by) = (w.buildings[bi].x, w.buildings[bi].y);
            for (kind, team) in [(HallKind::School, half_a), (HallKind::TrainingCamp, half_b)] {
                for &(k, n) in kind.cost() {
                    w.add_storage(bi, k, n);
                }
                let mut spots: Vec<(i32, i32)> = Vec::new();
                for dy in -12..=12 {
                    for dx in -12..=12 {
                        if can_place(w, bx + dx, by + dy) {
                            spots.push((bx + dx, by + dy));
                        }
                    }
                }
                spots.sort_by_key(|q| ((q.0 - bx).pow(2) + (q.1 - by).pow(2), q.1, q.0));
                if let Some(&(x, y)) = spots.first() {
                    let r = place(w, kind, Some(p), x, y, team);
                    println!("HALLTEST for player {}: {} at {},{}: {:?} ({} workers)", p, kind.name(), x, y, r, team.len());
                }
            }
        }
        let Some(bi) = (0..w.buildings.len()).find(|&b| w.buildings[b].player == Some(me)) else { return };
        let workers: Vec<usize> = mine(w, UnitKind::Worker).into_iter().filter(|&u| w.units[u].warmth > 0).collect();
        let (half_a, half_b) = workers.split_at(workers.len() / 2);
        let (bx, by) = (w.buildings[bi].x, w.buildings[bi].y);
        let mut first: Option<(i32, i32)> = None;
        for (kind, team) in [(HallKind::School, half_a), (HallKind::TrainingCamp, half_b)] {
            for &(k, n) in kind.cost() {
                w.add_storage(bi, k, n);
            }
            let mut spots: Vec<(i32, i32)> = Vec::new();
            for dy in -12..=12 {
                for dx in -12..=12 {
                    if can_place(w, bx + dx, by + dy) {
                        spots.push((bx + dx, by + dy));
                    }
                }
            }
            spots.sort_by_key(|p| ((p.0 - bx).pow(2) + (p.1 - by).pow(2), p.1, p.0));
            let Some(&(x, y)) = spots.first() else {
                println!("HALLTEST no room for a {} by my igloo", kind.name());
                continue;
            };
            let r = place(w, kind, Some(me), x, y, team);
            println!("HALLTEST {} at {},{}: {:?} ({} workers)", kind.name(), x, y, r, team.len());
            first.get_or_insert((x, y));
        }
        // (a third one can't be paid for)
        println!("HALLTEST unpaid one: {:?}", place(w, HallKind::School, Some(me), bx - 10, by, &[]).err());
        if let Some((x, y)) = first {
            // (SNOWBALLZ_HALL_ZOOM=z: closer, for screenshots)
            if let Some(z) = std::env::var("SNOWBALLZ_HALL_ZOOM").ok().and_then(|v| v.parse::<f64>().ok()) {
                let dz = z - w.view.zoom;
                crate::ctrl::change_zoom(w, dz, None);
            }
            crate::ctrl::look_at(w, (x * 32 + 64) as f64, (y * 32 + 96) as f64);
        }
        return;
    }
    let school = (0..w.halls.len()).find(|&h| w.halls[h].alive && w.halls[h].kind == HallKind::School);
    let camp = (0..w.halls.len()).find(|&h| w.halls[h].alive && w.halls[h].kind == HallKind::TrainingCamp);
    let s: Vec<String> = w
        .halls
        .iter()
        .enumerate()
        .filter(|(_, h)| h.alive)
        .map(|(i, h)| {
            let working = (0..w.units.len()).filter(|&u| w.units[u].build_hall == Some(i) && w.units[u].state == State::Gathering).count();
            match (h.built(), h.kind) {
                (false, _) => format!("{} {}% ({} at it)", h.kind.name(), h.work * 100 / BUILD_MS, working),
                (true, HallKind::School) => format!("School: {} in class", in_class(w, i).0),
                (true, HallKind::TrainingCamp) => format!("Camp: queue {} at {}% repeat={} waiting={}", h.queue, h.train_ms * 100 / crate::camp::TRAIN_MS, h.repeat, h.waiting),
            }
        })
        .collect();
    let sb = mine(w, UnitKind::Snowballer);
    let trips: Vec<String> = sb.iter().filter(|&&u| w.units[u].trip.is_some()).map(|&u| format!("{}:{:?}{}", u, w.units[u].trip.unwrap(), if w.units[u].in_hall.is_some() { "(in)" } else { "" })).collect();
    let carried: Vec<String> = sb.iter().filter_map(|&u| crate::plugins::carried(w, u).map(|p| format!("{}:{:?}", u, p))).collect();
    println!("HALLTEST t={} {} | fish {} | {} snowballers ({} penguins) | trips [{}] | carried [{}]", elapsed, s.join("; "), fish(w), sb.len(), w.units.len(), trips.join(" "), carried.join(" "));
    if std::env::var("SNOWBALLZ_HALL_TEST").as_deref() == Ok("online") {
        let others: Vec<Pid> = w.players.values().filter(|p| p.kind == PlayerKind::Human && p.id != me).map(|p| p.id).collect();
        for p in others {
            println!("HALLTEST t={} player {}: {}", elapsed, p, side_line(w, p));
        }
    }
    if std::env::var("SNOWBALLZ_HALL_TEST").as_deref() == Ok("capture") {
        capture_test(w, me, school, camp, elapsed);
        return;
    }
    if !play {
        return;
    }
    let (Some(school), Some(camp)) = (school, camp) else { return };
    match step {
        1 if w.halls[school].built() && w.halls[camp].built() => {
            let Some(bi) = (0..w.buildings.len()).find(|&b| w.buildings[b].player == Some(me)) else { return };
            w.add_storage(bi, ResKind::Fish, 200);
            let rally = (w.halls[camp].x + 1, w.halls[camp].y + SIZE + 4);
            crate::camp::set(w, camp, Some(me), crate::camp::Setting::Recruit(Some(PowerKind::DoubleSnowball)));
            crate::camp::set(w, camp, Some(me), crate::camp::Setting::Rally(Some(rally)));
            let before = fish(w);
            let q = crate::camp::queue(w, camp, Some(me), 3);
            println!("HALLTEST t={} queued {:?}: fish {} -> {}; rally {:?}, then school: rapid fire", elapsed, q, before, fish(w), rally);
            // three of my snowballers (the nearest to the school) for range
            let c = middle(&w.halls[school]);
            let mut near: Vec<usize> = sb.iter().copied().filter(|&u| w.units[u].warmth >= 5 && w.units[u].state != State::InBuilding).collect();
            near.sort_by_key(|&u| (w.units[u].x - c.0).pow(2) + (w.units[u].y - c.1).pow(2));
            let three: Vec<usize> = near.iter().copied().take(3).collect();
            let before = fish(w);
            let plan = crate::school::order(w, Some(me), PowerKind::Range, &three);
            println!("HALLTEST range for {:?}: {:?}: fish {} -> {} ({})", three, plan, before, fish(w), crate::school::plan_text(PowerKind::Range, &plan));
            let again = crate::school::order(w, Some(me), PowerKind::Range, &three);
            println!("HALLTEST range again: {}", crate::school::plan_text(PowerKind::Range, &again));
            // one more for defense, and then somewhere else at once: fish back
            if let Some(&u) = near.get(3) {
                let before = fish(w);
                let plan = crate::school::order(w, Some(me), PowerKind::Defense, &[u]);
                let mid = fish(w);
                let pos = (w.units[u].x, w.units[u].y);
                crate::unit::set_job(w, u, pos, false, 1);
                println!("HALLTEST defense for {}: {}; fish {} -> {} -> {} after a new order (trip {:?})", u, crate::school::plan_text(PowerKind::Defense, &plan), before, mid, fish(w), w.units[u].trip);
            }
            // (for screenshots: the camp's panel, or the school's with
            // SNOWBALLZ_HALL_SHOW=school)
            let show_school = std::env::var("SNOWBALLZ_HALL_SHOW").as_deref() == Ok("school");
            w.selected_hall = Some(if show_school { school } else { camp });
            STEP.store(2, Ordering::Relaxed);
            AT.store(elapsed, Ordering::Relaxed);
        }
        2 if elapsed > AT.load(Ordering::Relaxed) + 6000 => {
            // (for screenshots: my snowballers' panel, with the school's buttons)
            w.selected_hall = None;
            for &u in &w.selected {
                w.units[u].selected = false;
            }
            w.selected.clear();
            let pick: Vec<usize> = sb.iter().copied().filter(|&u| w.units[u].state != State::InBuilding && w.units[u].in_hall.is_none()).take(8).collect();
            for u in pick {
                w.selected.insert(u);
                w.units[u].selected = true;
            }
            STEP.store(3, Ordering::Relaxed);
            AT.store(elapsed, Ordering::Relaxed);
        }
        3 if w.halls[camp].queue == 0 && elapsed > AT.load(Ordering::Relaxed) + 3000 => {
            crate::camp::set(w, camp, Some(me), crate::camp::Setting::Recruit(None));
            crate::camp::set(w, camp, Some(me), crate::camp::Setting::Repeat(true));
            println!("HALLTEST t={} repeat on", elapsed);
            STEP.store(4, Ordering::Relaxed);
            AT.store(elapsed, Ordering::Relaxed);
        }
        4 if elapsed > AT.load(Ordering::Relaxed) + 3000 => {
            crate::camp::set(w, camp, Some(me), crate::camp::Setting::Repeat(false));
            let before = fish(w);
            let add = crate::camp::queue(w, camp, Some(me), 2);
            let mid = fish(w);
            let take = crate::camp::queue(w, camp, Some(me), -1);
            println!("HALLTEST t={} repeat off; queue +2 {:?} -1 {:?}: fish {} -> {} -> {}; queue {}", elapsed, add, take, before, mid, fish(w), w.halls[camp].queue);
            STEP.store(5, Ordering::Relaxed);
        }
        _ => {}
    }
}

/// Test hook (SNOWBALLZ_HALL_TEST=capture): once my school and camp by my
/// igloo stand, the camp gets 2 snowballers to train; I take a computer
/// player's igloo (so I have two), a computer player takes my first igloo
/// (my school and camp go with it, the training's fish comes back to me),
/// and then I take it back (they come back to me).
fn capture_test(w: &mut World, me: Pid, school: Option<usize>, camp: Option<usize>, elapsed: u32) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static STEP: AtomicU32 = AtomicU32::new(0);
    let (Some(school), Some(camp)) = (school, camp) else { return };
    if !w.halls[school].built() || !w.halls[camp].built() {
        return;
    }
    let owners = |w: &World| format!("school owner {:?}, camp owner {:?} queue {} repeat {}", w.halls[school].owner, w.halls[camp].owner, w.halls[camp].queue, w.halls[camp].repeat);
    let fish = |w: &World, p: Pid| crate::tower::stock(w, p, ResKind::Fish);
    let Some(home) = closest_igloo(w, school) else { return };
    match STEP.load(Ordering::Relaxed) {
        0 => {
            w.add_storage(home, ResKind::Fish, 40);
            let q = crate::camp::queue(w, camp, Some(me), 2);
            crate::camp::set(w, camp, Some(me), crate::camp::Setting::Repeat(true));
            println!("CAPTURETEST t={} queued {:?}; {}; my fish {}; both go with igloo {} (mine: {})", elapsed, q, owners(w), fish(w, me), home, w.buildings[home].player == Some(me));
            // (a second igloo for me first: a computer player's)
            let other = (0..w.buildings.len()).find(|&b| b != home && w.buildings[b].player.is_some_and(|p| p != me));
            if let Some(b) = other {
                let r = w.buildings[b].region;
                w.set_region_player(r, Some(me));
                println!("CAPTURETEST I take igloo {}", b);
            }
            STEP.store(1, Ordering::Relaxed);
        }
        1 => {
            let Some(enemy) = w.players.values().find(|p| p.id != me && w.buildings.iter().any(|b| b.player == Some(p.id))).map(|p| p.id) else { return };
            let before = fish(w, me);
            let r = w.buildings[home].region;
            w.set_region_player(r, Some(enemy));
            igloo_taken(w, home, enemy);
            println!("CAPTURETEST t={} player {} takes igloo {}: {}; my fish {} -> {}", elapsed, enemy, home, owners(w), before, fish(w, me));
            STEP.store(2, Ordering::Relaxed);
        }
        2 => {
            let r = w.buildings[home].region;
            w.set_region_player(r, Some(me));
            igloo_taken(w, home, me);
            println!("CAPTURETEST t={} I take igloo {} back: {}", elapsed, home, owners(w));
            STEP.store(3, Ordering::Relaxed);
        }
        _ => {}
    }
}

/// What a player has of all this, in one line (the host's and the
/// player's games print it, to compare).
fn side_line(w: &World, p: Pid) -> String {
    let halls: Vec<String> = w
        .halls
        .iter()
        .filter(|h| h.alive && h.owner == Some(p))
        .map(|h| match (h.built(), h.kind) {
            (false, k) => format!("{} {}%", k.name(), h.work * 100 / BUILD_MS),
            (true, HallKind::School) => "School".to_string(),
            (true, HallKind::TrainingCamp) => format!("Camp q{} r{} {:?} rally {:?}", h.queue, h.repeat as u8, h.recruit, h.rally),
        })
        .collect();
    let sb: Vec<usize> = (0..w.units.len()).filter(|&u| w.igloo_player(u) == Some(p) && w.units[u].kind == UnitKind::Snowballer).collect();
    let trips: Vec<String> = sb.iter().filter(|&&u| w.units[u].trip.is_some()).map(|&u| format!("{}:{:?}{}", u, w.units[u].trip.unwrap(), if w.units[u].in_hall.is_some() { "(in)" } else { "" })).collect();
    let carried: Vec<String> = sb.iter().filter_map(|&u| crate::plugins::carried(w, u).map(|k| format!("{}:{:?}", u, k))).collect();
    let fish = crate::tower::stock(w, p, ResKind::Fish);
    format!("[{}] fish {} | {} snowballers, {} penguins in all | trips [{}] | carried [{}]", halls.join("; "), fish, sb.len(), w.units.len(), trips.join(" "), carried.join(" "))
}

/// Test hook, a player's game (SNOWBALLZ_HALL_TEST=online on both): once
/// the host has put up my school and camp, I ask for 2 snowballers that
/// fetch range first and go to a rally point, send 2 of my snowballers to
/// school for defense, and later queue one more and cancel it.  Every
/// second what this game sees (`side_line`, like the host's).
pub fn client_test(w: &mut World, elapsed: u32) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(2000);
    static STEP: AtomicU32 = AtomicU32::new(0);
    static AT: AtomicU32 = AtomicU32::new(0);
    if elapsed < NEXT.load(Ordering::Relaxed) {
        return;
    }
    NEXT.store(elapsed + 1000, Ordering::Relaxed);
    let Some(me) = w.me else { return };
    println!("HALLCLIENT t={} me {}: {}", elapsed, me, side_line(w, me));
    // (the others' too: a player who joined late sees what was made before)
    let others: Vec<Pid> = w.players.keys().copied().filter(|&p| p != me && w.halls.iter().any(|h| h.alive && h.owner == Some(p))).collect();
    for p in others {
        println!("HALLCLIENT t={} player {}: {}", elapsed, p, side_line(w, p));
    }
    // (once: look at my school going up, for screenshots)
    static LOOKED: AtomicU32 = AtomicU32::new(0);
    if LOOKED.load(Ordering::Relaxed) == 0 {
        if let Some(h) = w.halls.iter().find(|h| h.alive && h.owner == Some(me)) {
            let (x, y) = ((h.x * 32 + 64) as f64, (h.y * 32 + 96) as f64);
            if let Some(z) = std::env::var("SNOWBALLZ_HALL_ZOOM").ok().and_then(|v| v.parse::<f64>().ok()) {
                let dz = z - w.view.zoom;
                crate::ctrl::change_zoom(w, dz, None);
            }
            crate::ctrl::look_at(w, x, y);
            LOOKED.store(1, Ordering::Relaxed);
        }
    }
    let find = |w: &World, k: HallKind| (0..w.halls.len()).find(|&h| w.halls[h].alive && w.halls[h].built() && w.halls[h].kind == k && w.halls[h].owner == Some(me));
    let (Some(school), Some(camp)) = (find(w, HallKind::School), find(w, HallKind::TrainingCamp)) else { return };
    match STEP.load(Ordering::Relaxed) {
        0 => {
            let rally = (w.halls[camp].x + 1, w.halls[camp].y + SIZE + 3);
            let a = crate::camp::request_set(w, camp, crate::camp::Setting::Recruit(Some(PowerKind::Range)));
            let b = crate::camp::request_set(w, camp, crate::camp::Setting::Rally(Some(rally)));
            println!("HALLCLIENT recruit range: {}, rally {:?}: {}; {}", a, rally, b, crate::camp::request_queue(w, camp, 2));
            let c = middle(&w.halls[school]);
            let mut sb: Vec<usize> = (0..w.units.len()).filter(|&u| w.igloo_player(u) == Some(me) && w.units[u].kind == UnitKind::Snowballer && w.units[u].warmth >= 5 && w.units[u].state != State::InBuilding).collect();
            sb.sort_by_key(|&u| (w.units[u].x - c.0).pow(2) + (w.units[u].y - c.1).pow(2));
            let two: Vec<usize> = sb.into_iter().take(2).collect();
            let plan = crate::school::request(w, PowerKind::Defense, &two);
            println!("HALLCLIENT defense for {:?}: {}", two, crate::school::plan_text(PowerKind::Defense, &plan));
            STEP.store(1, Ordering::Relaxed);
            AT.store(elapsed, Ordering::Relaxed);
        }
        1 if elapsed > AT.load(Ordering::Relaxed) + 6000 => {
            println!("HALLCLIENT queue +1: {}", crate::camp::request_queue(w, camp, 1));
            println!("HALLCLIENT queue -1: {}", crate::camp::request_queue(w, camp, -1));
            STEP.store(2, Ordering::Relaxed);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_goes_round_the_hall() {
        let h = Hall::new(HallKind::School, 10, 20, None);
        for p in h.ring() {
            assert!(h.next_to(p), "{:?}", p);
            assert!(!h.tiles().contains(&p) || p.1 == 20, "{:?}", p);
        }
        // its solid part is not next to itself
        assert!(!h.next_to((11, 22)));
        assert!(!h.next_to((10 - 2, 22)));
        assert_eq!(h.ring()[0].1, 20 + SIZE);
    }

    #[test]
    fn builders_stand_outside_the_walls() {
        for kind in [HallKind::School, HallKind::TrainingCamp] {
            for i in 0..64 {
                let a = (i as f64 * 360.0 / 64.0).to_radians();
                let e = edge(kind, a);
                assert!(e > 35.0 && e < 80.0, "{:?} {}: {}", kind, i, e);
            }
            // (between two measured directions: between their values)
            let (a, b) = (edge(kind, 0.0), edge(kind, (360.0f64 / 64.0).to_radians()));
            let mid = edge(kind, (180.0f64 / 64.0).to_radians());
            assert!(mid >= a.min(b) - 1e-9 && mid <= a.max(b) + 1e-9);
        }
    }

    #[test]
    fn it_costs_what_was_asked() {
        assert_eq!(cost_text(HallKind::School), "10 fish, 20 snow, 10 ice");
        assert_eq!(cost_short(HallKind::School), "10f 20s 10i");
        assert_eq!(cost_text(HallKind::TrainingCamp), "30 snow, 10 ice");
        assert_eq!(cost_short(HallKind::TrainingCamp), "30s 10i");
        assert_eq!(BUILD_MS, 90_000);
        assert_eq!(SIZE, 4);
    }
}
