//! The school: snowballers get power-ups there for fish (rapid fire 2,
//! defense 4, range 4).
//!
//! Pick snowballers and a power-up (its button in the command bar, or Q /
//! E / R): the ones without it go to their nearest school (the fish is paid
//! at once, and comes back if the trip is called off), go in by its back
//! door like into an igloo (`hall::door`), stay `LESSON_MS` (out of sight
//! and out of reach) and come out of the same door carrying it.
//! Then they go back to what they were doing: their place, or up their
//! tower.  A school's power-up is like one found on the map: a snowballer
//! carries one at a time (an old one of another kind is left at the
//! school's door for anybody to pick up) and loses it when it is frozen.
//!
//! The host decides; everybody hears who is on a school trip
//! (`Unit::trip`) and who is inside (`Unit::in_hall`).  The host keeps the
//! rest (`Unit::lesson`).

use crate::hall::{self, HallKind};
use crate::net::Msg;
use crate::plugins::PowerKind;
use crate::world::*;

/// The power-ups in the order of their buttons (keys Q, E, R).
pub const POWERS: [PowerKind; 3] = [PowerKind::DoubleSnowball, PowerKind::Defense, PowerKind::Range];

/// What a power-up costs at a school (fish).
pub fn price(p: PowerKind) -> i32 {
    match p {
        PowerKind::DoubleSnowball => 2,
        PowerKind::Defense => 4,
        PowerKind::Range => 4,
    }
}

/// Its key (with snowballers selected).
pub fn key(p: PowerKind) -> &'static str {
    match p {
        PowerKind::DoubleSnowball => "Q",
        PowerKind::Defense => "E",
        PowerKind::Range => "R",
    }
}

/// What it does, in a few words.
pub fn blurb(p: PowerKind) -> &'static str {
    match p {
        PowerKind::DoubleSnowball => "snowballs 3x as fast",
        PowerKind::Defense => "+4 warmth, hits hurt less",
        PowerKind::Range => "throws far, never misses",
    }
}

/// The lesson: this long inside the school (game time).
pub const LESSON_MS: u32 = 5_000;
/// News for a player is told once nothing new came for this long (ms), so
/// a crowd makes one line.
const NEWS_QUIET_MS: u32 = 1_200;

/// Where a snowballer goes when it comes out of the school.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Back {
    /// nowhere in particular (its usual round)
    Idle,
    /// back to its place, and as far round it as it wandered
    Spot((i32, i32), i32),
    /// back up its tower
    Tower(usize),
    /// it stays by the school's door
    Here,
}

/// (host) A snowballer's school trip.
#[derive(Clone, Copy, Debug)]
pub struct Lesson {
    pub school: usize,
    pub power: PowerKind,
    /// who paid, and how much (given back if the trip is called off)
    pub payer: Pid,
    pub paid: i32,
    pub back: Back,
}

// -- where -----------------------------------------------------------------------------

fn dist2(a: (i32, i32), b: (i32, i32)) -> i32 {
    (a.0 - b.0).pow(2) + (a.1 - b.1).pow(2)
}

fn is_school_of(w: &World, hi: usize, p: Pid) -> bool {
    let h = &w.halls[hi];
    h.alive && h.built() && h.kind == HallKind::School && h.owner == Some(p)
}

/// Has this player a finished school?
pub fn has_school(w: &World, p: Option<Pid>) -> bool {
    p.is_some_and(|p| (0..w.halls.len()).any(|h| is_school_of(w, h, p)))
}

/// The finished school of `p` nearest to `pos`.
pub fn nearest_school(w: &World, p: Option<Pid>, pos: (i32, i32)) -> Option<usize> {
    let p = p?;
    (0..w.halls.len()).filter(|&h| is_school_of(w, h, p)).min_by_key(|&h| dist2(hall::middle(&w.halls[h]), pos))
}

/// (host) The door of the school this penguin is on its way into: it may
/// always step onto it, like onto the door of the igloo it heads for
/// (`unit::try_direction`).
pub fn heading_door(w: &World, ui: usize) -> Option<(i32, i32)> {
    let l = w.units[ui].lesson?;
    if w.units[ui].in_hall.is_some() {
        return None;
    }
    Some(hall::door(&w.halls[l.school]))
}

/// The tile a pupil is put on while inside: in the school's solid middle,
/// where nobody walks.
fn inside_spot(w: &World, hi: usize) -> (i32, i32) {
    let h = &w.halls[hi];
    (h.x + hall::SIZE / 2 - 1, h.y + hall::SIZE / 2)
}

// -- choosing who goes ---------------------------------------------------------------------

/// Who of some penguins would go to school for a power-up, and why the
/// others don't.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// the ones that go
    pub go: Vec<usize>,
    /// what it costs all together (a trip for another power-up they give
    /// up is taken off)
    pub fish: i32,
    /// have it already, or are on their way for it
    pub have: usize,
    /// can't go now: too cold, frozen, or inside for another power-up
    pub busy: usize,
    /// no fish left for them
    pub poor: usize,
    /// snowballers would go, but the player has no finished school
    pub no_school: bool,
}

/// Who of `ids` (`owner`'s snowballers) would go for `power` with the fish
/// `owner` has (the same on the host and in a player's game, as far as it
/// knows).
pub fn plan(w: &World, owner: Option<Pid>, power: PowerKind, ids: &[usize]) -> Plan {
    let mut out = Plan::default();
    let Some(p) = owner else { return out };
    let school = has_school(w, owner);
    let mut budget = crate::tower::stock(w, p, ResKind::Fish);
    let cost = price(power);
    let mut seen: Vec<usize> = Vec::new();
    for &ui in ids {
        if ui >= w.units.len() || seen.contains(&ui) {
            continue;
        }
        seen.push(ui);
        let u = &w.units[ui];
        if u.kind != UnitKind::Snowballer || w.igloo_player(ui) != Some(p) {
            continue;
        }
        if u.trip == Some(power) || crate::plugins::carried(w, ui) == Some(power) {
            out.have += 1;
            continue;
        }
        // (warming up in an igloo is fine: it goes once it is warm)
        let cold = u.warmth < 5 && !matches!(u.state, State::InBuilding | State::Entering);
        if u.in_hall.is_some() || u.state == State::Frozen || u.warmth <= 0 || cold {
            out.busy += 1;
            continue;
        }
        if !school {
            out.no_school = true;
            continue;
        }
        // (on its way for another one: that trip's fish comes back)
        let back = u.trip.map(price).unwrap_or(0);
        if budget + back >= cost {
            budget += back - cost;
            out.fish += cost - back;
            out.go.push(ui);
        } else {
            out.poor += 1;
        }
    }
    out
}

/// What the player hears about a plan (sent: it was ordered).
pub fn plan_text(power: PowerKind, plan: &Plan) -> String {
    let name = power.label().to_lowercase();
    let n = plan.go.len();
    let mut parts: Vec<String> = Vec::new();
    if n > 0 {
        let fish = if plan.fish >= 0 { format!("{} fish", plan.fish) } else { format!("{} fish back", -plan.fish) };
        parts.push(format!("{} to school for {} ({})", plural(n, "snowballer"), name, fish));
    }
    if plan.have > 0 {
        parts.push(format!("{} {} it already", plan.have, if plan.have == 1 { "has" } else { "have" }));
    }
    if plan.poor > 0 {
        parts.push(format!("no fish for {} more ({} each)", plan.poor, price(power)));
    }
    if plan.busy > 0 {
        parts.push(format!("{} can't go now (too cold, frozen or in class)", plan.busy));
    }
    if plan.no_school {
        parts.push("build a school first (workers: School button)".into());
    }
    if parts.is_empty() {
        return "Select some snowballers first: they go to school for power-ups".into();
    }
    let mut s = parts.join("; ");
    s[..1].make_ascii_uppercase();
    s
}

fn plural(n: usize, one: &str) -> String {
    format!("{} {}{}", n, one, if n == 1 { "" } else { "s" })
}

// -- the host: trips -------------------------------------------------------------------------

/// What it was doing, to go back to after school.
fn back_of(w: &World, ui: usize) -> Back {
    let u = &w.units[ui];
    if let Some(t) = u.tower.filter(|_| !u.tower_leaving).or(u.go_tower) {
        return Back::Tower(t);
    }
    if let Some(tp) = u.target_pos {
        return Back::Spot(tp, u.stray_range);
    }
    if u.hunt.is_some() {
        return Back::Spot((u.x, u.y), 1);
    }
    Back::Idle
}

/// (host) Send `ids` (`owner`'s) to school for `power`, paid now.
pub fn order(w: &mut World, owner: Option<Pid>, power: PowerKind, ids: &[usize]) -> Plan {
    let plan = plan(w, owner, power, ids);
    let Some(p) = owner else { return plan };
    for &ui in &plan.go {
        let pos = (w.units[ui].x, w.units[ui].y);
        let Some(school) = nearest_school(w, owner, pos) else { continue };
        // (on its way for another power-up: that one is called off)
        let back = match w.units[ui].lesson.take() {
            Some(old) => {
                refund(w, old.payer, old.paid, ui);
                old.back
            }
            None => back_of(w, ui),
        };
        crate::wall::pay(w, p, ResKind::Fish, price(power));
        start(w, ui, Lesson { school, power, payer: p, paid: price(power), back });
    }
    plan
}

/// (host) Off to school: every other order is dropped (a penguin on a
/// tower climbs down first).
fn start(w: &mut World, ui: usize, l: Lesson) {
    if w.units[ui].tower.is_some() {
        crate::tower::request_leave(w, ui, None);
    }
    let u = &mut w.units[ui];
    u.hunt = None;
    u.wall_target = None;
    u.go_tower = None;
    u.targeted_unit = None;
    u.target_pos = None;
    u.target_resource = None;
    u.cold_job = None;
    u.switch_pending = false;
    u.run_mode = false;
    u.last_tiles.clear();
    u.path.clear();
    if !matches!(u.state, State::InBuilding | State::Entering) {
        u.set_go_to_building(None);
    }
    if matches!(u.state, State::GettingSnowball | State::Gathering) {
        u.state = State::Stray;
    }
    u.lesson = Some(l);
    set_trip(w, ui, Some(l.power));
}

fn set_trip(w: &mut World, ui: usize, t: Option<PowerKind>) {
    if w.units[ui].trip == t {
        return;
    }
    w.units[ui].trip = t;
    if w.role == Role::Server {
        let m = trip_message(w, ui);
        w.send(m);
    }
}

/// (host) Fish back to `p`: into their igloo nearest the penguin.
fn refund(w: &mut World, p: Pid, fish: i32, ui: usize) {
    if fish <= 0 {
        return;
    }
    let pos = (w.units[ui].x, w.units[ui].y);
    let home = w.units[ui].igloo;
    let to = if w.buildings[home].player == Some(p) {
        Some(home)
    } else {
        (0..w.buildings.len()).filter(|&b| w.buildings[b].player == Some(p)).min_by_key(|&b| dist2((w.buildings[b].x, w.buildings[b].y), pos))
    };
    if let Some(b) = to {
        w.add_storage(b, ResKind::Fish, fish);
    }
}

/// (host) Why a trip can't go on (None: it can).
fn trouble(w: &World, ui: usize, l: &Lesson) -> Option<&'static str> {
    let u = &w.units[ui];
    let h = &w.halls[l.school];
    if u.kind != UnitKind::Snowballer {
        return Some("not a snowballer any more");
    }
    if w.igloo_player(ui) != Some(l.payer) {
        return Some("they changed sides");
    }
    if h.owner != Some(l.payer) {
        return Some("the school was taken");
    }
    if !h.alive || !h.built() {
        return Some("the school is gone");
    }
    if u.in_hall.is_some() {
        return None;
    }
    if u.warmth <= 0 || u.state == State::Frozen {
        return Some("frozen on the way");
    }
    if u.switch_pending {
        return Some("sent to change class");
    }
    if u.warmth < 5 && !matches!(u.state, State::InBuilding | State::Entering) {
        return Some("too cold, sent to warm up");
    }
    None
}

/// (host) A trip ends without the power-up: its fish back, out of the
/// school if it was inside; the player hears why (unless `why` is "").
pub fn call_off(w: &mut World, ui: usize, why: &'static str) {
    let Some(l) = w.units[ui].lesson.take() else { return };
    refund(w, l.payer, l.paid, ui);
    if let Some(hi) = w.units[ui].in_hall {
        let out = hall::door(&w.halls[hi]);
        leave_hall(w, ui, out);
    }
    set_trip(w, ui, None);
    if !why.is_empty() {
        news(w, l.payer, NewsKind::CalledOff(why), l.paid);
    }
}

/// (host) The school part of a penguin's brain (see `unit::stray`): to the
/// school, then in; inside it waits.  None: not on a school trip.
pub fn unit_step(w: &mut World, ui: usize) -> Option<Step> {
    let l = w.units[ui].lesson?;
    if w.units[ui].in_hall.is_some() {
        // (it comes out in `tick`)
        return Some(Step::Wait);
    }
    if let Some(why) = trouble(w, ui, &l) {
        call_off(w, ui, why);
        return None;
    }
    // (still up a tower: the tower brings it down first)
    if w.units[ui].tower.is_some() {
        return None;
    }
    // round to its back door, and in (like into an igloo)
    let me = (w.units[ui].x, w.units[ui].y);
    let d = hall::door(&w.halls[l.school]);
    if me == d {
        enter(w, ui, l.school);
        return Some(Step::Wait);
    }
    Some(crate::unit::find_next_tile_to_pos(w, ui, d.0, d.1))
}

/// (host) In through the door: out of sight until the lesson is over.
fn enter(w: &mut World, ui: usize, hi: usize) {
    let until = w.now().wrapping_add(LESSON_MS);
    let spot = inside_spot(w, hi);
    crate::tower::set_position(w, ui, spot);
    let u = &mut w.units[ui];
    u.in_hall = Some(hi);
    u.in_hall_until = until;
    u.targeted_unit = None;
    u.hunt = None;
    u.state = State::Stray;
    send_in(w, ui);
    unselect(w, ui);
}

/// (host) Out of the school at `out` (its door), stepping out the back
/// like out of an igloo.
fn leave_hall(w: &mut World, ui: usize, out: (i32, i32)) {
    w.units[ui].in_hall = None;
    w.units[ui].direction = (-1, -1);
    crate::tower::set_position(w, ui, out);
    send_in(w, ui);
}

/// (host) The lesson is over: out with the power-up, and back to what it
/// was doing.
fn graduate(w: &mut World, ui: usize) {
    let Some(l) = w.units[ui].lesson.take() else { return };
    let hi = w.units[ui].in_hall.unwrap_or(l.school);
    let out = hall::door(&w.halls[hi]);
    leave_hall(w, ui, out);
    crate::plugins::grant(w, ui, l.power, out);
    set_trip(w, ui, None);
    news(w, l.payer, NewsKind::Learned(l.power), 0);
    let u = &mut w.units[ui];
    u.last_tiles.clear();
    u.run_mode = false;
    match l.back {
        Back::Idle => u.target_pos = None,
        Back::Here => {
            u.target_pos = Some(out);
            u.stray_range = 1;
        }
        Back::Spot(p, r) => {
            u.target_pos = Some(p);
            u.stray_range = r;
        }
        Back::Tower(t) => {
            if t < w.towers.len() && w.towers[t].alive && w.towers[t].built() {
                w.units[ui].go_tower = Some(t);
            } else if t < w.towers.len() {
                let (x, y) = (w.towers[t].x, w.towers[t].y + crate::tower::SIZE);
                let u = &mut w.units[ui];
                u.target_pos = Some((x, y));
                u.stray_range = 1;
            }
        }
    }
}

/// (host) A new order for a penguin on a school trip (`unit::set_job`):
/// on its way it gives the trip up (fish back) and true is returned (the
/// order goes on as usual); inside it finishes the lesson first and then
/// goes there (false: nothing more to do now).
pub fn new_order(w: &mut World, ui: usize, pos: (i32, i32), stray_range: i32) -> bool {
    if w.units[ui].lesson.is_none() {
        return true;
    }
    if w.units[ui].in_hall.is_some() {
        if let Some(l) = &mut w.units[ui].lesson {
            l.back = Back::Spot(pos, stray_range);
        }
        return false;
    }
    call_off(w, ui, "new orders");
    true
}

/// (host) Stop (O): on the way, the trip is called off; inside, the lesson
/// goes on and it stays by the school afterwards.
pub fn stop(w: &mut World, ui: usize) {
    if w.units[ui].in_hall.is_some() {
        if let Some(l) = &mut w.units[ui].lesson {
            l.back = Back::Here;
        }
    } else if w.units[ui].lesson.is_some() {
        call_off(w, ui, "stopped");
    }
}

/// (host) Once a frame: pupils whose lesson is over come out, trips that
/// can't go on are called off (frozen penguins don't think), and the news
/// is told.
pub fn tick(w: &mut World) {
    if !w.is_server() || !w.started {
        return;
    }
    let now = w.now();
    for ui in 0..w.units.len() {
        let Some(l) = w.units[ui].lesson else { continue };
        if w.units[ui].in_hall.is_some() {
            if let Some(why) = trouble(w, ui, &l) {
                call_off(w, ui, why);
            } else if (now.wrapping_sub(w.units[ui].in_hall_until) as i32) >= 0 {
                graduate(w, ui);
            }
        } else if w.units[ui].warmth <= 0 || w.units[ui].state == State::Frozen {
            call_off(w, ui, "frozen on the way");
        }
    }
    flush_news(w);
}

/// (host and a player's game) Not selected any more (gone in somewhere).
fn unselect(w: &mut World, ui: usize) {
    if w.units[ui].selected || w.selected.contains(&ui) {
        w.units[ui].selected = false;
        w.selected.remove(&ui);
    }
}

// -- news ------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NewsKind {
    /// snowballers came out of school with this power-up
    Learned(PowerKind),
    /// school trips called off (why), fish back
    CalledOff(&'static str),
    /// new snowballers out of a training camp
    Trained,
    /// new snowballers that didn't go to school (why)
    NoLesson(&'static str),
}

/// (host) Something for a player, told with the like of it that comes soon.
#[derive(Clone, Debug)]
pub struct News {
    player: Pid,
    what: NewsKind,
    count: u32,
    fish: i32,
    at: u32,
}

impl News {
    fn text(&self) -> String {
        let n = self.count as usize;
        match self.what {
            NewsKind::Learned(p) => format!("{} got {} at the school", plural(n, "snowballer"), p.label().to_lowercase()),
            NewsKind::CalledOff(why) => format!("School trip called off for {} ({}): {} fish back", plural(n, "snowballer"), why, self.fish),
            NewsKind::Trained => format!("Training camp: {} ready", plural(n, "new snowballer")),
            NewsKind::NoLesson(why) => format!("{} didn't go to school ({})", plural(n, "new snowballer"), why),
        }
    }
}

/// (host) News for player `p` (fish: given back).
pub fn news(w: &mut World, p: Pid, what: NewsKind, fish: i32) {
    if !w.is_server() {
        return;
    }
    let now = w.now();
    match w.hall_news.iter_mut().find(|n| n.player == p && n.what == what) {
        Some(n) => {
            n.count += 1;
            n.fish += fish;
            n.at = now;
        }
        None => w.hall_news.push(News { player: p, what, count: 1, fish, at: now }),
    }
}

fn flush_news(w: &mut World) {
    let now = w.now();
    if w.hall_news.iter().all(|n| now.wrapping_sub(n.at) < NEWS_QUIET_MS) {
        return;
    }
    let (due, keep): (Vec<News>, Vec<News>) = std::mem::take(&mut w.hall_news).into_iter().partition(|n| now.wrapping_sub(n.at) >= NEWS_QUIET_MS);
    w.hall_news = keep;
    for n in due {
        note(w, n.player, &n.text());
    }
}

/// A line for one player only.
pub fn note(w: &mut World, p: Pid, text: &str) {
    if Some(p) == w.me {
        w.notice(text);
    } else if w.role == Role::Server {
        if let Some(c) = w.players.get(&p).and_then(|pl| pl.connection) {
            w.send_to(Msg::Control { text: format!("{}{}", NOTE_PREFIX, text) }, &[c], &[]);
        }
    }
}

// -- messages --------------------------------------------------------------------------

/// player -> host: "#school-order POWER UNIT,UNIT,..."
const ORDER_PREFIX: &str = "#school-order ";
/// host -> everybody: "#school-trip UNIT POWER|-"
const TRIP_PREFIX: &str = "#school-trip ";
/// host -> everybody: "#hall-in UNIT HALL|- MS_LEFT"
const IN_PREFIX: &str = "#hall-in ";
/// host -> one player: a line for them
const NOTE_PREFIX: &str = "#hall-note ";

fn trip_message(w: &World, ui: usize) -> Msg {
    let t = w.units[ui].trip.map(|p| p.id().to_string()).unwrap_or_else(|| "-".into());
    Msg::Control { text: format!("{}{} {}", TRIP_PREFIX, ui, t) }
}

fn in_message(w: &World, ui: usize) -> Msg {
    let u = &w.units[ui];
    let (h, left) = match u.in_hall {
        Some(h) => (h.to_string(), u.in_hall_until.wrapping_sub(w.now()).min(LESSON_MS)),
        None => ("-".to_string(), 0),
    };
    Msg::Control { text: format!("{}{} {} {}", IN_PREFIX, ui, h, left) }
}

fn send_in(w: &mut World, ui: usize) {
    if w.role == Role::Server {
        let m = in_message(w, ui);
        w.send(m);
    }
}

/// Host: who is on a school trip and who is inside, for a player who just
/// joined.
pub fn send_state_to(w: &mut World, c: crate::net::ConnId) {
    for ui in 0..w.units.len() {
        if w.units[ui].trip.is_some() {
            let m = trip_message(w, ui);
            w.send_to(m, &[c], &[]);
        }
        if w.units[ui].in_hall.is_some() {
            let m = in_message(w, ui);
            w.send_to(m, &[c], &[]);
        }
    }
}

/// Send my penguins `ids` to school for `power` (single player and host:
/// at once; a player: asks the host).  Who goes, as far as this game knows.
pub fn request(w: &mut World, power: PowerKind, ids: &[usize]) -> Plan {
    let me = w.me;
    if w.is_server() {
        return order(w, me, power, ids);
    }
    let plan = plan(w, me, power, ids);
    if !plan.go.is_empty() {
        let list: Vec<String> = plan.go.iter().map(|u| u.to_string()).collect();
        w.send(Msg::Control { text: format!("{}{} {}", ORDER_PREFIX, power.id(), list.join(",")) });
    }
    plan
}

/// The host heard from a player (true if it was about schools).
pub fn host_message(w: &mut World, msg: &str, from: Option<Pid>) -> bool {
    let Some(rest) = msg.strip_prefix(ORDER_PREFIX) else { return false };
    let mut it = rest.splitn(2, ' ');
    let power = it.next().and_then(PowerKind::from_id);
    let ids: Vec<usize> = it.next().unwrap_or("").split(',').filter_map(|s| s.trim().parse().ok()).filter(|&u| u < w.units.len()).collect();
    if let (Some(power), Some(_)) = (power, from) {
        // (only the sender's own penguins: `plan` checks)
        order(w, from, power, &ids);
    }
    true
}

/// A player's game heard from the host (true if it was about schools).
pub fn client_message(w: &mut World, msg: &str) -> bool {
    if let Some(rest) = msg.strip_prefix(NOTE_PREFIX) {
        w.notice(rest);
        return true;
    }
    if let Some(rest) = msg.strip_prefix(TRIP_PREFIX) {
        let v: Vec<&str> = rest.split(' ').collect();
        if let (Some(ui), Some(t)) = (v.first().and_then(|s| s.parse::<usize>().ok()), v.get(1)) {
            if ui < w.units.len() {
                w.units[ui].trip = PowerKind::from_id(t);
            }
        }
        return true;
    }
    if let Some(rest) = msg.strip_prefix(IN_PREFIX) {
        let v: Vec<&str> = rest.split(' ').collect();
        let Some(ui) = v.first().and_then(|s| s.parse::<usize>().ok()).filter(|&u| u < w.units.len()) else { return true };
        let hi = v.get(1).and_then(|s| s.parse::<usize>().ok()).filter(|&h| h < w.halls.len());
        let left = v.get(2).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0).min(LESSON_MS);
        let now = w.now();
        let u = &mut w.units[ui];
        u.in_hall = hi;
        u.in_hall_until = now.wrapping_add(left);
        if hi.is_some() {
            unselect(w, ui);
        }
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prices_are_what_was_asked() {
        assert_eq!(price(PowerKind::Defense), 4);
        assert_eq!(price(PowerKind::Range), 4);
        assert_eq!(price(PowerKind::DoubleSnowball), 2);
    }

    #[test]
    fn every_power_up_has_its_own_key_and_survives_a_message() {
        let keys: Vec<&str> = POWERS.iter().map(|&p| key(p)).collect();
        assert_eq!(keys, ["Q", "E", "R"]);
        for p in POWERS {
            assert_eq!(PowerKind::from_id(&p.id().to_string()), Some(p));
        }
        assert_eq!(PowerKind::from_id("-"), None);
    }

    #[test]
    fn the_player_hears_what_happened() {
        let plan = Plan { go: vec![1, 2, 3], fish: 6, have: 1, busy: 0, poor: 2, no_school: false };
        assert_eq!(plan_text(PowerKind::DoubleSnowball, &plan), "3 snowballers to school for rapid fire (6 fish); 1 has it already; no fish for 2 more (2 each)");
        let none = Plan { no_school: true, ..Plan::default() };
        assert_eq!(plan_text(PowerKind::Range, &none), "Build a school first (workers: School button)");
        let switch = Plan { go: vec![4], fish: -2, ..Plan::default() };
        assert_eq!(plan_text(PowerKind::DoubleSnowball, &switch), "1 snowballer to school for rapid fire (2 fish back)");
    }

    #[test]
    fn news_reads_well() {
        let n = News { player: 1, what: NewsKind::CalledOff("frozen on the way"), count: 2, fish: 8, at: 0 };
        assert_eq!(n.text(), "School trip called off for 2 snowballers (frozen on the way): 8 fish back");
        let n = News { player: 1, what: NewsKind::Learned(PowerKind::Defense), count: 1, fish: 0, at: 0 };
        assert_eq!(n.text(), "1 snowballer got defense at the school");
    }
}
