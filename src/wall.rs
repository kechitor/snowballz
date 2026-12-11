//! Snow walls.  Workers stack snow bricks into walls (a tile costs
//! `SNOW_PER_TILE` snow from the igloos, gathered at snow mounds, paid
//! when planned and given back if a tile is called off before it stands),
//! can upgrade them to ice for ice (gathered at ice blocks and mounds), and
//! can take them down again, one
//! tile at a time.
//!
//! - Walls belong to no side.  Each tile has a **front** and a **back**
//!   (`Wall::face` points to the front).  Snowballs thrown from behind a
//!   wall fly over it; snowballs thrown from in front of it at penguins up
//!   to `COVER_TILES` behind it hit the wall instead.  So a wall protects
//!   whoever stands behind it, and attackers in front must breach it.
//! - A finished tile blocks the way for every penguin.  Snowballers in
//!   front of a wall they can't get round knock a tile of it down; workers
//!   take tiles down by hand (`DISMANTLE_MS` from behind, `FRONT_FACTOR`
//!   times that from the front), which also frees penguins walled in.
//! - Building a tile takes `BUILD_MS` of work, ice `UPGRADE_MS` (and a
//!   ice per `ICE_TILES` tiles); more workers share the work.
//!
//! Walls are planned by dragging a line and clicking the side the front
//! should face.  The host decides everything; the players' games hear
//! about it through control messages (`net::Msg::Control`).

use crate::net::Msg;
use crate::world::*;

/// Work (ms of one worker) a tile of snow bricks takes.
pub const BUILD_MS: u32 = 2_000;
/// The snow a tile of wall costs.
pub const SNOW_PER_TILE: i32 = 1;
/// Work turning a tile into ice takes ...
pub const UPGRADE_MS: u32 = 2_000;
/// ... and the ice it costs: one for every this many tiles.
pub const ICE_TILES: usize = 8;
/// Work taking a tile down takes (from behind it) ...
pub const DISMANTLE_MS: u32 = 3_000;
/// ... and how many times longer from in front of it.
pub const FRONT_FACTOR: u32 = 4;
/// Snowball hits a wall tile takes.
pub const BRICK_HP: i32 = 8;
pub const ICE_HP: i32 = 20;
/// Patching a tile up: this much work a point.
pub const REPAIR_MS_PER_HP: u32 = 2_000;
/// A wall catches snowballs thrown from its front at penguins up to this
/// far behind it.
pub const COVER_TILES: i32 = 3;
/// No walls this close to an igloo door (penguins must get in and out).
pub const DOOR_CLEAR: i32 = 2;
/// The longest wall one drag plans.
pub const MAX_LINE: usize = 32;
/// The tiles of a wall piece the computer players place.
pub const PIECE_TILES: usize = 8;
/// A tile that would shut penguins in waits this long for them to get out.
const HOLD_MS: u32 = 30_000;
/// Workers look for more work this far from the tile they finished.
const NEXT_JOB_TILES: i32 = 6;
/// Progress is sent to the players this often at most.
const SYNC_MS: u32 = 400;

#[derive(Clone, Debug)]
pub struct Wall {
    pub x: i32,
    pub y: i32,
    /// the way the wall's front faces (one of the 8 directions)
    pub face: (i32, i32),
    /// who planned it (for the match statistics only)
    pub builder: Option<Pid>,
    pub ice: bool,
    /// work done on the bricks (done at `BUILD_MS`)
    pub work: u32,
    pub hp: i32,
    /// turning into ice: the work done on it so far
    pub upgrade: Option<u32>,
    /// work towards the next point patched up
    pub repair: u32,
    /// being taken down: the work done on it so far
    pub dismantle: Option<u32>,
    pub alive: bool,
    /// (host) changed since last sent; `urgent`: send right away
    pub dirty: bool,
    pub urgent: bool,
    pub sent_at: u32,
    /// when a snowball last hit it (it shakes)
    pub hit_at: Option<u32>,
    /// (host) finished, but held up since then: it would shut penguins in
    pub held_at: Option<u32>,
    /// (host) finished, but a penguin has stood on it since then
    pub blocked_at: Option<u32>,
}

impl Wall {
    fn new(x: i32, y: i32, face: (i32, i32), builder: Option<Pid>) -> Wall {
        Wall { x, y, face, builder, ice: false, work: 0, hp: 0, upgrade: None, repair: 0, dismantle: None, alive: false, dirty: false, urgent: false, sent_at: 0, hit_at: None, held_at: None, blocked_at: None }
    }

    pub fn built(&self) -> bool {
        self.alive && self.work >= BUILD_MS
    }

    pub fn max_hp(&self) -> i32 {
        if self.ice {
            ICE_HP
        } else {
            BRICK_HP
        }
    }

    pub fn needs_work(&self) -> bool {
        self.alive && (!self.built() || self.upgrade.is_some() || self.dismantle.is_some() || self.hp < self.max_hp())
    }

    /// 0..1: how far the current job (building, ice, taking down) has got.
    pub fn progress(&self) -> f64 {
        if !self.built() {
            self.work as f64 / BUILD_MS as f64
        } else if let Some(d) = self.dismantle {
            d as f64 / DISMANTLE_MS as f64
        } else if let Some(u) = self.upgrade {
            u as f64 / UPGRADE_MS as f64
        } else {
            1.0
        }
    }

    /// Which side of this tile `p` is on: > 0 in front, < 0 behind, 0 in
    /// line with it.
    pub fn side(&self, p: (i32, i32)) -> i32 {
        (p.0 - self.x) * self.face.0 + (p.1 - self.y) * self.face.1
    }

    pub fn in_front(&self, p: (i32, i32)) -> bool {
        self.side(p) > 0
    }
}

/// Planning walls (a mode the player is in after pressing B, U or T), or
/// placing a tower (G).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WallMode {
    Build,
    Ice,
    Dismantle,
    Tower,
    /// placing a school or a training camp
    Hall(crate::hall::HallKind),
}

/// The mouse drag while planning: a wall's line (B) or a box round wall
/// tiles (U, T).  A wall's line, once the button is let go, is `fixed`:
/// the next click picks the side its front faces.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Drag {
    pub start: (i32, i32),
    pub end: (i32, i32),
    pub fixed: bool,
}

// -- queries ---------------------------------------------------------------------

pub fn at(w: &World, x: i32, y: i32) -> Option<usize> {
    w.tile(x, y).and_then(|t| t.wall).filter(|&i| w.walls[i].alive)
}

/// A finished tile stands here (it blocks the way).
pub fn solid(w: &World, ti: usize) -> bool {
    w.tiles[ti].wall.is_some_and(|i| w.walls[i].built())
}

/// Can't a penguin step onto this tile because of a wall: a finished one,
/// or one going up (unless it is held up for penguins to get out through
/// it).  (Penguins on their way round walls still pass through one going
/// up; they only don't stop on it.)
pub fn in_the_way(w: &World, ti: usize) -> bool {
    w.tiles[ti].wall.is_some_and(|i| {
        let s = &w.walls[i];
        s.alive && (s.built() || (s.work > 0 && s.held_at.is_none()))
    })
}

/// Penguins standing on a wall tile going up: one step off it, behind the
/// wall if there is room (a gatherer or builder then finds its place
/// again).
fn step_off(w: &mut World, wi: usize, units: &[usize]) {
    let t = (w.walls[wi].x, w.walls[wi].y);
    for &u in units {
        if w.units[u].moving {
            continue;
        }
        let mut cands: Vec<(bool, (i32, i32))> = [(0, 1), (1, 0), (-1, 0), (0, -1), (1, 1), (-1, 1), (1, -1), (-1, -1)]
            .iter()
            .map(|d| (t.0 + d.0, t.1 + d.1))
            .filter(|&p| open(w, p, false) && at(w, p.0, p.1).is_none() && !taken(w, u, p))
            .map(|p| (w.walls[wi].in_front(p), p))
            .collect();
        cands.sort();
        let Some(&(_, p)) = cands.first() else { continue };
        let un = &mut w.units[u];
        if un.state == State::Gathering {
            un.state = State::Stray;
            un.gathering_from = None;
        }
        if un.build_wall.is_some() {
            un.wall_spot = None;
        }
        if un.target_pos == Some(t) {
            // (sent right here: next to it will do)
            un.target_pos = Some(p);
        }
        crate::unit::push(w, u, (p.0 - t.0, p.1 - t.1));
    }
}

/// Can a wall tile go here?
pub fn can_place(w: &World, x: i32, y: i32) -> bool {
    let Some(t) = w.tile(x, y) else { return false };
    if t.building.is_some() || t.resource.is_some() || at(w, x, y).is_some() || t.tower.is_some_and(|i| w.towers[i].alive) || crate::hall::at(w, x, y).is_some() {
        return false;
    }
    // not on (or by) an igloo door
    !w.buildings.iter().any(|b| (b.x - x).abs() <= DOOR_CLEAR && (b.y - y).abs() <= DOOR_CLEAR)
}

/// One step of a straight line from `a` towards `b`, snapped to the
/// nearest of the 8 directions, and its length.
fn line_step(a: (i32, i32), b: (i32, i32)) -> ((i32, i32), i32) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (ax, ay) = (dx.abs(), dy.abs());
    if ax >= 2 * ay {
        ((dx.signum(), 0), ax)
    } else if ay >= 2 * ax {
        ((0, dy.signum()), ay)
    } else {
        ((dx.signum(), dy.signum()), ax.max(ay))
    }
}

/// The tiles of a straight wall from `a` towards `b` (snapped to the
/// nearest of the 8 directions).
pub fn line(a: (i32, i32), b: (i32, i32)) -> Vec<(i32, i32)> {
    let ((sx, sy), n) = line_step(a, b);
    (0..=n).take(MAX_LINE).map(|i| (a.0 + sx * i, a.1 + sy * i)).collect()
}

/// The way the front of a wall from `a` to `b` faces when the mouse is at
/// `m` (in tiles): across the line, towards the mouse.
pub fn face_towards(a: (i32, i32), b: (i32, i32), m: (f64, f64)) -> (i32, i32) {
    let tiles = line(a, b);
    let end = *tiles.last().unwrap_or(&a);
    let mid = ((a.0 + end.0) as f64 / 2.0 + 0.5, (a.1 + end.1) as f64 / 2.0 + 0.5);
    let (mx, my) = (m.0 - mid.0, m.1 - mid.1);
    if tiles.len() == 1 {
        // a single tile: the nearest of the 8 directions to the mouse
        if mx == 0.0 && my == 0.0 {
            return (0, 1);
        }
        let (ax, ay) = (mx.abs(), my.abs());
        return if ax >= 2.0 * ay {
            (mx.signum() as i32, 0)
        } else if ay >= 2.0 * ax {
            (0, my.signum() as i32)
        } else {
            (mx.signum() as i32, my.signum() as i32)
        };
    }
    let (d, _) = line_step(a, b);
    let n = (-d.1, d.0);
    if mx * n.0 as f64 + my * n.1 as f64 >= 0.0 {
        n
    } else {
        (-n.0, -n.1)
    }
}

/// The ways a wall piece can lie: east-west, NW-SE, north-south, NE-SW.
pub const ROTATIONS: [(i32, i32); 4] = [(1, 0), (1, 1), (0, 1), (1, -1)];

/// The tiles of a wall piece (`PIECE_TILES` long) around the tile `c`,
/// lying the `rot` way (for the computer players).
pub fn piece_tiles(c: (i32, i32), rot: usize) -> Vec<(i32, i32)> {
    let d = ROTATIONS[rot % ROTATIONS.len()];
    let back = (PIECE_TILES as i32 - 1) / 2;
    (-back..PIECE_TILES as i32 - back).map(|i| (c.0 + d.0 * i, c.1 + d.1 * i)).collect()
}

fn chebyshev(a: (i32, i32), b: (i32, i32)) -> i32 {
    (a.0 - b.0).abs().max((a.1 - b.1).abs())
}

/// All the ice in a player's igloos (what ice upgrades cost).
pub fn ice_of(w: &World, p: Pid) -> i32 {
    (0..w.buildings.len()).filter(|&b| w.buildings[b].player == Some(p)).map(|b| w.num_storage(b, ResKind::Ice)).sum()
}

/// All the snow in a player's igloos.
pub fn snow_of(w: &World, p: Pid) -> i32 {
    (0..w.buildings.len()).filter(|&b| w.buildings[b].player == Some(p)).map(|b| w.num_storage(b, ResKind::Snow)).sum()
}

/// How many wall tiles a player has snow for.
pub fn snow_tiles(w: &World, p: Pid) -> usize {
    (snow_of(w, p).max(0) / SNOW_PER_TILE) as usize
}

/// Take something from a player's igloos (the fullest first).
pub fn pay(w: &mut World, p: Pid, kind: ResKind, mut n: i32) {
    let mut igloos: Vec<usize> = (0..w.buildings.len()).filter(|&b| w.buildings[b].player == Some(p)).collect();
    igloos.sort_by_key(|&b| -w.num_storage(b, kind));
    for b in igloos {
        let take = w.num_storage(b, kind).min(n);
        if take > 0 {
            w.add_storage(b, kind, -take);
            n -= take;
        }
        if n == 0 {
            break;
        }
    }
}

/// The ice upgrading `tiles` tiles costs.
pub fn ice_cost(tiles: usize) -> i32 {
    tiles.div_ceil(ICE_TILES) as i32
}


/// The wall tile the mouse is over on this tile (a wall stands up into the
/// tile above its own, so that counts too).
pub fn pick(w: &World, (x, y): (i32, i32)) -> Option<usize> {
    at(w, x, y).or_else(|| at(w, x, y + 1))
}

/// The wall tiles in a box of tiles (and the row under it: walls stand up
/// into the tile above).
pub fn in_box(w: &World, a: (i32, i32), b: (i32, i32)) -> Vec<usize> {
    let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
    let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
    let mut out: Vec<usize> = (y0..=y1 + 1).flat_map(|y| (x0..=x1).map(move |x| (x, y))).filter_map(|(x, y)| at(w, x, y)).collect();
    if a == b {
        out = pick(w, a).into_iter().collect();
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Finished snow tiles (of these) that can be turned into ice.
pub fn upgradable(w: &World, walls: &[usize]) -> Vec<usize> {
    walls.iter().copied().filter(|&i| i < w.walls.len()).filter(|&i| {
        let s = &w.walls[i];
        s.built() && !s.ice && s.upgrade.is_none() && s.dismantle.is_none()
    }).collect()
}

/// Tiles (of these) that can be taken down.
pub fn removable(w: &World, walls: &[usize]) -> Vec<usize> {
    walls.iter().copied().filter(|&i| i < w.walls.len() && w.walls[i].alive && w.walls[i].dismantle.is_none()).collect()
}

fn workers_on(w: &World, wi: usize) -> usize {
    w.units.iter().filter(|u| u.build_wall == Some(wi)).count()
}

/// Can a penguin stand here (ignoring other penguins)?  Planned walls
/// count as standing (`planned`).
fn open(w: &World, p: (i32, i32), planned: bool) -> bool {
    let Some(t) = w.tile(p.0, p.1) else { return false };
    if t.resource.is_some() || t.building.is_some_and(|b| w.buildings[b].y != p.1) || t.tower.is_some_and(|i| w.towers[i].alive) || t.hall.is_some_and(|i| w.halls[i].alive && w.halls[i].y != p.1) {
        return false;
    }
    match t.wall {
        Some(i) if w.walls[i].alive => !(w.walls[i].built() || planned),
        _ => true,
    }
}

/// A space this small (or smaller) that the planned walls close off is a
/// trap: builders don't stand in one (home is never one).
const TRAP_TILES: usize = 600;

/// Would a penguin at `from` be shut in once the planned walls are up: a
/// small space (`TRAP_TILES`) that `home` isn't in?
fn trapped(w: &World, from: (i32, i32), home: Option<(i32, i32)>) -> bool {
    let (sw, sh) = w.size;
    let mut seen = std::collections::HashSet::new();
    let mut todo = vec![from];
    seen.insert(from);
    while let Some(p) = todo.pop() {
        if home.is_some_and(|h| chebyshev(p, h) <= 1) || seen.len() > TRAP_TILES {
            return false;
        }
        for d in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let q = (p.0 + d.0, p.1 + d.1);
            if q.0 >= 0 && q.1 >= 0 && q.0 < sw && q.1 < sh && open(w, q, true) && seen.insert(q) {
                todo.push(q);
            }
        }
    }
    true
}

/// The tiles a penguin at `from` can walk to now, or None when that is
/// more than `limit` (out in the open: anywhere near, then).
fn reachable(w: &World, from: (i32, i32), limit: usize) -> Option<std::collections::HashSet<(i32, i32)>> {
    let (sw, sh) = w.size;
    let mut seen: std::collections::HashSet<(i32, i32)> = [from].into();
    let mut todo = vec![from];
    while let Some(p) = todo.pop() {
        if seen.len() > limit {
            return None;
        }
        for d in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let q = (p.0 + d.0, p.1 + d.1);
            if q.0 >= 0 && q.1 >= 0 && q.0 < sw && q.1 < sh && open(w, q, false) && seen.insert(q) {
                todo.push(q);
            }
        }
    }
    Some(seen)
}

/// Is another penguin standing on this tile (in the way)?
fn taken(w: &World, ui: usize, p: (i32, i32)) -> bool {
    w.units_around(p.0, p.1).into_iter().any(|u| u != ui && (w.units[u].x, w.units[u].y) == p && !matches!(w.units[u].state, State::InBuilding | State::Frozen))
}

/// Where a worker stands to work on a tile: next to it, not where the
/// planned walls would shut it in (between two layers, in a corner),
/// behind the wall when building - even if the place there is taken for
/// now (it waits for it) - and as near as can be.  Taking a wall down, it
/// works from the side it is on (to free itself).  `Err(())`: nowhere at
/// all.
fn work_spot(w: &World, ui: usize, wi: usize) -> Result<(i32, i32), ()> {
    let s = &w.walls[wi];
    let me = (w.units[ui].x, w.units[ui].y);
    let home = w.buildings.get(w.units[ui].igloo).map(|b| (b.x, b.y));
    let taking_down = s.dismantle.is_some();
    // (out of its reach, shut in, on the wrong side, taken, how far): the
    // least is best
    type Key = (bool, bool, bool, bool, i32);
    let reach = reachable(w, me, 3000);
    let mut cands: Vec<(Key, (i32, i32))> = Vec::new();
    for d in [(0, 1), (1, 0), (-1, 0), (0, -1), (1, 1), (-1, 1), (1, -1), (-1, -1)] {
        let p = (s.x + d.0, s.y + d.1);
        if !open(w, p, false) || at(w, p.0, p.1).is_some() {
            continue;
        }
        let out_of_reach = reach.as_ref().is_some_and(|r| !r.contains(&p));
        let wrong_side = if taking_down { s.side(p).signum() != s.side(me).signum() && s.side(me) != 0 } else { s.in_front(p) };
        cands.push(((out_of_reach, false, wrong_side, taken(w, ui, p), chebyshev(me, p)), p));
    }
    cands.sort();
    // (looked for in order, until a spot that doesn't shut it in)
    if !taking_down {
        for c in cands.iter_mut() {
            if !trapped(w, c.1, home) {
                break;
            }
            c.0 .1 = true;
        }
        cands.sort();
    }
    cands.first().map(|c| c.1).ok_or(())
}

// -- the host's side ----------------------------------------------------------------

fn new_wall(w: &mut World, x: i32, y: i32, face: (i32, i32), builder: Option<Pid>) -> usize {
    let mut wall = Wall::new(x, y, face, builder);
    wall.alive = true;
    wall.dirty = true;
    wall.urgent = true;
    // (reuse a fallen tile's slot)
    let i = match w.walls.iter().position(|s| !s.alive) {
        Some(i) => {
            w.walls[i] = wall;
            i
        }
        None => {
            w.walls.push(wall);
            w.walls.len() - 1
        }
    };
    let ti = w.tile_index(x, y).unwrap();
    w.tiles[ti].wall = Some(i);
    i
}

fn touch(w: &mut World, wi: usize, urgent: bool) {
    w.walls[wi].dirty = true;
    w.walls[wi].urgent |= urgent;
}

/// Send `workers` to work on `walls`: each goes to the nearest tile with
/// the fewest workers on it.
fn assign(w: &mut World, workers: &[usize], walls: &[usize]) {
    if walls.is_empty() {
        return;
    }
    let mut count: Vec<usize> = walls.iter().map(|&i| workers_on(w, i)).collect();
    for &ui in workers {
        let me = (w.units[ui].x, w.units[ui].y);
        let best = (0..walls.len())
            .min_by_key(|&k| {
                let s = &w.walls[walls[k]];
                (count[k], chebyshev(me, (s.x, s.y)))
            })
            .unwrap();
        count[best] += 1;
        set_builder(w, ui, Some(walls[best]));
    }
}

fn set_builder(w: &mut World, ui: usize, wi: Option<usize>) {
    let u = &mut w.units[ui];
    u.switch_pending = false;
    u.target_pos = None;
    u.target_resource = None;
    u.gathering_from = None;
    u.last_tiles.clear();
    u.set_go_to_building(None);
    if u.state == State::Gathering {
        u.state = State::Stray;
    }
    u.build_wall = wi;
    u.wall_spot = None;
}

/// Workers from the list that `owner` can give a wall job.
fn own_workers(w: &World, owner: Option<Pid>, ids: &[usize]) -> Vec<usize> {
    ids.iter()
        .copied()
        .filter(|&u| u < w.units.len())
        .filter(|&u| w.units[u].kind == UnitKind::Worker && w.igloo_player(u) == owner && owner.is_some())
        .filter(|&u| !matches!(w.units[u].state, State::Entering | State::InBuilding | State::Frozen))
        .collect()
}

/// Plan a wall from `a` to `b`, its front facing `face`, and send the
/// workers to build it (as many tiles as the planner has snow for, from
/// `a` on).  Returns the tiles planned.
pub fn plan(w: &mut World, owner: Option<Pid>, a: (i32, i32), b: (i32, i32), face: (i32, i32), ids: &[usize]) -> usize {
    let workers = own_workers(w, owner, ids);
    let Some(p) = owner else { return 0 };
    if workers.is_empty() || face == (0, 0) || face.0.abs() > 1 || face.1.abs() > 1 {
        return 0;
    }
    let mut tiles: Vec<(i32, i32)> = line(a, b).into_iter().filter(|&(x, y)| can_place(w, x, y)).collect();
    tiles.truncate(snow_tiles(w, p));
    if tiles.is_empty() {
        return 0;
    }
    pay(w, p, ResKind::Snow, tiles.len() as i32 * SNOW_PER_TILE);
    let new: Vec<usize> = tiles.into_iter().map(|(x, y)| new_wall(w, x, y, face, owner)).collect();
    assign(w, &workers, &new);
    new.len()
}

/// Upgrade finished snow tiles to ice (an ice for every `ICE_TILES`, as
/// far as the ice goes) and send the workers to do it.  Returns (tiles
/// started, tiles there was no ice for).
pub fn upgrade(w: &mut World, owner: Option<Pid>, walls: &[usize], ids: &[usize]) -> (usize, usize) {
    let workers = own_workers(w, owner, ids);
    let Some(p) = owner else { return (0, 0) };
    if workers.is_empty() {
        return (0, 0);
    }
    let mut walls = upgradable(w, walls);
    // (the tiles nearest the workers first)
    let near = (w.units[workers[0]].x, w.units[workers[0]].y);
    walls.sort_by_key(|&i| chebyshev(near, (w.walls[i].x, w.walls[i].y)));
    let affordable = (ice_of(w, p).max(0) as usize * ICE_TILES).min(walls.len());
    let poor = walls.len() - affordable;
    walls.truncate(affordable);
    if walls.is_empty() {
        return (0, poor);
    }
    pay(w, p, ResKind::Ice, ice_cost(walls.len()));
    for &m in &walls {
        w.walls[m].upgrade = Some(0);
        touch(w, m, true);
    }
    assign(w, &workers, &walls);
    (walls.len(), poor)
}

/// Take wall tiles down: planned ones go at once, the others are taken
/// down by the workers.  Returns how many.
pub fn dismantle(w: &mut World, owner: Option<Pid>, walls: &[usize], ids: &[usize]) -> usize {
    let workers = own_workers(w, owner, ids);
    if workers.is_empty() {
        return 0;
    }
    let mut jobs = Vec::new();
    for wi in removable(w, walls) {
        if w.walls[wi].built() {
            w.walls[wi].dismantle = Some(0);
            w.walls[wi].upgrade = None;
            touch(w, wi, true);
            jobs.push(wi);
        } else {
            // (not standing yet: its snow goes back)
            refund(w, wi);
            remove(w, wi);
        }
    }
    let n = jobs.len();
    assign(w, &workers, &jobs);
    n
}

/// A worker sent onto a wall tile (a right click on it): it works on it
/// (build, ice, patch up, take down).
pub fn work_on(w: &mut World, ui: usize, wi: usize) -> bool {
    if !w.walls[wi].alive || w.units[ui].kind != UnitKind::Worker {
        return false;
    }
    set_builder(w, ui, Some(wi));
    true
}

/// Some more work near the tile a worker just finished: the same kind of
/// job first (taking down goes on with taking down).
fn next_job(w: &World, ui: usize, near: (i32, i32), was_dismantling: bool) -> Option<usize> {
    let me = (w.units[ui].x, w.units[ui].y);
    (0..w.walls.len())
        .filter(|&i| {
            let s = &w.walls[i];
            s.needs_work() && chebyshev((s.x, s.y), near) <= NEXT_JOB_TILES && s.dismantle.is_some() == was_dismantling
        })
        .min_by_key(|&i| {
            let s = &w.walls[i];
            (workers_on(w, i), chebyshev(me, (s.x, s.y)))
        })
}

/// A worker with a wall job (host): `None` when it has none (any more).
pub fn builder_step(w: &mut World, ui: usize) -> Option<Step> {
    let wi = w.units[ui].build_wall?;
    let s = &w.walls[wi];
    let pos = (s.x, s.y);
    if !s.needs_work() {
        let was = s.dismantle.is_some() || !s.alive;
        let next = next_job(w, ui, pos, was);
        set_builder(w, ui, next);
        if w.units[ui].state == State::Gathering {
            w.units[ui].state = State::Stray;
        }
        next?;
        return Some(Step::Wait);
    }
    let me = (w.units[ui].x, w.units[ui].y);
    let now = w.now();
    if me == pos {
        // standing where the bricks go: step aside
        w.units[ui].state = State::Stray;
        for d in [(0, 1), (1, 1), (-1, 1), (1, 0), (-1, 0), (0, -1), (1, -1), (-1, -1)] {
            let p = (me.0 + d.0, me.1 + d.1);
            if open(w, p, false) && at(w, p.0, p.1).is_none() {
                return Some(Step::Go(d.0, d.1));
            }
        }
        return Some(Step::Go(0, 1));
    }
    // where to stand (found once a job, and again when the walls change:
    // the way there may be cut off)
    let version = w.wall_version;
    if w.units[ui].wall_spot_version != version {
        // (the walls changed: still a way there?)
        w.units[ui].wall_spot_version = version;
        if let Some(p) = w.units[ui].wall_spot {
            if reachable(w, me, 3000).is_some_and(|r| !r.contains(&p)) {
                w.units[ui].wall_spot = None;
            }
        }
    }
    let spot_ok = |w: &World, p: (i32, i32)| chebyshev(p, pos) == 1 && open(w, p, false) && at(w, p.0, p.1).is_none();
    let spot = match w.units[ui].wall_spot.filter(|&p| spot_ok(w, p)) {
        Some(p) => p,
        None => match work_spot(w, ui, wi) {
            Ok(p) => {
                w.units[ui].wall_spot = Some(p);
                w.units[ui].wall_spot_version = version;
                p
            }
            Err(()) => {
                // nowhere to stand: give the job up
                set_builder(w, ui, None);
                return Some(Step::Wait);
            }
        },
    };
    // (its place is taken: from next to it on the same side will do, as
    // long as that doesn't shut it in; else it waits for the place)
    let s = &w.walls[wi];
    let same_side = chebyshev(me, pos) == 1 && s.side(me).signum() == s.side(spot).signum() && me != pos;
    let here = me == spot || (taken(w, ui, spot) && same_side && (s.dismantle.is_some() || !trapped(w, me, w.buildings.get(w.units[ui].igloo).map(|b| (b.x, b.y)))));
    if !here && same_side && taken(w, ui, spot) && chebyshev(me, spot) <= 1 {
        return Some(Step::Fail);
    }
    if here {
        let u = &mut w.units[ui];
        if u.state != State::Gathering {
            // start: face the wall, packing snow
            u.state = State::Gathering;
            u.direction = (pos.0 - me.0, pos.1 - me.1);
            u.counter = now;
            u.last_tiles.clear();
            return Some(Step::Wait);
        }
        let dt = now.wrapping_sub(u.counter).min(1000);
        u.counter = now;
        work(w, wi, dt, me);
        return Some(Step::Wait);
    }
    if w.units[ui].state == State::Gathering {
        w.units[ui].state = State::Stray;
    }
    Some(crate::unit::find_next_tile_to_pos(w, ui, spot.0, spot.1))
}

/// Some work done on a wall tile by one worker standing at `from` for `dt`
/// ms.
fn work(w: &mut World, wi: usize, dt: u32, from: (i32, i32)) {
    let s = &mut w.walls[wi];
    if let Some(d) = s.dismantle {
        // taking it down (slowly from the front)
        let dt = if s.in_front(from) { dt / FRONT_FACTOR } else { dt };
        let d = d + dt.max(1);
        if d >= DISMANTLE_MS {
            remove(w, wi);
        } else {
            s.dismantle = Some(d);
            touch(w, wi, false);
        }
        return;
    }
    if !s.built() {
        if s.work == 0 {
            // (going up: in the way from now on, paths go round it)
            w.wall_version = w.wall_version.wrapping_add(1);
        }
        let s = &mut w.walls[wi];
        s.work = (s.work + dt).min(BUILD_MS);
        let mut urgent = false;
        if s.work >= BUILD_MS {
            // done, as soon as nobody stands on it, and nobody would be
            // shut in by it (they are sent out first, for a while)
            let (x, y) = (s.x, s.y);
            let now = w.now();
            let on: Vec<usize> = w.units_around(x, y).into_iter().filter(|&u| (w.units[u].x, w.units[u].y) == (x, y) && !matches!(w.units[u].state, State::InBuilding | State::Entering)).collect();
            let mut blocked = !on.is_empty();
            if blocked {
                // (somebody standing on it: off it, after a moment)
                let since = *w.walls[wi].blocked_at.get_or_insert(now);
                if now.wrapping_sub(since) > 400 {
                    step_off(w, wi, &on);
                }
            } else {
                w.walls[wi].blocked_at = None;
            }
            if !blocked {
                let (inside, exit) = shut_in(w, wi);
                if let (false, Some(exit)) = (inside.is_empty(), exit) {
                    if w.walls[wi].held_at.is_none_or(|t| now.wrapping_sub(t) < HOLD_MS) {
                        blocked = true;
                        if w.walls[wi].held_at.is_none() {
                            // (passable while they get out through it)
                            w.walls[wi].held_at = Some(now);
                            w.wall_version = w.wall_version.wrapping_add(1);
                        }
                        send_out(w, wi, &inside, exit);
                    }
                }
            }
            let s = &mut w.walls[wi];
            if blocked {
                s.work = BUILD_MS - 1;
            } else {
                s.held_at = None;
                s.blocked_at = None;
                s.hp = BRICK_HP;
                urgent = true;
                w.wall_version = w.wall_version.wrapping_add(1);
                let builder = s.builder;
                crate::stats::add(w, builder, |st| st.walls += 1);
            }
        }
        touch(w, wi, urgent);
        return;
    }
    if let Some(u) = s.upgrade {
        let u = u + dt;
        let mut urgent = false;
        if u >= UPGRADE_MS {
            s.upgrade = None;
            s.ice = true;
            s.hp = ICE_HP;
            urgent = true;
        } else {
            s.upgrade = Some(u);
        }
        touch(w, wi, urgent);
        return;
    }
    if s.hp < s.max_hp() {
        s.repair += dt;
        while s.repair >= REPAIR_MS_PER_HP && s.hp < s.max_hp() {
            s.repair -= REPAIR_MS_PER_HP;
            s.hp += 1;
        }
        if s.hp >= s.max_hp() {
            s.repair = 0;
        }
    }
    touch(w, wi, false);
}

/// The penguins that finishing wall tile `wi` would shut into a small space
/// without an igloo (two layers of wall, a corner), and a tile outside it
/// for them to go to.
fn shut_in(w: &World, wi: usize) -> (Vec<usize>, Option<(i32, i32)>) {
    let t = (w.walls[wi].x, w.walls[wi].y);
    let (sw, sh) = w.size;
    // (the finished walls and this tile stand)
    let free = |q: (i32, i32)| q != t && open(w, q, false);
    let mut pockets: std::collections::HashSet<(i32, i32)> = Default::default();
    let mut outside: Vec<(i32, i32)> = Vec::new();
    for d in [(0, 1), (1, 0), (-1, 0), (0, -1), (1, 1), (-1, 1), (1, -1), (-1, -1)] {
        let q = (t.0 + d.0, t.1 + d.1);
        if !free(q) || pockets.contains(&q) {
            continue;
        }
        // the space on that side, up to `TRAP_TILES`
        let mut seen: std::collections::HashSet<(i32, i32)> = [q].into();
        let mut todo = vec![q];
        let mut igloo = false;
        while let Some(p) = todo.pop() {
            if seen.len() > TRAP_TILES {
                break;
            }
            igloo |= w.tile(p.0, p.1).is_some_and(|tl| tl.building.is_some());
            for e in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let r = (p.0 + e.0, p.1 + e.1);
                if r.0 >= 0 && r.1 >= 0 && r.0 < sw && r.1 < sh && free(r) && seen.insert(r) {
                    todo.push(r);
                }
            }
        }
        if seen.len() > TRAP_TILES || igloo {
            outside.push(q);
        } else {
            pockets.extend(seen);
        }
    }
    let inside = (0..w.units.len()).filter(|&u| pockets.contains(&(w.units[u].x, w.units[u].y)) && !matches!(w.units[u].state, State::InBuilding | State::Entering | State::Frozen)).collect();
    (inside, outside.into_iter().find(|q| !pockets.contains(q)))
}

/// Send penguins out of a space wall tile `wi` is about to close, through
/// it to `exit` (next to it, outside): its builders go round to work on it
/// from `exit`, other builders find another place to stand, and the others
/// run a few tiles further out (so they don't crowd the builders' place).
fn send_out(w: &mut World, wi: usize, units: &[usize], exit: (i32, i32)) {
    let t = (w.walls[wi].x, w.walls[wi].y);
    let d = (exit.0 - t.0, exit.1 - t.1);
    let mut far = exit;
    for _ in 0..3 {
        let next = (far.0 + d.0, far.1 + d.1);
        if !open(w, next, true) {
            break;
        }
        far = next;
    }
    for &u in units {
        if w.units[u].build_wall == Some(wi) {
            w.units[u].wall_spot = Some(exit);
            w.units[u].wall_spot_version = w.wall_version;
        } else if w.units[u].build_wall.is_some() {
            w.units[u].wall_spot = None;
        } else if w.units[u].lesson.is_some() {
            // (on its way to school: it walks on anyway; an order would call
            // its trip off)
        } else if w.units[u].target_pos != Some(far) {
            // (running: no stopping to fight or make snowballs on the way)
            crate::unit::set_job(w, u, far, true, units.len());
        }
    }
}

/// A snowball hit a wall tile (host).
pub fn damage(w: &mut World, wi: usize, n: i32) {
    let now = w.now();
    let s = &mut w.walls[wi];
    if !s.built() {
        return;
    }
    s.hp -= n;
    s.hit_at = Some(now);
    s.repair = 0;
    if s.hp <= 0 {
        remove(w, wi);
    }
    touch(w, wi, true);
}

/// A wall tile comes down (knocked down, or taken down).
/// A planned tile called off before it stood: its snow back to the
/// player who planned it.
fn refund(w: &mut World, wi: usize) {
    let Some(p) = w.walls[wi].builder else { return };
    if let Some(b) = (0..w.buildings.len()).find(|&b| w.buildings[b].player == Some(p)) {
        w.add_storage(b, ResKind::Snow, SNOW_PER_TILE);
    }
}

fn remove(w: &mut World, wi: usize) {
    if w.walls[wi].built() {
        w.wall_version = w.wall_version.wrapping_add(1);
    }
    let s = &mut w.walls[wi];
    s.alive = false;
    s.upgrade = None;
    s.dismantle = None;
    let (x, y) = (s.x, s.y);
    let ti = w.tile_index(x, y).unwrap();
    if w.tiles[ti].wall == Some(wi) {
        w.tiles[ti].wall = None;
    }
    // (its workers move on, its attackers stop)
    for u in w.units.iter_mut() {
        if u.wall_target == Some(wi) {
            u.wall_target = None;
        }
    }
    touch(w, wi, true);
}

/// The wall tile (if any) that catches a snowball thrown from `from` at
/// `to`: a finished tile on the way, up to `COVER_TILES` before the
/// target, whose front faces the thrower.  (From behind, snowballs fly
/// over.)
pub fn cover(w: &World, from: (i32, i32), to: (i32, i32)) -> Option<usize> {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let n = dx.abs().max(dy.abs());
    for i in 1..=n {
        let p = (from.0 + (dx as f64 * i as f64 / n as f64).round() as i32, from.1 + (dy as f64 * i as f64 / n as f64).round() as i32);
        if chebyshev(p, to) > COVER_TILES {
            continue;
        }
        if let Some(wi) = at(w, p.0, p.1) {
            let s = &w.walls[wi];
            if s.built() && s.in_front(from) {
                return Some(wi);
            }
        }
    }
    None
}

/// Does a snowball thrown from `from` that comes down on wall tile `wi`
/// hit it?  (Not from behind: it flies over.)
pub fn catches(w: &World, wi: usize, from: Option<(i32, i32)>) -> bool {
    let s = &w.walls[wi];
    s.built() && from.is_none_or(|f| s.in_front(f))
}

/// A wall tile a snowballer in front of it could knock down to get on
/// (within `range`, roughly towards `dest`).
pub fn breach_near(w: &World, ui: usize, range: f64, dest: (i32, i32)) -> Option<usize> {
    let u = &w.units[ui];
    let me = (u.x, u.y);
    let r = range.ceil() as i32;
    let mut best: Option<(i32, usize)> = None;
    for y in u.y - r..=u.y + r {
        for x in u.x - r..=u.x + r {
            let Some(wi) = at(w, x, y) else { continue };
            let s = &w.walls[wi];
            let (ddx, ddy) = ((x - u.x) as f64, (y - u.y) as f64);
            let toward = (x - me.0) * (dest.0 - me.0) + (y - me.1) * (dest.1 - me.1) >= 0;
            if s.built() && s.in_front(me) && toward && ddx * ddx + ddy * ddy <= range * range {
                let d = chebyshev((x, y), me);
                if best.is_none_or(|b| d < b.0) {
                    best = Some((d, wi));
                }
            }
        }
    }
    best.map(|b| b.1)
}

/// Send changes to the players (host, every frame).
pub fn tick(w: &mut World) {
    let now = w.now();
    for wi in 0..w.walls.len() {
        let s = &w.walls[wi];
        if s.dirty && (s.urgent || now.wrapping_sub(s.sent_at) >= SYNC_MS) {
            let s = &mut w.walls[wi];
            s.dirty = false;
            s.urgent = false;
            s.sent_at = now;
            if w.role == Role::Server {
                let m = state_message(w, wi);
                w.send(m);
            }
        }
    }
}

// -- messages ------------------------------------------------------------------------

const STATE_PREFIX: &str = "#wall ";
const PLAN_PREFIX: &str = "#wall-plan ";
const ICE_PREFIX: &str = "#wall-ice ";
const DOWN_PREFIX: &str = "#wall-down ";

fn state_message(w: &World, wi: usize) -> Msg {
    let s = &w.walls[wi];
    let opt = |v: Option<u32>| v.map(|u| u.to_string()).unwrap_or_else(|| "-".into());
    let builder = s.builder.map(|p| p.to_string()).unwrap_or_else(|| "-".into());
    let hit = s.hit_at.map(|t| (w.now().wrapping_sub(t) < 500) as u8).unwrap_or(0);
    Msg::Control {
        text: format!(
            "{}{} {} {} {} {} {} {} {} {} {} {} {} {}",
            STATE_PREFIX, wi, s.x, s.y, s.face.0, s.face.1, builder, s.ice as u8, s.work, s.hp, opt(s.upgrade), opt(s.dismantle), s.alive as u8, hit
        ),
    }
}

/// Host: every standing tile, for a player who just joined.
pub fn send_state_to(w: &mut World, c: crate::net::ConnId) {
    for wi in 0..w.walls.len() {
        if w.walls[wi].alive {
            let m = state_message(w, wi);
            w.send_to(m, &[c], &[]);
        }
    }
}

fn ids_text(ids: &[usize]) -> String {
    let s = ids.iter().map(|u| u.to_string()).collect::<Vec<_>>().join(",");
    if s.is_empty() {
        "-".into()
    } else {
        s
    }
}

fn parse_ids(s: &str) -> Vec<usize> {
    s.split(',').filter_map(|v| v.trim().parse().ok()).collect()
}

/// Plan a wall (single player and host: right away; a player: asks the
/// host).
pub fn request_plan(w: &mut World, a: (i32, i32), b: (i32, i32), face: (i32, i32), ids: &[usize]) {
    if w.is_server() {
        let me = w.me;
        plan(w, me, a, b, face, ids);
    } else {
        let text = format!("{}{} {} {} {} {} {} {}", PLAN_PREFIX, a.0, a.1, b.0, b.1, face.0, face.1, ids_text(ids));
        w.send(Msg::Control { text });
    }
}

pub fn request_ice(w: &mut World, walls: &[usize], ids: &[usize]) {
    if w.is_server() {
        let me = w.me;
        upgrade(w, me, walls, ids);
    } else {
        w.send(Msg::Control { text: format!("{}{} {}", ICE_PREFIX, ids_text(walls), ids_text(ids)) });
    }
}

pub fn request_dismantle(w: &mut World, walls: &[usize], ids: &[usize]) {
    if w.is_server() {
        let me = w.me;
        dismantle(w, me, walls, ids);
    } else {
        w.send(Msg::Control { text: format!("{}{} {}", DOWN_PREFIX, ids_text(walls), ids_text(ids)) });
    }
}

/// Host: a player's request (true if it was one).
pub fn host_message(w: &mut World, msg: &str, from: Option<Pid>) -> bool {
    if let Some(rest) = msg.strip_prefix(PLAN_PREFIX) {
        let v: Vec<&str> = rest.split(' ').collect();
        if v.len() == 7 && from.is_some() {
            let n: Vec<i32> = v[..6].iter().filter_map(|s| s.parse().ok()).collect();
            if n.len() == 6 {
                plan(w, from, (n[0], n[1]), (n[2], n[3]), (n[4], n[5]), &parse_ids(v[6]));
            }
        }
        return true;
    }
    for prefix in [ICE_PREFIX, DOWN_PREFIX] {
        if let Some(rest) = msg.strip_prefix(prefix) {
            let mut it = rest.split(' ');
            let walls: Vec<usize> = it.next().map(parse_ids).unwrap_or_default().into_iter().filter(|&i| i < w.walls.len()).collect();
            let ids = it.next().map(parse_ids).unwrap_or_default();
            if from.is_some() {
                if prefix == ICE_PREFIX {
                    upgrade(w, from, &walls, &ids);
                } else {
                    dismantle(w, from, &walls, &ids);
                }
            }
            return true;
        }
    }
    false
}

/// A player's game heard from the host (true if it was about walls).
pub fn client_message(w: &mut World, msg: &str) -> bool {
    let Some(rest) = msg.strip_prefix(STATE_PREFIX) else { return false };
    let v: Vec<&str> = rest.split(' ').collect();
    if v.len() < 13 {
        return true;
    }
    let num = |i: usize| v[i].parse::<i64>().ok();
    let (Some(wi), Some(x), Some(y), Some(fx), Some(fy)) = (num(0), num(1), num(2), num(3), num(4)) else { return true };
    let (wi, x, y) = (wi as usize, x as i32, y as i32);
    let Some(ti) = w.tile_index(x, y) else { return true };
    if wi > 8192 {
        return true;
    }
    while w.walls.len() <= wi {
        w.walls.push(Wall::new(0, 0, (0, 1), None));
    }
    // (moved: forget the old tile)
    let old = &w.walls[wi];
    if old.alive && (old.x, old.y) != (x, y) {
        if let Some(oti) = w.tile_index(old.x, old.y) {
            if w.tiles[oti].wall == Some(wi) {
                w.tiles[oti].wall = None;
            }
        }
    }
    let was_solid = w.walls[wi].built();
    let now = w.now();
    let s = &mut w.walls[wi];
    s.x = x;
    s.y = y;
    s.face = ((fx as i32).clamp(-1, 1), (fy as i32).clamp(-1, 1));
    s.builder = v[5].parse().ok();
    s.ice = v[6] == "1";
    s.work = num(7).unwrap_or(0) as u32;
    s.hp = num(8).unwrap_or(0) as i32;
    s.upgrade = v[9].parse().ok();
    s.dismantle = v[10].parse().ok();
    s.alive = v[11] == "1";
    if v[12] == "1" {
        s.hit_at = Some(now);
    }
    let alive = s.alive;
    if alive {
        w.tiles[ti].wall = Some(wi);
    } else if w.tiles[ti].wall == Some(wi) {
        w.tiles[ti].wall = None;
    }
    if was_solid != w.walls[wi].built() {
        w.wall_version = w.wall_version.wrapping_add(1);
    }
    true
}

/// (test hook) Finished wall tiles, their fronts facing `face`.
pub fn test_build(w: &mut World, builder: Option<Pid>, tiles: &[(i32, i32)], face: (i32, i32)) -> usize {
    let mut n = 0;
    for &(x, y) in tiles {
        if can_place(w, x, y) {
            let wi = new_wall(w, x, y, face, builder);
            w.walls[wi].work = BUILD_MS;
            w.walls[wi].hp = BRICK_HP;
            n += 1;
        }
    }
    w.wall_version = w.wall_version.wrapping_add(1);
    n
}

/// (test hook, a player) My workers asked to build a wall below my igloo.
pub fn test_request(w: &mut World) {
    let me = w.me;
    let Some((x, y)) = w.buildings.iter().find(|b| b.player.is_some() && b.player == me).map(|b| (b.x, b.y)) else { return };
    let workers: Vec<usize> = (0..w.units.len()).filter(|&u| w.igloo_player(u) == me && w.units[u].kind == UnitKind::Worker).collect();
    println!("WALLTEST request {} workers, wall at {:?}", workers.len(), (x - 2, y + 6));
    request_plan(w, (x - 2, y + 6), (x + 4, y + 6), (0, 1), &workers);
    crate::ctrl::look_at(w, (x * 32) as f64, (y * 32 + 160) as f64);
}

/// (test hook) Ice for me, finished walls all round the other igloos
/// (facing out), and my snowballers sent at the nearest of them.
pub fn test_setup(w: &mut World) {
    let me = w.me;
    if let Some(b) = (0..w.buildings.len()).find(|&b| w.buildings[b].player == me) {
        w.add_storage(b, ResKind::Ice, 5);
        w.add_storage(b, ResKind::Snow, 40);
    }
    let mine = me.and_then(|p| w.buildings.iter().find(|b| b.player == Some(p)).map(|b| (b.x, b.y))).unwrap_or((0, 0));
    let mut nearest: Option<(i32, usize)> = None;
    for bi in 0..w.buildings.len() {
        let (owner, x, y) = (w.buildings[bi].player, w.buildings[bi].x, w.buildings[bi].y);
        if owner.is_none() || owner == me {
            continue;
        }
        let d = chebyshev((x, y), mine);
        if nearest.is_none_or(|n| d < n.0) {
            nearest = Some((d, bi));
        }
        // a ring 4 tiles out from the igloo (it is 4 x 4, its door top left)
        let (cx, cy) = (x + 2, y + 2);
        let r = 6;
        for i in -r..=r {
            for (px, py) in [(cx + i, cy - r), (cx + i, cy + r), (cx - r, cy + i), (cx + r, cy + i)] {
                let face = ((px - cx).signum() * ((px - cx).abs() == r) as i32, (py - cy).signum() * ((py - cy).abs() == r) as i32);
                test_build(w, owner, &[(px, py)], face);
            }
        }
    }
    if let Some((_, bi)) = nearest {
        let door = (w.buildings[bi].x, w.buildings[bi].y);
        let sb: Vec<usize> = (0..w.units.len()).filter(|&u| w.igloo_player(u) == me && w.units[u].kind == UnitKind::Snowballer).collect();
        let n = sb.len();
        for u in sb {
            crate::unit::set_job(w, u, door, false, n);
        }
        crate::ctrl::look_at(w, (door.0 * 32) as f64, (door.1 * 32) as f64);
        println!("WALLTEST target igloo {} at {:?}, mine at {:?}, walls {}", bi, door, mine, w.walls.iter().filter(|s| s.alive).count());
    }
}

/// (test hook) A ring of two layers (a tile apart) planned round my igloo,
/// every worker of mine sent to build it; then, every 5 s, how far it got
/// and how many of my penguins are shut in somewhere small.
pub fn test_rings(w: &mut World, elapsed: u32) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(2000);
    if elapsed < NEXT.load(Ordering::Relaxed) {
        return;
    }
    let first = NEXT.swap(elapsed + 5000, Ordering::Relaxed) == 2000;
    let me = w.me;
    let Some(b) = (0..w.buildings.len()).find(|&b| w.buildings[b].player == me && me.is_some()) else { return };
    let (cx, cy) = (w.buildings[b].x + 2, w.buildings[b].y + 2);
    if first {
        let workers: Vec<usize> = (0..w.units.len()).filter(|&u| w.igloo_player(u) == me && w.units[u].kind == UnitKind::Worker).collect();
        for r in [7, 9] {
            for (a, b2, face) in [((cx - r, cy - r), (cx + r, cy - r), (0, -1)), ((cx + r, cy - r), (cx + r, cy + r), (1, 0)), ((cx + r, cy + r), (cx - r, cy + r), (0, 1)), ((cx - r, cy + r), (cx - r, cy - r), (-1, 0))] {
                plan(w, me, a, b2, face, &workers);
            }
        }
        println!("RINGTEST {} tiles planned, {} workers", w.walls.iter().filter(|s| s.alive).count(), workers.len());
        crate::ctrl::look_at(w, (cx * 32) as f64, ((cy - 6) * 32) as f64);
        return;
    }
    let door = (w.buildings[b].x, w.buildings[b].y);
    let mine: Vec<usize> = (0..w.units.len()).filter(|&u| w.igloo_player(u) == me && w.units[u].state != State::InBuilding).collect();
    let off: Vec<usize> = mine.iter().copied().filter(|&u| trapped(w, (w.units[u].x, w.units[u].y), Some(door))).collect();
    // (between the two layers, or shut out of the ring)
    let gap = off.iter().filter(|&&u| chebyshev((w.units[u].x, w.units[u].y), (cx, cy)) == 8).count();
    let workers = off.iter().filter(|&&u| w.units[u].kind == UnitKind::Worker).count();
    let built = w.walls.iter().filter(|s| s.built() && chebyshev((s.x, s.y), (cx, cy)) <= 9).count();
    println!("RINGTEST t={} ring built {} shut in: {} of {} ({} between the layers, {} workers)", elapsed, built, off.len(), mine.len(), gap, workers);
    if std::env::var("SNOWBALLZ_RING_TEST").is_ok_and(|v| v == "2") {
        for s in w.walls.iter().filter(|s| s.alive && !s.built() && chebyshev((s.x, s.y), (cx, cy)) <= 9) {
            let on = w.units.iter().filter(|u| u.build_wall.is_some_and(|i| (w.walls[i].x, w.walls[i].y) == (s.x, s.y))).count();
            println!("RINGTEST   unfinished {:?} work {} held {:?} workers on it {}", (s.x - cx, s.y - cy), s.work, s.held_at.map(|t| w.now().wrapping_sub(t)), on);
        }
        for &u in &off {
            let un = &w.units[u];
            println!("RINGTEST   unit {} {:?} at {:?} (from the middle {:?}) {:?} job={:?} spot={:?} target={:?}", u, un.kind, (un.x, un.y), (un.x - cx, un.y - cy), un.state, un.build_wall.map(|i| (w.walls[i].x - cx, w.walls[i].y - cy, w.walls[i].built())), un.wall_spot.map(|p| (p.0 - cx, p.1 - cy)), un.target_pos.map(|p| (p.0 - cx, p.1 - cy)));
        }
    }
}

// -- drawing ---------------------------------------------------------------------------

const CELL: i32 = 64;
/// (the sheet's rows)
const ROW_BRICK_FULL: i32 = 2;
const ROW_BRICK_DAMAGED: i32 = 3;
const ROW_ICE: i32 = 4;
const ROW_ICE_DAMAGED: i32 = 5;
const ROWS: i32 = 6;
/// the arms' columns: towards E, SE, S, SW, W, NW, N, NE (8 more: the
/// same reaching a little past the middle, for corners)
const ARMS: [(i32, i32); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];

/// The front's marks: planned walls, and finished ones.
const FRONT_PLAN: [f32; 4] = [1.0, 0.62, 0.3, 0.95];
const FRONT_MARK: [f32; 4] = [1.0, 0.55, 0.28, 0.5];

fn piece(row: i32, col: i32) -> crate::gfx::Tex {
    // (y counted from the bottom; textures are padded at the top)
    let sheet = crate::gfx::texture_sized("data/walls.png", 1024);
    sheet.sub(col * CELL, (ROWS - 1 - row) * CELL, CELL, CELL)
}

/// The middle of a tile's ground on the screen.
fn ground(w: &World, x: i32, y: i32) -> (f64, f64) {
    ((x * 32 + 16) as f64, (y * 32 + 22) as f64 - w.elevation(x, y) * ELEV_MULT)
}

/// Queue one wall tile's pieces: an arm towards each wall tile next to it
/// (a lone tile: a short stretch across its face).  The arms of a straight
/// run meet exactly in the middle; at corners and ends of joins they reach
/// a little past it, so the corner is closed.
#[allow(clippy::too_many_arguments)]
fn push_tile(w: &mut World, x: i32, y: i32, face: (i32, i32), row: i32, color: [f32; 4], links: &dyn Fn((i32, i32)) -> bool, shake: f64) {
    let (cx, cy) = ground(w, x, y);
    let (dx0, dy0) = (cx - 32.0 + shake, cy - 40.0);
    let key = (1, cy + 10.0 - 0.5, -cx);
    let mut arms: Vec<usize> = Vec::new();
    for (i, d) in ARMS.iter().enumerate() {
        if !links((x + d.0, y + d.1)) {
            continue;
        }
        // (no diagonal where a straight side gets there)
        if d.0 != 0 && d.1 != 0 && (links((x + d.0, y)) || links((x, y + d.1))) {
            continue;
        }
        arms.push(i);
    }
    if arms.is_empty() {
        // across the way it faces
        let along = (-face.1, face.0);
        let i = ARMS.iter().position(|&d| d == along).unwrap_or(0);
        arms = vec![i, (i + 4) % 8];
    }
    arms.sort_unstable();
    let straight = arms.len() == 1 || (arms.len() == 2 && arms[1] == arms[0] + 4);
    let extra = if straight { 0 } else { 8 };
    // the far arms first, then the near ones
    arms.sort_by_key(|&i| ARMS[i].1);
    for i in arms {
        let item = DrawItem::Tex { tex: piece(row, i as i32 + extra), x: dx0, y: dy0, color };
        w.draw_buffer.push(Rendered { key, item });
    }
}

/// Queue a chevron on the front of a wall tile (pointing out of it).
fn push_front(w: &mut World, x: i32, y: i32, face: (i32, i32), color: [f32; 4], size: f64) {
    let (cx, cy) = ground(w, x, y);
    let n = ((face.0 * face.0 + face.1 * face.1) as f64).sqrt().max(1.0);
    let (fx, fy) = (face.0 as f64 / n, face.1 as f64 / n);
    // (on the ground, squashed like the view)
    let (bx, by) = (cx + fx * 15.0, cy + fy * 9.0);
    let tip = (bx + fx * size, by + fy * size * 0.6);
    let (px, py) = (-fy * size, fx * size * 0.6);
    let key = (1, cy + 10.0 - 0.45 + fy * 8.0, -cx);
    for wing in [(bx + px, by + py), (bx - px, by - py)] {
        w.draw_buffer.push(Rendered { key, item: DrawItem::Line { from: wing, to: tip, width: 2.2, color } });
    }
}

/// Queue the walls in view (and the one being planned) for drawing.
pub fn draw(w: &mut World, view: (f64, f64, f64, f64)) {
    let (vx, vy, vw, vh) = view;
    let now = w.now();
    for wi in 0..w.walls.len() {
        let s = w.walls[wi].clone();
        if !s.alive {
            continue;
        }
        let (cx, cy) = ground(w, s.x, s.y);
        if cx + 48.0 < vx || cx - 48.0 > vx + vw || cy + 48.0 < vy || cy - 48.0 > vy + vh {
            continue;
        }
        let walls = &w.walls;
        let tiles = &w.tiles;
        let size = w.size;
        let link = move |p: (i32, i32)| -> bool {
            if p.0 < 0 || p.1 < 0 || p.0 >= size.0 || p.1 >= size.1 {
                return false;
            }
            tiles[(p.1 * size.0 + p.0) as usize].wall.is_some_and(|i| walls[i].alive)
        };
        let links: Vec<bool> = ARMS.iter().map(|d| link((s.x + d.0, s.y + d.1))).collect();
        let around = |p: (i32, i32)| ARMS.iter().position(|d| (s.x + d.0, s.y + d.1) == p).is_some_and(|i| links[i]);
        let shake = match s.hit_at {
            Some(t) if now.wrapping_sub(t) < 240 => if (now / 40).is_multiple_of(2) { 1.0 } else { -1.0 },
            _ => 0.0,
        };
        if !s.built() {
            let ghost = [0.75, 0.85, 1.0];
            if s.work == 0 {
                // planned: a faint outline
                push_tile(w, s.x, s.y, s.face, ROW_BRICK_FULL, [ghost[0], ghost[1], ghost[2], 0.38], &around, 0.0);
            } else {
                let rows = ((s.progress() * 3.0).ceil() as i32).clamp(1, 3);
                // the rest still to come, faintly
                if rows < 3 {
                    push_tile(w, s.x, s.y, s.face, ROW_BRICK_FULL, [ghost[0], ghost[1], ghost[2], 0.25], &around, 0.0);
                }
                push_tile(w, s.x, s.y, s.face, rows - 1, [1.0; 4], &around, 0.0);
            }
            push_front(w, s.x, s.y, s.face, [FRONT_PLAN[0], FRONT_PLAN[1], FRONT_PLAN[2], 0.6], 6.0);
            continue;
        }
        let half = s.hp * 2 <= s.max_hp();
        let row = match (s.ice, half) {
            (true, false) => ROW_ICE,
            (true, true) => ROW_ICE_DAMAGED,
            (false, false) => ROW_BRICK_FULL,
            (false, true) => ROW_BRICK_DAMAGED,
        };
        // (being taken down: it fades)
        let a = s.dismantle.map(|d| 1.0 - 0.55 * (d as f32 / DISMANTLE_MS as f32)).unwrap_or(1.0);
        push_tile(w, s.x, s.y, s.face, row, [1.0, 1.0, 1.0, a], &around, shake);
        if let Some(u) = s.upgrade {
            // the ice coming up over the bricks
            let a = 0.2 + 0.7 * (u as f32 / UPGRADE_MS as f32);
            push_tile(w, s.x, s.y, s.face, ROW_ICE, [1.0, 1.0, 1.0, a], &around, shake);
        }
        push_front(w, s.x, s.y, s.face, FRONT_MARK, 5.0);
    }
    draw_plan(w);
}

/// The tile under the mouse, and the mouse in tiles.
fn mouse_tile(w: &World) -> ((i32, i32), (f64, f64)) {
    let (x, y) = crate::gfx::mouse_pos();
    let (sx, sy) = (x as f64 / w.view.zoom, y as f64 / w.view.zoom);
    (w.canvas_to_map(sx, sy), ((w.view.x + sx) / 32.0, (w.view.y + sy) / 32.0))
}

/// A wall being planned: its tiles, whether each fits, and the way it faces.
pub type Plan = (Vec<((i32, i32), bool)>, (i32, i32));

/// The wall being planned (B).
pub fn planned(w: &World) -> Option<Plan> {
    let d = w.wall_drag.filter(|_| w.wall_mode == Some(WallMode::Build))?;
    let (_, m) = mouse_tile(w);
    let tiles = line(d.start, d.end);
    let face = if d.fixed { face_towards(d.start, d.end, m) } else { face_towards(d.start, d.end, (m.0, m.1 + 1.0)) };
    Some((tiles.into_iter().map(|(x, y)| ((x, y), can_place(w, x, y))).collect(), face))
}

/// Planning: the wall being dragged out (green where it fits, red where
/// it doesn't) with its front, or the tiles a box takes in (U, T).
fn draw_plan(w: &mut World) {
    let Some(mode) = w.wall_mode else { return };
    let (c, _) = mouse_tile(w);
    match mode {
        WallMode::Build => {
            let (tiles, face, fixed) = match planned(w) {
                Some((t, f)) => (t, f, w.wall_drag.is_some_and(|d| d.fixed)),
                // (not dragging yet: the tile under the mouse)
                None => (vec![(c, can_place(w, c.0, c.1))], (0, 1), false),
            };
            let all: Vec<(i32, i32)> = tiles.iter().map(|t| t.0).collect();
            for &((x, y), fits) in &tiles {
                let col = if fits { [0.55, 1.0, 0.6, 0.6] } else { [1.0, 0.2, 0.15, 0.6] };
                let l: Vec<(i32, i32)> = ARMS.iter().map(|d| (x + d.0, y + d.1)).filter(|p| all.contains(p)).collect();
                push_tile(w, x, y, face, ROW_BRICK_FULL, col, &|p| l.contains(&p), 0.0);
                if fixed && fits {
                    push_front(w, x, y, face, FRONT_PLAN, 8.0);
                }
            }
        }
        WallMode::Ice | WallMode::Dismantle => {
            let picked = match w.wall_drag {
                Some(d) => in_box(w, d.start, d.end),
                None => pick(w, c).into_iter().collect(),
            };
            let (good, col, row) = if mode == WallMode::Ice {
                (upgradable(w, &picked), [0.7, 0.95, 1.0, 0.75], ROW_ICE)
            } else {
                (removable(w, &picked), [1.0, 0.45, 0.35, 0.7], ROW_BRICK_DAMAGED)
            };
            for wi in good {
                let (x, y, face) = (w.walls[wi].x, w.walls[wi].y, w.walls[wi].face);
                let l: Vec<(i32, i32)> = ARMS.iter().map(|d| (x + d.0, y + d.1)).filter(|&p| at(w, p.0, p.1).is_some()).collect();
                push_tile(w, x, y, face, row, col, &|p| l.contains(&p), 0.0);
            }
        }
        // (drawn by `tower::draw_labels`)
        WallMode::Tower | WallMode::Hall(_) => {}
    }
}

/// The box being dragged (U, T), in map pixels: (x, y, width, height).
pub fn drag_box(w: &World) -> Option<(f64, f64, f64, f64)> {
    let d = w.wall_drag.filter(|_| matches!(w.wall_mode, Some(WallMode::Ice | WallMode::Dismantle)))?;
    let (x0, x1) = (d.start.0.min(d.end.0), d.start.0.max(d.end.0));
    let (y0, y1) = (d.start.1.min(d.end.1), d.start.1.max(d.end.1));
    Some(((x0 * 32) as f64, (y0 * 32) as f64, ((x1 - x0 + 1) * 32) as f64, ((y1 - y0 + 1) * 32) as f64))
}

/// Progress and damage bars over the walls (after the sprites).
pub fn draw_bars(w: &World, view: (f64, f64, f64, f64)) {
    let (vx, vy, vw, vh) = view;
    for s in w.walls.iter() {
        if !s.alive {
            continue;
        }
        let (cx, cy) = ground(w, s.x, s.y);
        if cx + 32.0 < vx || cx - 32.0 > vx + vw || cy + 32.0 < vy || cy - 32.0 > vy + vh {
            continue;
        }
        let (frac, color) = if !s.built() {
            if s.work == 0 {
                continue;
            }
            (s.progress(), [0.95, 0.97, 1.0, 1.0])
        } else if s.dismantle.is_some() {
            (1.0 - s.progress(), [1.0, 0.5, 0.35, 1.0])
        } else if s.upgrade.is_some() {
            (s.progress(), [0.45, 0.85, 1.0, 1.0])
        } else if s.hp < s.max_hp() {
            let f = s.hp as f64 / s.max_hp() as f64;
            (f, [(1.0 - f as f32) * 1.6, f as f32 * 1.4, 0.15, 1.0])
        } else {
            continue;
        };
        let bw = 22.0;
        let (bx, by) = (cx - bw / 2.0, cy - 30.0);
        crate::gfx::fill_rect(bx - 1.0, by - 1.0, bw + 2.0, 5.0, Some([0.07, 0.09, 0.16, 0.8]));
        crate::gfx::fill_rect(bx, by, bw * frac.clamp(0.0, 1.0), 3.0, Some(color));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_is_one_line_whichever_way_it_lies() {
        for rot in 0..ROTATIONS.len() {
            let t = piece_tiles((10, 10), rot);
            assert_eq!(t.len(), PIECE_TILES);
            assert!(t.contains(&(10, 10)));
            // (and it is one straight line from end to end)
            assert_eq!(line(t[0], t[t.len() - 1]), t);
        }
        assert_eq!(piece_tiles((0, 0), 0)[0], (-3, 0));
        assert_eq!(piece_tiles((0, 0), 5), piece_tiles((0, 0), 1));
    }

    #[test]
    fn lines_snap_to_eight_directions() {
        assert_eq!(line((0, 0), (5, 1)), vec![(0, 0), (1, 0), (2, 0), (3, 0), (4, 0), (5, 0)]);
        assert_eq!(line((0, 0), (1, -4)), vec![(0, 0), (0, -1), (0, -2), (0, -3), (0, -4)]);
        assert_eq!(line((2, 2), (5, 4)), vec![(2, 2), (3, 3), (4, 4), (5, 5)]);
        assert_eq!(line((0, 0), (0, 0)), vec![(0, 0)]);
        assert_eq!(line((0, 0), (80, 0)).len(), MAX_LINE);
    }

    #[test]
    fn the_front_faces_the_mouse() {
        // an east-west wall: north or south of it
        assert_eq!(face_towards((0, 5), (6, 5), (3.0, 1.0)), (0, -1));
        assert_eq!(face_towards((0, 5), (6, 5), (3.0, 9.0)), (0, 1));
        // a north-south wall: east or west
        assert_eq!(face_towards((4, 0), (4, 6), (9.0, 3.0)), (1, 0));
        assert_eq!(face_towards((4, 0), (4, 6), (0.0, 3.0)), (-1, 0));
        // a diagonal wall faces diagonally
        let f = face_towards((0, 0), (5, 5), (5.0, 0.0));
        assert_eq!(f, (1, -1));
        // a single tile: towards the mouse
        assert_eq!(face_towards((3, 3), (3, 3), (3.5, 10.0)), (0, 1));
    }

    #[test]
    fn front_and_back() {
        let mut s = Wall::new(10, 10, (0, 1), None);
        s.alive = true;
        s.work = BUILD_MS;
        assert!(s.in_front((10, 14)));
        assert!(s.in_front((7, 11)));
        assert!(!s.in_front((10, 6)));
        // (in line with it: not in front)
        assert!(!s.in_front((14, 10)));
        s.face = (1, -1);
        assert!(s.in_front((11, 10)));
        assert!(s.in_front((10, 9)));
        assert!(!s.in_front((10, 11)));
    }

    #[test]
    fn ice_upgrade_costs_an_ice_per_eight_tiles() {
        assert_eq!(ice_cost(0), 0);
        assert_eq!(ice_cost(1), 1);
        assert_eq!(ice_cost(8), 1);
        assert_eq!(ice_cost(9), 2);
    }
}
