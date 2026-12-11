//! Towers: workers build one (fish, snow and ice, then `BUILD_MS` of
//! work), and 1 to `MAX_INSIDE` snowballers are put on top.  Up there they
//! throw like with the range power-up (further, and right on target; no
//! power-up picture over them), make snowballs in half the time, and
//! penguins on the ground can't hit them (other towers' penguins can).
//!
//! Taking a tower: enemy snowballers go up it too, and everybody on the
//! deck fights (snowballs on the deck hit only who they are thrown at).
//! The frozen drop off, the too cold climb down; the last team left up
//! there has the tower.

use crate::net::Msg;
use crate::world::*;

/// It stands on SIZE x SIZE tiles (`x`, `y` is the top left one).
pub const SIZE: i32 = 2;
/// The work it takes: one worker this long, two half as long and so on
/// (like walls: each worker at it adds its time).
pub const BUILD_MS: u32 = 120_000;
/// What it costs, paid when it is placed.
pub const COST: [(ResKind, i32); 3] = [(ResKind::Fish, 20), (ResKind::Snow, 35), (ResKind::Ice, 15)];
/// The snowballers of a team on top, at most (the owner's, or each
/// invading team's).
pub const MAX_INSIDE: usize = 3;
/// (host) the building's progress is sent this often
const SYNC_MS: u32 = 500;

/// Where its picture goes from its top left tile (old pixels; the same
/// camera as the igloo's, the tower's foot in the middle of its tiles).
const PIC_X: f64 = -34.0;
const PIC_Y: f64 = -118.0;
/// The part of the picture that is the tower (for clicks).
const PIC_BODY: (f64, f64, f64, f64) = (30.0, 6.0, 102.0, 172.0);
/// The deck (the yellow planks round the top: a disc), in the picture: its
/// middle and half widths (render_tower_parts.py measures them).  Places
/// on it are (u, v) inside the unit circle: u to the right, v to the front.
const DECK: (f64, f64, f64, f64) = (66.8, 63.6, 40.8, 28.9);
/// The pillars holding the roof up, standing on the deck: (u, v) of each
/// one's foot and its half width (render_tower_parts.py); each is drawn
/// again from data/towerpillars.png, so it hides a penguin behind it.
const PILLARS: [(f64, f64, f64); 7] = [
    (-0.617, -0.483, 0.114),
    (0.044, -0.746, 0.087),
    (0.561, -0.463, 0.114),
    (0.795, 0.024, 0.087),
    (-0.766, 0.174, 0.112),
    (0.457, 0.656, 0.102),
    (-0.249, 0.736, 0.104),
];
/// How far a penguin keeps from a pillar (besides its half width), from
/// the deck's edge, and from the others' places.
const PILLAR_GAP: f64 = 0.16;
const DECK_EDGE: f64 = 0.88;
const PLACE_GAP: f64 = 0.35;
/// The hatch in the middle of the deck (under the roof, out of sight):
/// penguins climb up and down through it.
const HATCH: (f64, f64) = (0.0, 0.0);
/// The front of the deck, from here on (v): out from under the eaves,
/// where they are seen, and throw from.
const DECK_FRONT_V: f64 = 0.4;
/// How often a stroll ends at the front (else anywhere on the deck).
const FRONT_CHANCE: f64 = 0.75;
/// The roof is drawn again this much in front of the tower, over the
/// penguins on the deck (they and the pillars are 0.1..0.2 in front).
const ROOF_DEPTH: f64 = 0.3;
/// How solid that roof is over them.
const ROOF_ALPHA: f32 = 0.55;
/// The climb up (or down) inside, out of sight.
pub const CLIMB_MS: u32 = 700;
/// How long they stand about between strolls on the deck.
const DECK_REST_MS: (i32, i32) = (1500, 5000);

/// A penguin on a tower's deck, as drawn (every game works it out itself
/// from the same rules; only going up and coming down are sent).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum DeckPhase {
    /// not on a tower
    #[default]
    Off,
    /// climbing up inside (not drawn), since `since`
    Climbing,
    /// on the deck
    On,
    /// walking to the hatch to climb down; then not drawn
    Leaving,
    /// gone down inside (not drawn), until it comes out at the foot
    Gone,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Deck {
    pub phase: DeckPhase,
    pub since: u32,
    /// where it is on the deck and where it is walking to: (u, v)
    pub pos: (f64, f64),
    pub target: (f64, f64),
    pub rest_until: u32,
    pub walking: bool,
    pub last: u32,
}

pub struct Tower {
    pub x: i32,
    pub y: i32,
    pub owner: Option<Pid>,
    /// work done (ms); finished at BUILD_MS
    pub work: u32,
    pub alive: bool,
    /// the snowballers on top, in the order they went in
    pub inside: Vec<usize>,
    dirty: bool,
    urgent: bool,
    sent_at: u32,
}

impl Tower {
    fn new(x: i32, y: i32, owner: Option<Pid>) -> Tower {
        Tower { x, y, owner, work: 0, alive: true, inside: Vec::new(), dirty: true, urgent: true, sent_at: 0 }
    }

    pub fn built(&self) -> bool {
        self.work >= BUILD_MS
    }

    pub fn tiles(&self) -> Vec<(i32, i32)> {
        (0..SIZE).flat_map(|dy| (0..SIZE).map(move |dx| (self.x + dx, self.y + dy))).collect()
    }

    /// The tiles right round it (the bottom row first: its way in and out).
    pub fn ring(&self) -> Vec<(i32, i32)> {
        let (x0, y0, x1, y1) = (self.x - 1, self.y - 1, self.x + SIZE, self.y + SIZE);
        let mut out: Vec<(i32, i32)> = (x0..=x1).map(|x| (x, y1)).collect();
        for y in (y0..y1).rev() {
            out.push((x0, y));
            out.push((x1, y));
        }
        out.extend((x0 + 1..x1).map(|x| (x, y0)));
        out
    }

    /// Right next to it (outside)?
    pub fn next_to(&self, p: (i32, i32)) -> bool {
        let dx = (self.x - p.0).max(p.0 - (self.x + SIZE - 1));
        let dy = (self.y - p.1).max(p.1 - (self.y + SIZE - 1));
        dx.max(dy) == 1
    }

    fn touch(&mut self, urgent: bool) {
        self.dirty = true;
        self.urgent |= urgent;
    }
}

// -- queries -----------------------------------------------------------------------

/// The tower standing (or going up) on this tile.
pub fn at(w: &World, x: i32, y: i32) -> Option<usize> {
    w.tile(x, y).and_then(|t| t.tower).filter(|&i| w.towers[i].alive)
}

/// A tower stands (or goes up) on this tile: nobody walks onto it.
pub fn blocks(w: &World, ti: usize) -> bool {
    w.tiles[ti].tower.is_some_and(|i| w.towers[i].alive)
}

/// Can `thrower` throw at `target` (or hit it)?  Penguins up on a tower
/// are out of reach from the ground; from a tower - another one, or the
/// same deck in a fight - they can be hit (not while climbing inside).
pub fn can_hit(w: &World, thrower: Option<usize>, target: usize) -> bool {
    // (in class at a school: nobody can)
    if w.units[target].in_hall.is_some() {
        return false;
    }
    if w.units[target].tower.is_none() {
        return true;
    }
    !hidden(w, target) && thrower.and_then(|t| w.units[t].tower).is_some()
}

/// Two teams that aren't allies are on this tower's deck: they fight.
pub fn fighting(w: &World, ti: usize) -> bool {
    let teams: Vec<Option<Pid>> = w.towers[ti].inside.iter().filter(|&&u| !w.units[u].tower_leaving).map(|&u| w.igloo_player(u)).collect();
    teams.iter().any(|&a| teams.iter().any(|&b| a != b && !crate::alliance::allied(w, a, b)))
}

/// A snowball landing on a tower (thrown from one at a penguin on it) hits
/// only that penguin: the others up there are not near it the way the
/// tiles say.  None: not on a tower.
pub fn deck_landing(w: &World, end_tile: usize, target: Option<usize>) -> Option<Option<usize>> {
    let ti = w.tiles[end_tile].tower?;
    Some(target.filter(|&t| w.units[t].tower == Some(ti)))
}

/// All of this in a player's igloos.
pub fn stock(w: &World, p: Pid, kind: ResKind) -> i32 {
    (0..w.buildings.len()).filter(|&b| w.buildings[b].player == Some(p)).map(|b| w.num_storage(b, kind)).sum()
}

/// What a player still needs for a tower ("" if it has it all).
pub fn missing(w: &World, p: Pid) -> String {
    let parts: Vec<String> = COST.iter().filter(|&&(k, n)| stock(w, p, k) < n).map(|&(k, n)| format!("{} {}", n - stock(w, p, k), k.name())).collect();
    parts.join(", ")
}

pub fn cost_text() -> String {
    COST.iter().map(|&(k, n)| format!("{} {}", n, k.name())).collect::<Vec<_>>().join(", ")
}

/// Can a tower go up with its top left tile here?
pub fn can_place(w: &World, x: i32, y: i32) -> bool {
    for dy in 0..SIZE {
        for dx in 0..SIZE {
            let Some(ti) = w.tile_index(x + dx, y + dy) else { return false };
            let t = &w.tiles[ti];
            if t.building.is_some() || t.resource.is_some() || t.wall.is_some_and(|i| w.walls[i].alive) || blocks(w, ti) || crate::hall::at(w, x + dx, y + dy).is_some() {
                return false;
            }
            if w.dmos.iter().any(|o| o.obstruction && o.position == (x + dx, y + dy)) {
                return false;
            }
        }
    }
    // not on (or by) an igloo door, nor right against an igloo or another tower
    let clear = crate::wall::DOOR_CLEAR;
    if w.buildings.iter().any(|b| (b.x - x).abs() <= clear + 1 && (b.y - y).abs() <= clear + 1) {
        return false;
    }
    let probe = Tower::new(x, y, None);
    !probe.ring().iter().any(|&(rx, ry)| w.tile(rx, ry).is_some_and(|t| t.building.is_some() || t.tower.is_some_and(|i| w.towers[i].alive)) || crate::hall::at(w, rx, ry).is_some())
}

/// The top left tile of a tower placed with the mouse at map pixel `m`
/// (its foot under the mouse).
pub fn origin_at(m: (f64, f64)) -> (i32, i32) {
    (((m.0 - 32.0) / 32.0).round() as i32, ((m.1 - 40.0) / 32.0).round() as i32)
}

fn pic_xy(w: &World, t: &Tower) -> (f64, f64) {
    ((t.x * 32) as f64 + PIC_X, (t.y * 32) as f64 + PIC_Y - w.elevation(t.x, t.y) * ELEV_MULT)
}

/// Its picture's depth: just in front of a penguin on its bottom row.
fn depth(w: &World, t: &Tower) -> f64 {
    ((t.y + SIZE) * 32) as f64 + 0.5 - w.elevation(t.x, t.y) * ELEV_MULT
}

/// The tower whose picture is at map pixel `p`.
pub fn pick(w: &World, p: (f64, f64)) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (i, t) in w.towers.iter().enumerate() {
        if !t.alive {
            continue;
        }
        let (x, y) = pic_xy(w, t);
        let (l, top, r, b) = PIC_BODY;
        if p.0 >= x + l && p.0 < x + r && p.1 >= y + top && p.1 < y + b {
            let d = depth(w, t);
            if best.is_none_or(|(_, bd)| d > bd) {
                best = Some((i, d));
            }
        }
    }
    best.map(|b| b.0)
}

fn deck_feet(w: &World, t: &Tower, (u, v): (f64, f64)) -> (f64, f64) {
    let (x, y) = pic_xy(w, t);
    let (cx, cy, rx, ry) = DECK;
    (x + cx + rx * u, y + cy + ry * v)
}

/// The depth of something standing at `v` on a tower's deck: in front of
/// the tower, the front ones in front of the back ones, all under the roof.
fn deck_depth(w: &World, t: &Tower, v: f64) -> f64 {
    depth(w, t) + 0.15 + v.clamp(-1.0, 1.0) * 0.05
}

/// Where a penguin up on a tower is drawn (its sprite's top left).
pub fn sprite_pos(w: &World, ui: usize) -> Option<(f64, f64)> {
    let ti = w.units[ui].tower?;
    let (fx, fy) = deck_feet(w, &w.towers[ti], w.units[ui].deck.pos);
    Some((fx - 16.0, fy - 28.0))
}

/// The depth a penguin up on a tower is drawn at.
pub fn draw_depth(w: &World, ui: usize) -> Option<f64> {
    let ti = w.units[ui].tower?;
    Some(deck_depth(w, &w.towers[ti], w.units[ui].deck.pos.1))
}

/// The foot of a tower's scaffolding, in its picture, and how far round it
/// its builders stand: beside it, behind it and in front of it.
const SCAFFOLD_FOOT: (f64, f64) = (66.0, 156.0);
const BUILD_RING: (f64, f64, f64) = (46.0, 20.0, 24.0);

/// A worker building a tower (packing snow, facing it): where its feet go,
/// on a ring round the foot of the scaffolding (like round a crystal or a
/// wall tile), on the side it works from; and the middle of that ring.
pub fn build_spot(w: &World, u: &Unit) -> Option<((f64, f64), (f64, f64))> {
    let ti = at(w, u.x + u.direction.0, u.y + u.direction.1)?;
    let t = &w.towers[ti];
    if t.built() {
        return None;
    }
    let (px, py) = pic_xy(w, t);
    let centre = (px + SCAFFOLD_FOOT.0, py + SCAFFOLD_FOOT.1);
    // (from the middle of its tiles to the worker's tile)
    let half = SIZE as f64 / 2.0 - 0.5;
    let (vx, vy) = (u.x as f64 - (t.x as f64 + half), u.y as f64 - (t.y as f64 + half));
    let n = (vx * vx + vy * vy).sqrt().max(1e-6);
    let (vx, vy) = (vx / n, vy / n);
    let ry = if vy > 0.0 { BUILD_RING.2 } else { BUILD_RING.1 };
    Some(((centre.0 + vx * BUILD_RING.0, centre.1 + vy * ry), centre))
}

/// Not drawn at all: climbing up or down inside a tower.
pub fn hidden(w: &World, ui: usize) -> bool {
    w.units[ui].tower.is_some() && matches!(w.units[ui].deck.phase, DeckPhase::Climbing | DeckPhase::Gone)
}

/// Out at the front of its tower's deck (seen; it may throw from there).
fn at_front(d: &Deck) -> bool {
    d.phase == DeckPhase::On && d.pos.1 >= DECK_FRONT_V
}

/// Its warmth bar and squad number are drawn (not under the roof).
pub fn extras_shown(w: &World, ui: usize) -> bool {
    w.units[ui].tower.is_none() || (!hidden(w, ui) && w.units[ui].deck.pos.1 >= DECK_FRONT_V)
}

/// Is it walking about the deck (drawn walking)?
pub fn deck_walking(w: &World, ui: usize) -> bool {
    w.units[ui].tower.is_some() && w.units[ui].deck.walking
}

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// How near the way from `a` to `b` comes to point `p`.
fn seg_dist(a: (f64, f64), b: (f64, f64), p: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l = dx * dx + dy * dy;
    let t = if l < 1e-9 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l).clamp(0.0, 1.0) };
    dist((a.0 + dx * t, a.1 + dy * t), p)
}

/// Can a penguin walk straight from `a` to `b` on the deck (past no pillar)?
fn clear_way(a: (f64, f64), b: (f64, f64)) -> bool {
    PILLARS.iter().all(|&(u, v, r)| seg_dist(a, b, (u, v)) >= r + PILLAR_GAP)
}

/// Deck units (u, v) per ms walking (on the screen, at walking speed).
fn deck_speed(w: &World, ui: usize) -> f64 {
    let (_, _, rx, ry) = DECK;
    (32.0 / crate::unit::walk_speed(w, ui).max(1.0)) / ((rx + ry) / 2.0)
}

/// How long walking from `p` to the hatch takes (ms).
fn walk_to_hatch_ms(w: &World, ui: usize, p: (f64, f64)) -> u32 {
    (dist(p, HATCH) / deck_speed(w, ui)) as u32
}

/// (every frame, every game) A penguin on a tower: climbing up through the
/// hatch out of sight, strolling about the deck (round the pillars, mostly
/// to the front) and standing about, walking back to the hatch to climb
/// down.  Its sprite stays there.
pub fn animate_on_top(w: &mut World, ui: usize) {
    let now = w.now();
    let Some(ti) = w.units[ui].tower else {
        w.units[ui].deck = Deck::default();
        return;
    };
    let mut d = w.units[ui].deck;
    let dt = if d.phase == DeckPhase::Off { 0 } else { now.wrapping_sub(d.last).min(200) };
    d.last = now;
    let leaving = w.units[ui].tower_leaving;
    match d.phase {
        DeckPhase::Off => {
            d = Deck { phase: DeckPhase::Climbing, since: now, pos: HATCH, target: HATCH, rest_until: 0, walking: false, last: now };
        }
        DeckPhase::Climbing => {
            if now.wrapping_sub(d.since) >= CLIMB_MS {
                d.phase = DeckPhase::On;
                d.target = free_place(w, ti, ui, HATCH, true);
            }
        }
        DeckPhase::On | DeckPhase::Leaving => {
            if leaving && d.phase == DeckPhase::On {
                d.phase = DeckPhase::Leaving;
                d.target = HATCH;
            }
            // (standing still to make snowballs and throw - at the front)
            let busy = matches!(w.units[ui].state, State::Throwing | State::GettingSnowball) && !leaving && (at_front(&d) || (d.phase == DeckPhase::On && fighting(w, ti)));
            let gap = dist(d.pos, d.target);
            if busy || gap < 1e-3 {
                d.walking = false;
                if d.phase == DeckPhase::Leaving && gap < 1e-3 {
                    d.phase = DeckPhase::Gone;
                    d.since = now;
                } else if !busy && (now.wrapping_sub(d.rest_until) as i32) >= 0 {
                    // stood here a while: off somewhere else on the deck
                    if d.rest_until != 0 {
                        d.target = free_place(w, ti, ui, d.pos, false);
                    }
                    d.rest_until = now.wrapping_add(w.rng.randint(DECK_REST_MS.0, DECK_REST_MS.1) as u32);
                }
            } else {
                let step = (deck_speed(w, ui) * dt as f64).min(gap);
                let (dx, dy) = ((d.target.0 - d.pos.0) / gap, (d.target.1 - d.pos.1) / gap);
                d.pos = (d.pos.0 + dx * step, d.pos.1 + dy * step);
                if step >= gap {
                    d.pos = d.target;
                }
                d.walking = true;
                // facing the way it walks (as seen)
                let (_, _, rx, ry) = DECK;
                let a = (dy * ry).atan2(dx * rx);
                let i = ((a / std::f64::consts::FRAC_PI_4).round() as i32).rem_euclid(8) as usize;
                w.units[ui].direction = DIRECTIONS_BY_ANGLE[i];
            }
        }
        DeckPhase::Gone => {}
    }
    w.units[ui].deck = d;
    // the sprite stays on the deck
    if let Some((x, y)) = sprite_pos(w, ui) {
        let t = crate::gfx::time();
        let u = &mut w.units[ui];
        if (u.sx.get(t), u.sy.get(t)) != (x, y) {
            u.sx = crate::effects::Lerp::fixed(x);
            u.sy = crate::effects::Lerp::fixed(y);
        }
    }
}

/// (the 8 ways a penguin faces, by angle on the screen from "right", in
/// eighths of a turn, y down)
const DIRECTIONS_BY_ANGLE: [(i32, i32); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];

/// A place on the deck to walk to from `from`: straight there past no
/// pillar, not near the others' places, mostly at the front (`front`:
/// only there).
fn free_place(w: &mut World, ti: usize, ui: usize, from: (f64, f64), front: bool) -> (f64, f64) {
    let others: Vec<(f64, f64)> = w.towers[ti].inside.iter().filter(|&&u| u != ui).map(|&u| w.units[u].deck.target).collect();
    let front = front || w.rng.random() < FRONT_CHANCE;
    let mut best = from;
    let mut best_gap = -1.0;
    for _ in 0..40 {
        // (evenly over the disc, or its front)
        let r = w.rng.random().sqrt() * DECK_EDGE;
        let a = w.rng.random() * std::f64::consts::TAU;
        let p = (r * a.cos(), r * a.sin());
        if (front && p.1 < DECK_FRONT_V + 0.05) || !clear_way(from, p) || dist(p, from) < 0.25 {
            continue;
        }
        let gap = others.iter().map(|&o| dist(p, o)).fold(f64::MAX, f64::min);
        if gap > best_gap {
            best = p;
            best_gap = gap;
        }
        if gap > PLACE_GAP {
            break;
        }
    }
    best
}

/// (drawing) A tower's pillars, each at the depth of its foot on the deck.
fn push_pillars(w: &mut World, ti: usize, x: f64, y: f64) {
    let t = &w.towers[ti];
    for (i, &(_, v, _)) in PILLARS.iter().enumerate() {
        let tex = w.tex.tower_pillars[i];
        let key = (1, deck_depth(w, t, v), -x);
        w.draw_buffer.push(Rendered { key, item: DrawItem::Tex { tex, x, y, color: [1.0; 4] } });
    }
}

// -- placing and building ----------------------------------------------------------

/// (host) Put a tower down for `owner`, paid from its igloos, and send its
/// workers among `ids` to build it.
pub fn place(w: &mut World, owner: Option<Pid>, x: i32, y: i32, ids: &[usize]) -> Result<usize, String> {
    let Some(p) = owner else { return Err("no player".into()) };
    if !can_place(w, x, y) {
        return Err("A tower doesn't fit there (it needs 2 x 2 free tiles, away from igloos and other towers)".into());
    }
    let short = missing(w, p);
    if !short.is_empty() {
        return Err(format!("Not enough for a tower ({}): {} more needed", cost_text(), short));
    }
    for &(k, n) in &COST {
        crate::wall::pay(w, p, k, n);
    }
    let ti = w.towers.len();
    w.towers.push(Tower::new(x, y, owner));
    for (tx, ty) in w.towers[ti].tiles() {
        let i = w.tile_index(tx, ty).unwrap();
        w.tiles[i].tower = Some(ti);
    }
    w.wall_version = w.wall_version.wrapping_add(1);
    // penguins standing there step off
    let tiles = w.towers[ti].tiles();
    for u in 0..w.units.len() {
        if tiles.contains(&(w.units[u].x, w.units[u].y)) && w.units[u].tower.is_none() && w.units[u].state != State::InBuilding {
            if let Some(spot) = free_spot(w, ti, u) {
                set_position(w, u, spot);
            }
        }
    }
    for &u in ids {
        if u < w.units.len() && w.units[u].kind == UnitKind::Worker && w.igloo_player(u) == owner && w.units[u].warmth > 0 {
            crate::unit::set_job(w, u, (x, y), false, 1);
        }
    }
    Ok(ti)
}

/// (host) A penguin sent to a tower's tile: a snowballer goes up (an
/// enemy's: to take it), a worker builds it.  False: not a job for it.
pub fn order(w: &mut World, ui: usize, ti: usize) -> bool {
    let t = &w.towers[ti];
    let team = w.igloo_player(ui);
    match w.units[ui].kind {
        UnitKind::Snowballer if t.built() => {
            w.units[ui].go_tower = Some(ti);
            true
        }
        UnitKind::Worker if !t.built() && team == t.owner => {
            w.units[ui].build_tower = Some(ti);
            true
        }
        _ => false,
    }
}

/// The tiles right behind the tower, hidden by it: penguins go in and come
/// out there (none free: anywhere round it).
fn doors(w: &World, ti: usize) -> Vec<(i32, i32)> {
    let t = &w.towers[ti];
    let back: Vec<(i32, i32)> = (0..SIZE).map(|dx| (t.x + dx, t.y - 1)).filter(|&p| open(w, p)).collect();
    if !back.is_empty() {
        return back;
    }
    t.ring().into_iter().filter(|&p| open(w, p)).collect()
}

/// Where a penguin coming down (or stepping off while it is built) stands:
/// a free door (from on top), else a free tile round the tower, the nearest.
fn free_spot(w: &World, ti: usize, ui: usize) -> Option<(i32, i32)> {
    let me = (w.units[ui].x, w.units[ui].y);
    let free = |p: &(i32, i32)| !w.units_around(p.0, p.1).into_iter().any(|o| o != ui && (w.units[o].x, w.units[o].y) == *p && w.units[o].tower.is_none());
    let nearest = |v: Vec<(i32, i32)>| v.into_iter().min_by_key(|p| (p.0 - me.0).pow(2) + (p.1 - me.1).pow(2));
    if w.units[ui].tower.is_some() {
        let d = doors(w, ti);
        if let Some(p) = d.iter().copied().find(free) {
            return Some(p);
        }
        if let Some(&p) = d.first() {
            return Some(p);
        }
    }
    let mut ring = w.towers[ti].ring();
    ring.retain(|&p| open(w, p));
    nearest(ring.iter().copied().filter(free).collect()).or_else(|| nearest(ring))
}

fn open(w: &World, p: (i32, i32)) -> bool {
    let Some(ti) = w.tile_index(p.0, p.1) else { return false };
    let t = &w.tiles[ti];
    !(t.resource.is_some() || crate::wall::solid(w, ti) || blocks(w, ti) || t.building.is_some_and(|b| w.buildings[b].y != p.1))
}

/// (host) Move a penguin right away and tell the players.
pub(crate) fn set_position(w: &mut World, ui: usize, p: (i32, i32)) {
    w.units[ui].x = p.0;
    w.units[ui].y = p.1;
    w.units[ui].moving = false;
    w.units[ui].last_tiles.clear();
    w.units[ui].path.clear();
    crate::unit::update_node(w, ui);
    crate::unit::move_sprites(w, ui, p, p);
    if w.role == Role::Server {
        let u = &w.units[ui];
        let m = Msg::UnitPosition {
            unit_id: ui as u16,
            x: u.x as i16,
            y: u.y as i16,
            dir_x: u.direction.0 as i8,
            dir_y: u.direction.1 as i8,
            state_id: u.state.index(),
            holding_id: ResKind::holding_id(u.holding),
        };
        w.send(m);
        let s = w.units[ui].state;
        w.units[ui].last_state_sent = s;
    }
}

// -- going up and coming down ------------------------------------------------------

/// The penguins really up on a tower (not on their way down).
fn staying(w: &World, ti: usize) -> Vec<usize> {
    w.towers[ti].inside.iter().copied().filter(|&u| !w.units[u].tower_leaving).collect()
}

/// (host) A snowballer at a tower's door goes in (and up), if there is room
/// for its team.
fn enter(w: &mut World, ti: usize, ui: usize) -> bool {
    let team = w.igloo_player(ui);
    let t = &w.towers[ti];
    if !t.alive || !t.built() || team.is_none() {
        return false;
    }
    // (an ally's tower is not to be taken)
    if team != t.owner && crate::alliance::allied(w, team, t.owner) {
        if team == w.me {
            w.notice("That tower is an ally's");
        }
        return false;
    }
    let n = staying(w, ti).into_iter().filter(|&u| w.igloo_player(u) == team).count();
    if n >= MAX_INSIDE {
        if team == w.me {
            w.notice(&format!("No more room up there for us ({} snowballers)", MAX_INSIDE));
        }
        return false;
    }
    let now = w.now();
    let slot = w.towers[ti].inside.len();
    let owner = w.towers[ti].owner;
    if team != owner && w.me.is_some() && owner == w.me && !fighting(w, ti) {
        w.notice("Enemy snowballers are going up our tower: a fight on the deck!");
    }
    w.towers[ti].inside.push(ui);
    w.towers[ti].touch(true);
    {
        let u = &mut w.units[ui];
        u.tower = Some(ti);
        u.tower_since = now;
        u.tower_leaving = false;
        u.tower_leave_at = None;
        u.deck = Deck::default();
        u.go_tower = None;
        u.target_pos = None;
        u.targeted_unit = None;
        u.hunt = None;
        u.run_mode = false;
        u.state = State::Stray;
    }
    // (its place in the tower, for snowballs from other towers)
    let (x, y) = (w.towers[ti].x, w.towers[ti].y);
    let spot = (x + (slot as i32 % SIZE), y + (slot as i32 / SIZE) % SIZE);
    set_position(w, ui, spot);
    send_inside(w, ui);
    true
}

/// (host) A penguin on a tower walks round to the back of the deck and
/// climbs down inside, coming out behind the tower (warmth `chill` from
/// then on, if given).
pub fn request_leave(w: &mut World, ui: usize, chill: Option<i32>) {
    if w.units[ui].tower.is_none() || w.units[ui].tower_leaving {
        return;
    }
    let now = w.now();
    let d = w.units[ui].deck;
    // to the hatch, then the climb down (still climbing up:
    // straight back down)
    let walk = if d.phase == DeckPhase::On { walk_to_hatch_ms(w, ui, d.pos) } else { 0 };
    let u = &mut w.units[ui];
    u.tower_leaving = true;
    u.tower_leave_at = Some(now.wrapping_add(walk + CLIMB_MS));
    u.targeted_unit = None;
    if matches!(u.state, State::GettingSnowball | State::Throwing) {
        u.state = State::Stray;
    }
    if d.phase == DeckPhase::Climbing || d.phase == DeckPhase::Off {
        u.deck.phase = DeckPhase::Gone;
    }
    if let Some(v) = chill {
        if w.units[ui].warmth > v {
            w.set_warmth(ui, v);
        }
    }
    if let Some(ti) = w.units[ui].tower {
        w.towers[ti].touch(true);
    }
    send_inside(w, ui);
}

/// (host) A penguin is off its tower: out at the tower's foot, behind it
/// (warmth `chill`, if given).  Right away: frozen ones fall off; the
/// others come here once they have climbed down (`request_leave`).
pub fn leave(w: &mut World, ui: usize, chill: Option<i32>) {
    let Some(ti) = w.units[ui].tower else { return };
    let spot = free_spot(w, ti, ui);
    w.towers[ti].inside.retain(|&u| u != ui);
    w.towers[ti].touch(true);
    {
        let u = &mut w.units[ui];
        u.tower = None;
        u.tower_leaving = false;
        u.tower_leave_at = None;
        u.deck = Deck::default();
        u.targeted_unit = None;
        if matches!(u.state, State::GettingSnowball | State::Throwing) {
            u.state = State::Stray;
        }
    }
    if let Some(p) = spot {
        // (facing away from the tower)
        w.units[ui].direction = (0, -1);
        set_position(w, ui, p);
    }
    if let Some(v) = chill {
        if w.units[ui].warmth > v {
            w.set_warmth(ui, v);
        }
    }
    send_inside(w, ui);
}

/// (host) The selected penguins on towers come down (and stay by them).
pub fn come_down(w: &mut World, player: Option<Pid>, ids: &[usize]) -> usize {
    let mut n = 0;
    for &u in ids {
        if u < w.units.len() && w.units[u].tower.is_some() && w.igloo_player(u) == player && !w.units[u].tower_leaving {
            request_leave(w, u, None);
            n += 1;
        }
    }
    n
}

/// (host) The tower part of a penguin's brain (see `unit::stray`): up on
/// one, on its way to one, building one.  None: not about towers.
pub fn unit_step(w: &mut World, ui: usize) -> Option<Step> {
    if let Some(ti) = w.units[ui].tower {
        if !w.towers[ti].alive {
            leave(w, ui, None);
            return None;
        }
        if w.units[ui].warmth < 5 && !w.units[ui].tower_leaving {
            // too cold up there: down, and home to warm up
            request_leave(w, ui, None);
        }
        if w.units[ui].tower_leaving {
            // walking round the deck to climb down; down: out behind the tower
            let at = w.units[ui].tower_leave_at.unwrap_or(0);
            if (w.now().wrapping_sub(at) as i32) >= 0 {
                leave(w, ui, None);
                return None;
            }
            return Some(Step::Wait);
        }
        return Some(on_top(w, ui, ti));
    }
    if let Some(ti) = w.units[ui].go_tower {
        let t = &w.towers[ti];
        if w.units[ui].warmth < 5 || !t.alive || !t.built() || w.units[ui].kind != UnitKind::Snowballer {
            w.units[ui].go_tower = None;
            return None;
        }
        let me = (w.units[ui].x, w.units[ui].y);
        let d = doors(w, ti);
        if d.contains(&me) {
            if !enter(w, ti, ui) {
                let u = &mut w.units[ui];
                u.go_tower = None;
                u.target_pos = Some(me);
                u.stray_range = 1;
            }
            return Some(Step::Wait);
        }
        // round to the back, where it goes in out of sight
        let Some(p) = d.into_iter().min_by_key(|p| (p.0 - me.0).pow(2) + (p.1 - me.1).pow(2)) else {
            w.units[ui].go_tower = None;
            return None;
        };
        return Some(crate::unit::find_next_tile_to_pos(w, ui, p.0, p.1));
    }
    if let Some(ti) = w.units[ui].build_tower {
        let t = &w.towers[ti];
        if w.units[ui].warmth < 5 || !t.alive || t.built() {
            let u = &mut w.units[ui];
            u.build_tower = None;
            if u.state == State::Gathering {
                u.state = State::Stray;
            }
            return None;
        }
        let me = (w.units[ui].x, w.units[ui].y);
        if t.next_to(me) {
            let c = (t.x as f64 + SIZE as f64 / 2.0 - 0.5, t.y as f64 + SIZE as f64 / 2.0 - 0.5);
            let now = w.now();
            let u = &mut w.units[ui];
            if u.state != State::Gathering {
                // face the tower, packing snow
                u.state = State::Gathering;
                u.direction = (((c.0 - me.0 as f64).round() as i32).signum(), ((c.1 - me.1 as f64).round() as i32).signum());
                u.counter = now;
                u.last_tiles.clear();
            }
            return Some(Step::Wait);
        }
        if w.units[ui].state == State::Gathering {
            w.units[ui].state = State::Stray;
        }
        let me = (w.units[ui].x, w.units[ui].y);
        let ring = w.towers[ti].ring();
        let p = ring.into_iter().filter(|&p| open(w, p)).min_by_key(|p| (p.0 - me.0).pow(2) + (p.1 - me.1).pow(2)).unwrap_or((w.towers[ti].x, w.towers[ti].y + SIZE));
        return Some(crate::unit::find_next_tile_to_pos(w, ui, p.0, p.1));
    }
    None
}

/// On a tower: make snowballs (in half the time) and throw them at the
/// enemies in range (with the range power-up's reach and aim), the ones on
/// the same deck first - once out on the deck.
fn on_top(w: &mut World, ui: usize, ti: usize) -> Step {
    let now = w.now();
    match w.units[ui].state {
        State::Throwing => {
            if w.units[ui].current_frame < 9 {
                return Step::Wait;
            }
            w.units[ui].state = State::Stray;
            w.units[ui].targeted_unit = None;
        }
        State::GettingSnowball => {
            let cfg = w.unit_cfg(UnitKind::Snowballer);
            let ms = crate::unit::reload_ms(w, ui, cfg.create_snowball_time) / 2;
            if w.units[ui].counter.wrapping_add(ms) > now {
                return Step::Wait;
            }
            w.units[ui].snowballs += 1;
            crate::plugins::fire(w, crate::plugins::Event::PenguinReload(ui));
            w.units[ui].state = State::Stray;
        }
        State::Stray | State::Idle | State::Walking => {}
        _ => w.units[ui].state = State::Stray,
    }
    // (climbing up first; out of a fight, out from under the roof to the
    // front of the deck too: nobody makes snowballs under the roof then)
    let d = w.units[ui].deck;
    let fight = fighting(w, ti);
    if now.wrapping_sub(w.units[ui].tower_since) < CLIMB_MS || d.phase != DeckPhase::On || (!fight && !at_front(&d)) {
        return Step::Wait;
    }
    if w.units[ui].snowballs > 0 {
        let targets = crate::unit::enemies_in_range(w, ui);
        let me = (w.units[ui].x, w.units[ui].y);
        let d = |o: usize| (w.units[o].x - me.0).pow(2) + (w.units[o].y - me.1).pow(2);
        // the enemies on this deck first, then snowballers, the nearest
        let best = targets.iter().copied().min_by_key(|&o| (w.units[o].tower != Some(ti), w.units[o].kind != UnitKind::Snowballer, d(o)));
        if let Some(o) = best {
            crate::unit::throw_snowball(w, ui, o);
            return Step::Wait;
        }
    }
    if w.units[ui].snowballs < crate::plugins::snowballs_kept(w, ui).max(1) {
        w.units[ui].state = State::GettingSnowball;
        w.units[ui].counter = now;
    }
    Step::Wait
}

// -- the host's work every frame -----------------------------------------------------

/// (host) Once a frame: the building goes on (each worker at it adds its
/// time), the penguins on the towers are counted (a tower taken, invaders
/// sent down), and the players hear about the changes.
pub fn tick(w: &mut World) {
    if !w.is_server() || !w.started {
        return;
    }
    let now = w.now();
    let dt = now.wrapping_sub(w.tower_tick_at).min(1000);
    w.tower_tick_at = now;
    for ti in 0..w.towers.len() {
        if !w.towers[ti].alive {
            continue;
        }
        if !w.towers[ti].built() {
            let t = &w.towers[ti];
            let working = (0..w.units.len())
                .filter(|&u| {
                    let un = &w.units[u];
                    un.build_tower == Some(ti) && un.state == State::Gathering && un.warmth > 0 && t.next_to((un.x, un.y))
                })
                .count() as u32;
            if working > 0 {
                let t = &mut w.towers[ti];
                t.work = (t.work + dt * working).min(BUILD_MS);
                let done = t.built();
                t.touch(done);
                if done {
                    for u in 0..w.units.len() {
                        if w.units[u].build_tower == Some(ti) {
                            w.units[u].build_tower = None;
                            if w.units[u].state == State::Gathering {
                                w.units[u].state = State::Stray;
                            }
                        }
                    }
                    if w.towers[ti].owner == w.me && w.me.is_some() {
                        w.notice("A tower is finished: send 1 to 3 snowballers up it");
                    }
                }
            }
        } else {
            siege(w, ti, now);
        }
        let t = &w.towers[ti];
        if t.dirty && (t.urgent || now.wrapping_sub(t.sent_at) >= SYNC_MS) {
            let t = &mut w.towers[ti];
            t.dirty = false;
            t.urgent = false;
            t.sent_at = now;
            if w.role == Role::Server {
                let m = state_message(w, ti);
                w.send(m);
            }
        }
    }
}

/// (host) The fight on a tower's deck: the frozen drop off; once only one
/// team is left up there (allies count as one), it has the tower.
fn siege(w: &mut World, ti: usize, now: u32) {
    let frozen: Vec<usize> = w.towers[ti].inside.iter().copied().filter(|&u| w.units[u].warmth <= 0).collect();
    for u in frozen {
        leave(w, u, None);
    }
    let up = staying(w, ti);
    let owner = w.towers[ti].owner;
    let teams: Vec<Option<Pid>> = up.iter().map(|&u| w.igloo_player(u)).collect();
    let Some(&first) = teams.first() else { return };
    // (still a fight up there)
    if teams.iter().any(|&p| p != first && !crate::alliance::allied(w, p, first)) {
        return;
    }
    // the last ones standing: the owner's (or its allies'), or a new owner
    if teams.contains(&owner) || crate::alliance::allied(w, first, owner) || first.is_none() {
        return;
    }
    // (allies left up there together: the one with the most)
    let winner = teams.iter().copied().max_by_key(|&p| teams.iter().filter(|&&q| q == p).count()).unwrap_or(first);
    w.towers[ti].owner = winner;
    w.towers[ti].touch(true);
    if std::env::var("SNOWBALLZ_TOWER_LOG").is_ok() {
        println!("TOWER t={} tower={} taken by {:?} from {:?} ({} left up there)", now, ti, winner, owner, up.len());
    }
    if w.me.is_some() && owner == w.me {
        w.notice("We lost a tower: the enemy won the fight on the deck");
    } else if w.me.is_some() && winner == w.me {
        w.notice("We took a tower!");
    }
}

// -- messages ------------------------------------------------------------------------

const STATE_PREFIX: &str = "#tower ";
const INSIDE_PREFIX: &str = "#tower-in ";
const PLACE_PREFIX: &str = "#tower-place ";
const DOWN_PREFIX: &str = "#tower-down ";

fn state_message(w: &World, ti: usize) -> Msg {
    let t = &w.towers[ti];
    let owner = t.owner.map(|p| p.to_string()).unwrap_or_else(|| "-".into());
    Msg::Control { text: format!("{}{} {} {} {} {} {}", STATE_PREFIX, ti, t.x, t.y, owner, t.work, t.alive as u8) }
}

/// "#tower-in UNIT TOWER|- LEAVING"
fn inside_message(w: &World, ui: usize) -> Msg {
    let u = &w.units[ui];
    let t = u.tower.map(|t| t.to_string()).unwrap_or_else(|| "-".into());
    Msg::Control { text: format!("{}{} {} {}", INSIDE_PREFIX, ui, t, u.tower_leaving as u8) }
}

fn send_inside(w: &mut World, ui: usize) {
    if w.role == Role::Server {
        let m = inside_message(w, ui);
        w.send(m);
    }
}

/// Host: every tower and who is up on them, for a player who just joined.
pub fn send_state_to(w: &mut World, c: crate::net::ConnId) {
    for ti in 0..w.towers.len() {
        let m = state_message(w, ti);
        w.send_to(m, &[c], &[]);
    }
    for ui in 0..w.units.len() {
        if w.units[ui].tower.is_some() {
            let m = inside_message(w, ui);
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

/// Put a tower down (single player and host: right away; a player: asks
/// the host).
pub fn request_place(w: &mut World, x: i32, y: i32, ids: &[usize]) -> Result<(), String> {
    if w.is_server() {
        let me = w.me;
        place(w, me, x, y, ids).map(|_| ())
    } else {
        // (checked here too, for the message; the host checks again)
        if let Some(p) = w.me {
            if !can_place(w, x, y) {
                return Err("A tower doesn't fit there (it needs 2 x 2 free tiles, away from igloos and other towers)".into());
            }
            let short = missing(w, p);
            if !short.is_empty() {
                return Err(format!("Not enough for a tower ({}): {} more needed", cost_text(), short));
            }
        }
        w.send(Msg::Control { text: format!("{}{} {} {}", PLACE_PREFIX, x, y, ids_text(ids)) });
        Ok(())
    }
}

/// Bring these penguins down from their towers (single player and host:
/// right away; a player: asks the host).  How many are on towers.
pub fn request_come_down(w: &mut World, ids: &[usize]) -> usize {
    let on: Vec<usize> = ids.iter().copied().filter(|&u| w.units[u].tower.is_some() && !w.units[u].tower_leaving).collect();
    if w.is_server() {
        let me = w.me;
        come_down(w, me, &on);
    } else if !on.is_empty() {
        w.send(Msg::Control { text: format!("{}{}", DOWN_PREFIX, ids_text(&on)) });
    }
    on.len()
}

/// The host heard from a player (true if it was about towers).
pub fn host_message(w: &mut World, msg: &str, from: Option<Pid>) -> bool {
    if let Some(rest) = msg.strip_prefix(DOWN_PREFIX) {
        let ids: Vec<usize> = rest.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        if from.is_some() {
            come_down(w, from, &ids);
        }
        return true;
    }
    let Some(rest) = msg.strip_prefix(PLACE_PREFIX) else { return false };
    let v: Vec<&str> = rest.split(' ').collect();
    if v.len() == 3 && from.is_some() {
        if let (Ok(x), Ok(y)) = (v[0].parse(), v[1].parse()) {
            let ids: Vec<usize> = v[2].split(',').filter_map(|s| s.parse().ok()).collect();
            let _ = place(w, from, x, y, &ids);
        }
    }
    true
}

/// A player's game heard from the host (true if it was about towers).
pub fn client_message(w: &mut World, msg: &str) -> bool {
    if let Some(rest) = msg.strip_prefix(INSIDE_PREFIX) {
        let v: Vec<&str> = rest.split(' ').collect();
        if v.len() >= 2 {
            if let Ok(ui) = v[0].parse::<usize>() {
                if ui < w.units.len() {
                    let ti = v[1].parse::<usize>().ok().filter(|&t| t < w.towers.len());
                    let was = w.units[ui].tower;
                    if was != ti {
                        for t in w.towers.iter_mut() {
                            t.inside.retain(|&u| u != ui);
                        }
                        w.units[ui].deck = Deck::default();
                        if let Some(t) = ti {
                            w.towers[t].inside.push(ui);
                        }
                    }
                    w.units[ui].tower = ti;
                    w.units[ui].tower_leaving = v.get(2) == Some(&"1");
                    if ti.is_none() {
                        let p = (w.units[ui].x, w.units[ui].y);
                        crate::unit::move_sprites(w, ui, p, p);
                    }
                }
            }
        }
        return true;
    }
    let Some(rest) = msg.strip_prefix(STATE_PREFIX) else { return false };
    let v: Vec<&str> = rest.split(' ').collect();
    if v.len() < 6 {
        return true;
    }
    let num = |i: usize| v[i].parse::<i64>().ok();
    let (Some(ti), Some(x), Some(y)) = (num(0), num(1), num(2)) else { return true };
    let (ti, x, y) = (ti as usize, x as i32, y as i32);
    if ti > 4096 || w.tile_index(x, y).is_none() {
        return true;
    }
    while w.towers.len() <= ti {
        let mut t = Tower::new(0, 0, None);
        t.alive = false;
        w.towers.push(t);
    }
    let alive = v[5] == "1";
    let t = &mut w.towers[ti];
    let moved = (t.x, t.y) != (x, y) || t.alive != alive;
    t.x = x;
    t.y = y;
    t.owner = v[3].parse().ok();
    t.work = num(4).unwrap_or(0).clamp(0, BUILD_MS as i64) as u32;
    t.alive = alive;
    if moved {
        for (tx, ty) in w.towers[ti].tiles() {
            if let Some(i) = w.tile_index(tx, ty) {
                w.tiles[i].tower = if alive { Some(ti) } else { None };
            }
        }
        w.wall_version = w.wall_version.wrapping_add(1);
    }
    true
}

// -- drawing -------------------------------------------------------------------------

/// The towers (into the depth-sorted draw buffer).
pub fn draw(w: &mut World, view: (f64, f64, f64, f64)) {
    let (vx, vy, vw, vh) = view;
    for ti in 0..w.towers.len() {
        let t = &w.towers[ti];
        if !t.alive {
            continue;
        }
        let (x, y) = pic_xy(w, t);
        if x + 128.0 < vx || x > vx + vw || y + 256.0 < vy || y > vy + vh {
            continue;
        }
        let tex = if t.built() { w.tex.tower } else { w.tex.tower_build };
        let key = (1, depth(w, t), -x);
        w.draw_buffer.push(Rendered { key, item: DrawItem::Tex { tex, x, y, color: [1.0; 4] } });
        if t.built() {
            // its pillars again, each in front of the penguins behind it;
            // the roof again, over the penguins on the deck: they stand
            // under its eaves
            let rk = (1, depth(w, t) + ROOF_DEPTH, -x);
            push_pillars(w, ti, x, y);
            // (a little see-through: drawn over the roof in the tower's own
            // picture it changes nothing, but the penguins under it show
            // through faintly)
            w.draw_buffer.push(Rendered { key: rk, item: DrawItem::Tex { tex: w.tex.tower_roof, x, y, color: [1.0, 1.0, 1.0, ROOF_ALPHA] } });
        }
        // its owner's marker at its foot
        let t = &w.towers[ti];
        let c = w.glcolor(t.owner);
        let (mx, my) = ((t.x * 32 + 52) as f64, (t.y * 32 + 30) as f64 - w.elevation(t.x, t.y) * ELEV_MULT);
        let mk = (1, depth(w, t) + 0.01, -mx);
        w.draw_buffer.push(Rendered { key: mk, item: DrawItem::Tex { tex: w.tex.marker, x: mx, y: my, color: [c[0], c[1], c[2], 1.0] } });
    }
}

/// After the draw buffer: a tower's building bar, and who is up on it
/// while it is invaded; the tower being placed.
pub fn draw_labels(w: &World, view: (f64, f64, f64, f64)) {
    let (vx, vy, vw, vh) = view;
    for t in &w.towers {
        if !t.alive {
            continue;
        }
        let (x, y) = pic_xy(w, t);
        if x + 128.0 < vx || x > vx + vw || y + 256.0 < vy || y > vy + vh {
            continue;
        }
        let cx = x + 66.0;
        if !t.built() {
            let frac = t.work as f64 / BUILD_MS as f64;
            let bw = 48.0;
            let (bx, by) = (cx - bw / 2.0, y + 36.0);
            crate::gfx::fill_rect(bx - 1.0, by - 1.0, bw + 2.0, 6.0, Some([0.07, 0.09, 0.16, 0.8]));
            crate::gfx::fill_rect(bx, by, bw * frac.clamp(0.0, 1.0), 4.0, Some([0.95, 0.97, 1.0, 1.0]));
            continue;
        }
        let invaded = t.inside.iter().any(|&u| !w.units[u].tower_leaving && w.igloo_player(u) != t.owner);
        let mine = t.owner.is_some() && t.owner == w.me;
        if !invaded && !mine {
            continue;
        }
        let mut counts: Vec<(Option<Pid>, usize)> = vec![(t.owner, 0)];
        for &u in t.inside.iter().filter(|&&u| !w.units[u].tower_leaving) {
            let p = w.igloo_player(u);
            match counts.iter_mut().find(|c| c.0 == p) {
                Some(c) => c.1 += 1,
                None => counts.push((p, 1)),
            }
        }
        let f = &w.stat_font;
        let (px, py) = (crate::gfx::world_to_screen_x(x + 46.0), crate::gfx::world_to_screen_y(y + 176.0));
        let shadow = [0.0, 0.0, 0.0, 0.8];
        let mut cx = px;
        let mut text = |t: &str, c: [f32; 3]| {
            f.draw_screen(cx + 1, py + 1, t, shadow);
            f.draw_screen(cx, py, t, [c[0], c[1], c[2], 1.0]);
            cx += f.size_of(t).0;
        };
        if !invaded {
            text(&format!("{}/{}", counts[0].1, MAX_INSIDE), w.glcolor(t.owner));
        } else {
            for (i, &(p, n)) in counts.iter().enumerate() {
                if i == 1 {
                    text(" vs ", [1.0; 3]);
                } else if i > 1 {
                    text(" / ", [1.0; 3]);
                }
                text(&n.to_string(), w.glcolor(p));
            }
        }
    }
    // placing one: its picture under the mouse, green where it fits
    if w.wall_mode == Some(crate::wall::WallMode::Tower) {
        let (mx, my) = crate::gfx::mouse_pos();
        let m = (w.view.x + mx as f64 / w.view.zoom, w.view.y + my as f64 / w.view.zoom);
        let (ox, oy) = origin_at(m);
        let ok = can_place(w, ox, oy) && w.me.is_some_and(|p| missing(w, p).is_empty());
        for dy in 0..SIZE {
            for dx in 0..SIZE {
                let (tx, ty) = (ox + dx, oy + dy);
                let e = w.elevation(tx, ty) * ELEV_MULT;
                let c = if ok { [0.3, 1.0, 0.45, 0.3] } else { [1.0, 0.35, 0.3, 0.3] };
                crate::gfx::fill_rect((tx * 32) as f64, (ty * 32) as f64 - e, 32.0, 32.0, Some(c));
            }
        }
        let probe = Tower::new(ox, oy, None);
        let (x, y) = pic_xy(w, &probe);
        let c = if ok { [0.75, 1.0, 0.8, 0.6] } else { [1.0, 0.6, 0.55, 0.6] };
        w.tex.tower.draw(x, y, c, 1.0);
    }
}

// -- test hook -----------------------------------------------------------------------

/// Test hook (SNOWBALLZ_TOWER_TEST): my workers build a tower by my igloo
/// (paid with what the hook gives me), my snowballers go up it (3, and a
/// 4th that is turned away), then the nearest enemy sends snowballers up
/// to fight on the deck: `=take` 3 of them (`=demo`: the same, with my
/// other snowballers sent away first), `=fail` 1; `=down`:
/// mine come down (L); otherwise nothing.  Every 2 s what is going on.
pub fn test(w: &mut World, elapsed: u32) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(2000);
    static STEP: AtomicU32 = AtomicU32::new(0);
    static AT: AtomicU32 = AtomicU32::new(0);
    if elapsed < NEXT.load(Ordering::Relaxed) {
        return;
    }
    NEXT.store(elapsed + 2000, Ordering::Relaxed);
    let Some(me) = w.me else { return };
    let mine = |w: &World, k: UnitKind| -> Vec<usize> { (0..w.units.len()).filter(|&u| w.igloo_player(u) == Some(me) && w.units[u].kind == k && w.units[u].warmth > 0).collect() };
    let mode = std::env::var("SNOWBALLZ_TOWER_TEST").unwrap_or_default();
    let summary = |w: &World| -> String {
        w.towers.iter().enumerate().filter(|(_, t)| t.alive).map(|(i, t)| {
            let who: Vec<String> = t.inside.iter().map(|&u| format!("{}:{:?}w{}s{}{:?}{}{:?}", u, w.igloo_player(u), w.units[u].warmth, w.units[u].snowballs, w.units[u].state, if w.units[u].tower_leaving { "(leaving)" } else { "" }, w.units[u].deck.phase)).collect();
            format!("tower{} at {},{} owner={:?} built={}% inside=[{}]", i, t.x, t.y, t.owner, t.work * 100 / BUILD_MS, who.join(" "))
        }).collect::<Vec<_>>().join("; ")
    };
    match STEP.load(Ordering::Relaxed) {
        0 => {
            let Some(bi) = (0..w.buildings.len()).find(|&b| w.buildings[b].player == Some(me)) else { return };
            for &(k, n) in &COST {
                w.add_storage(bi, k, n);
            }
            let (bx, by) = (w.buildings[bi].x, w.buildings[bi].y);
            let mut spots: Vec<(i32, i32)> = Vec::new();
            for dy in -10..=10 {
                for dx in -10..=10 {
                    let d = dx * dx + dy * dy;
                    if (36..=64).contains(&d) && can_place(w, bx + 1 + dx, by + 1 + dy) {
                        spots.push((bx + 1 + dx, by + 1 + dy));
                    }
                }
            }
            spots.sort_by_key(|p| ((p.0 - bx - 1).pow(2) + (p.1 - by - 1).pow(2), p.1, p.0));
            let Some(&(x, y)) = spots.first() else {
                println!("TOWERTEST no room by my igloo");
                STEP.store(99, Ordering::Relaxed);
                return;
            };
            let before: Vec<i32> = COST.iter().map(|&(k, _)| stock(w, me, k)).collect();
            let workers = mine(w, UnitKind::Worker);
            let r = place(w, Some(me), x, y, &workers);
            let after: Vec<i32> = COST.iter().map(|&(k, _)| stock(w, me, k)).collect();
            println!("TOWERTEST place at {},{}: {:?}; fish/snow/ice {:?} -> {:?}; {} workers", x, y, r, before, after, workers.len());
            // (a second one right away can't be paid for)
            println!("TOWERTEST second one: {:?}", place(w, Some(me), x + 6, y, &workers).err());
            crate::ctrl::look_at(w, (x * 32 + 32) as f64, (y * 32) as f64);
            STEP.store(1, Ordering::Relaxed);
        }
        1 => {
            let builders = (0..w.units.len()).filter(|&u| w.units[u].build_tower.is_some()).count();
            let working = (0..w.units.len()).filter(|&u| w.units[u].build_tower.is_some() && w.units[u].state == State::Gathering).count();
            println!("TOWERTEST t={} builders={} working={} {}", elapsed, builders, working, summary(w));
            if let Some(ti) = w.towers.iter().position(|t| t.alive && t.built()) {
                let sb = mine(w, UnitKind::Snowballer);
                println!("TOWERTEST built at t={}; sending {} snowballers (3 fit)", elapsed, sb.len().min(4));
                let (x, y) = (w.towers[ti].x, w.towers[ti].y);
                for &u in sb.iter().take(4) {
                    crate::unit::set_job(w, u, (x, y), false, 4);
                }
                STEP.store(2, Ordering::Relaxed);
                AT.store(elapsed, Ordering::Relaxed);
            }
        }
        2 => {
            println!("TOWERTEST t={} {}", elapsed, summary(w));
            let Some(ti) = w.towers.iter().position(|t| t.alive && t.built()) else { return };
            if elapsed > AT.load(Ordering::Relaxed) + 4000 && !w.towers[ti].inside.is_empty() {
                let n = match mode.as_str() {
                    "take" | "demo" => MAX_INSIDE,
                    "fail" => 1,
                    _ => 0,
                };
                STEP.store(3, Ordering::Relaxed);
                if mode == "down" {
                    let up = w.towers[ti].inside.clone();
                    println!("TOWERTEST t={} bringing {:?} down", elapsed, up);
                    come_down(w, Some(me), &up);
                    return;
                }
                if n == 0 {
                    return;
                }
                let (x, y) = (w.towers[ti].x, w.towers[ti].y);
                // the nearest enemy's warmest snowballers
                let mut foes: Vec<usize> = (0..w.units.len())
                    .filter(|&u| w.units[u].kind == UnitKind::Snowballer && w.units[u].warmth >= 5 && w.igloo_player(u).is_some_and(|p| p != me) && !matches!(w.units[u].state, State::InBuilding | State::Entering))
                    .collect();
                foes.sort_by_key(|&u| (w.units[u].x - x).pow(2) + (w.units[u].y - y).pow(2));
                let team = foes.first().and_then(|&u| w.igloo_player(u));
                let foes: Vec<usize> = foes.into_iter().filter(|&u| w.igloo_player(u) == team).take(n).collect();
                println!("TOWERTEST sending {} of {:?} up the tower: {:?}", foes.len(), team, foes);
                if mode == "demo" {
                    // (my army busy elsewhere: only the tower defends itself)
                    let away = ((x - 24).clamp(1, w.size.0 - 2), (y + 18).clamp(1, w.size.1 - 2));
                    let spare: Vec<usize> = mine(w, UnitKind::Snowballer).into_iter().filter(|&u| w.units[u].tower.is_none()).collect();
                    for &u in &spare {
                        crate::unit::set_job(w, u, away, true, spare.len());
                    }
                }
                for &u in &foes {
                    // (warm and quick, so they get there)
                    let max = w.units[u].max_warmth;
                    w.set_warmth(u, max);
                    let (x, y) = (w.towers[ti].x, w.towers[ti].y);
                    let spot = free_spot(w, ti, u).unwrap_or((x, y + SIZE));
                    set_position(w, u, spot);
                    crate::unit::set_job(w, u, (x, y), true, n);
                }
            }
        }
        3 => {
            // (the attackers: where they are, how warm, what they do)
            let foes: Vec<String> = (0..w.units.len()).filter(|&u| w.units[u].go_tower.is_some() && w.igloo_player(u) != Some(me)).map(|u| format!("{}@{},{}w{}{:?}", u, w.units[u].x, w.units[u].y, w.units[u].warmth, w.units[u].state)).collect();
            if !foes.is_empty() {
                println!("TOWERTEST t={} attackers on their way: {}", elapsed, foes.join(" "));
            }
            let sb = mine(w, UnitKind::Snowballer);
            let near: Vec<String> = sb.iter().filter(|&&u| (w.units[u].x - w.towers[0].x).abs() < 6 && (w.units[u].y - w.towers[0].y).abs() < 6).map(|&u| format!("{}:w{}{:?}", u, w.units[u].warmth, w.units[u].state)).collect();
            println!("TOWERTEST t={} {} | mine near: {}", elapsed, summary(w), near.join(" "));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_goes_round_the_tower_once() {
        let t = Tower::new(10, 20, None);
        let ring = t.ring();
        assert_eq!(ring.len(), ((SIZE + 2) * (SIZE + 2) - SIZE * SIZE) as usize);
        for p in &ring {
            assert!(t.next_to(*p), "{:?}", p);
            assert!(!t.tiles().contains(p));
        }
        // the way out at the bottom comes first
        assert_eq!(ring[0].1, 20 + SIZE);
        assert!(!t.next_to((10, 20)));
        assert!(!t.next_to((10 - 2, 20)));
    }

    #[test]
    fn it_costs_what_was_asked() {
        assert_eq!(cost_text(), "20 fish, 35 snow, 15 ice");
        assert_eq!(BUILD_MS, 120_000);
    }
}
