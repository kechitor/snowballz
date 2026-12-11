//! The training camp: new snowballers for fish (`TRAIN_FISH` each, one
//! every `TRAIN_MS`).  Workers aren't made there.
//!
//! Click your camp: its panel takes the command bar's place.  Train (Q)
//! adds a snowballer to its queue, paid at once (Shift: `BATCH` of them);
//! Cancel (Del) takes the last one off again, fish back.  Repeat (R): when
//! the queue runs out another one is paid for and trained, as long as the
//! fish lasts.  Then school (E): the new ones first fetch this power-up
//! from the nearest school (paid when they set off).  Right-click the map
//! while the camp is selected: where the new ones go (right-click the camp
//! itself: they wait by it).
//!
//! A new snowballer comes out of the camp's back door (like out of an
//! igloo: `hall::door`) and lives in its player's igloo nearest the camp.
//! The host makes it and tells everybody (`#unit-new`).

use crate::hall::{self, HallKind};
use crate::net::Msg;
use crate::plugins::PowerKind;
use crate::world::*;

/// What a snowballer costs (fish) ...
pub const TRAIN_FISH: i32 = 5;
/// ... and how long it takes (game time).
pub const TRAIN_MS: u32 = 20_000;
/// The most a camp's queue holds.
pub const MAX_QUEUE: u32 = 20;
/// Shift + Train adds this many.
pub const BATCH: i32 = 5;

fn dist2(a: (i32, i32), b: (i32, i32)) -> i32 {
    (a.0 - b.0).pow(2) + (a.1 - b.1).pow(2)
}

/// A finished training camp of `p`?
fn is_camp_of(w: &World, hi: usize, p: Option<Pid>) -> bool {
    let h = &w.halls[hi];
    p.is_some() && h.alive && h.built() && h.kind == HallKind::TrainingCamp && h.owner == p
}

/// The choices for "Then school", in the order the button goes through them.
pub fn next_recruit(p: Option<PowerKind>) -> Option<PowerKind> {
    let order = crate::school::POWERS;
    match p {
        None => Some(order[0]),
        Some(k) => order.iter().position(|&o| o == k).and_then(|i| order.get(i + 1).copied()),
    }
}

// -- the host --------------------------------------------------------------------------

/// (host) Fish back to `p`, into their igloo nearest the camp.
pub(crate) fn refund(w: &mut World, p: Pid, hi: usize, fish: i32) {
    let mid = hall::middle(&w.halls[hi]);
    if let Some(b) = (0..w.buildings.len()).filter(|&b| w.buildings[b].player == Some(p)).min_by_key(|&b| dist2((w.buildings[b].x, w.buildings[b].y), mid)) {
        w.add_storage(b, ResKind::Fish, fish);
    }
}

/// (host) `n` more snowballers for camp `hi` (n < 0: -n fewer, the last
/// ones, fish back), for player `from`.  How many were added (taken off),
/// or why none.
pub fn queue(w: &mut World, hi: usize, from: Option<Pid>, n: i32) -> Result<i32, String> {
    if hi >= w.halls.len() || !is_camp_of(w, hi, from) {
        return Err("That isn't a finished training camp of yours".into());
    }
    let p = from.unwrap();
    let have = w.halls[hi].queue;
    if n > 0 {
        let room = MAX_QUEUE.saturating_sub(have) as i32;
        let afford = crate::tower::stock(w, p, ResKind::Fish) / TRAIN_FISH;
        let k = n.min(room).min(afford);
        if room == 0 {
            return Err(format!("The training camp's queue is full ({})", MAX_QUEUE));
        }
        if k <= 0 {
            return Err(format!("Not enough fish: a snowballer costs {} fish", TRAIN_FISH));
        }
        crate::wall::pay(w, p, ResKind::Fish, k * TRAIN_FISH);
        let h = &mut w.halls[hi];
        h.queue += k as u32;
        h.waiting = false;
        h.touch(true);
        Ok(k)
    } else if n < 0 {
        let k = (-n).min(have as i32);
        if k == 0 {
            return Err("Nothing to cancel: the queue is empty".into());
        }
        refund(w, p, hi, k * TRAIN_FISH);
        let h = &mut w.halls[hi];
        h.queue -= k as u32;
        if h.queue == 0 {
            h.train_ms = 0;
        }
        h.touch(true);
        Ok(-k)
    } else {
        Ok(0)
    }
}

/// What can be changed about a camp (besides its queue).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Setting {
    Repeat(bool),
    Rally(Option<(i32, i32)>),
    Recruit(Option<PowerKind>),
}

/// (host and, for the panel, a player's game) Change a camp's setting.
pub fn set(w: &mut World, hi: usize, from: Option<Pid>, s: Setting) -> bool {
    if hi >= w.halls.len() || w.halls[hi].kind != HallKind::TrainingCamp || w.halls[hi].owner != from || from.is_none() {
        return false;
    }
    if let Setting::Rally(Some(p)) = s {
        if w.tile_index(p.0, p.1).is_none() {
            return false;
        }
    }
    let h = &mut w.halls[hi];
    match s {
        Setting::Repeat(on) => {
            h.repeat = on;
            if !on {
                h.waiting = false;
            }
        }
        Setting::Rally(p) => h.rally = p,
        Setting::Recruit(p) => h.recruit = p,
    }
    h.touch(true);
    true
}

/// (host) A camp's work this frame (`dt` ms): training goes on, and out
/// comes a snowballer when one is done.
pub fn tick(w: &mut World, hi: usize, dt: u32) {
    if !is_camp_of(w, hi, w.halls[hi].owner) {
        return;
    }
    let p = w.halls[hi].owner.unwrap();
    // Repeat: another one whenever the queue runs out (while the fish lasts)
    if w.halls[hi].repeat && w.halls[hi].queue == 0 {
        if crate::tower::stock(w, p, ResKind::Fish) >= TRAIN_FISH {
            crate::wall::pay(w, p, ResKind::Fish, TRAIN_FISH);
            let h = &mut w.halls[hi];
            h.queue = 1;
            h.waiting = false;
            h.touch(true);
        } else if !w.halls[hi].waiting {
            w.halls[hi].waiting = true;
            w.halls[hi].touch(true);
            crate::school::note(w, p, &format!("Training camp: waiting for fish to repeat ({} a snowballer)", TRAIN_FISH));
        }
    }
    if w.halls[hi].queue == 0 {
        return;
    }
    let h = &mut w.halls[hi];
    h.train_ms = (h.train_ms + dt).min(TRAIN_MS);
    h.touch(false);
    if h.train_ms < TRAIN_MS {
        return;
    }
    // (no room by the camp, or no igloo to live in: it waits)
    if let Some(ui) = spawn(w, hi) {
        let h = &mut w.halls[hi];
        h.queue -= 1;
        h.train_ms = 0;
        h.touch(true);
        send_off(w, hi, ui);
    }
}

/// (host) A new snowballer out of camp `hi`'s back door (like out of an
/// igloo); everybody hears of it.
fn spawn(w: &mut World, hi: usize) -> Option<usize> {
    let p = w.halls[hi].owner?;
    let mid = hall::middle(&w.halls[hi]);
    let home = (0..w.buildings.len())
        .filter(|&b| w.buildings[b].player == Some(p))
        .min_by_key(|&b| dist2((w.buildings[b].x + IGLOO_SIZE / 2, w.buildings[b].y + IGLOO_SIZE / 2), mid))?;
    let at = hall::door(&w.halls[hi]);
    let ui = w.spawn_unit(UnitKind::Snowballer, at, home);
    // (stepping out the back, like out of an igloo)
    w.units[ui].direction = (-1, -1);
    if w.role == Role::Server {
        w.send(new_unit_message(w, ui));
    }
    Some(ui)
}

/// (host) The new one goes to the rally point (or waits a little way in
/// front of the camp, out of its door), by way of a school if the camp
/// says so.
fn send_off(w: &mut World, hi: usize, ui: usize) {
    let h = &w.halls[hi];
    let (rally, recruit, owner) = (h.rally, h.recruit, h.owner);
    let wait = (h.x + hall::SIZE / 2, h.y + hall::SIZE + 2);
    let wait = if w.tile_index(wait.0, wait.1).is_some() { wait } else { (w.units[ui].x, w.units[ui].y) };
    {
        // (a crowd there spreads out a little)
        let u = &mut w.units[ui];
        u.target_pos = Some(rally.unwrap_or(wait));
        u.stray_range = 2;
    }
    let Some(p) = owner else { return };
    crate::school::news(w, p, crate::school::NewsKind::Trained, 0);
    if let Some(power) = recruit {
        let plan = crate::school::order(w, owner, power, &[ui]);
        if plan.go.is_empty() {
            let why = if plan.no_school {
                "no finished school"
            } else if plan.poor > 0 {
                "not enough fish"
            } else {
                "it couldn't"
            };
            crate::school::news(w, p, crate::school::NewsKind::NoLesson(why), 0);
        }
    }
}

// -- messages --------------------------------------------------------------------------

/// player -> host: "#camp-queue HALL N" (N < 0: cancel)
const QUEUE_PREFIX: &str = "#camp-queue ";
/// player -> host: "#camp-set HALL repeat 0|1", "... rally X Y" / "... rally -",
/// "... recruit POWER|-"
const SET_PREFIX: &str = "#camp-set ";
/// host -> everybody: "#unit-new UNIT KIND X Y IGLOO" (KIND 1: snowballer)
const NEW_UNIT_PREFIX: &str = "#unit-new ";

fn new_unit_message(w: &World, ui: usize) -> Msg {
    let u = &w.units[ui];
    let kind = (u.kind == UnitKind::Snowballer) as u8;
    Msg::Control { text: format!("{}{} {} {} {} {}", NEW_UNIT_PREFIX, ui, kind, u.x, u.y, u.igloo) }
}

/// A player's game makes penguin `ui` (and any before it it doesn't know
/// yet): the host made it (a training camp's), or a player joining a
/// running match hears of it.
pub fn make_unit(w: &mut World, ui: usize, kind: UnitKind, pos: (i32, i32), igloo: usize) {
    if igloo >= w.buildings.len() || w.tile_index(pos.0, pos.1).is_none() || ui > w.units.len() + 4096 {
        return;
    }
    while w.units.len() <= ui {
        w.spawn_unit(kind, pos, igloo);
    }
}

fn setting_text(s: Setting) -> String {
    match s {
        Setting::Repeat(on) => format!("repeat {}", on as u8),
        Setting::Rally(Some((x, y))) => format!("rally {} {}", x, y),
        Setting::Rally(None) => "rally -".into(),
        Setting::Recruit(p) => format!("recruit {}", p.map(|p| p.id().to_string()).unwrap_or_else(|| "-".into())),
    }
}

fn parse_setting(v: &[&str]) -> Option<Setting> {
    match *v.first()? {
        "repeat" => Some(Setting::Repeat(*v.get(1)? == "1")),
        "rally" if v.get(1) == Some(&"-") => Some(Setting::Rally(None)),
        "rally" => Some(Setting::Rally(Some((v.get(1)?.parse().ok()?, v.get(2)?.parse().ok()?)))),
        "recruit" => Some(Setting::Recruit(PowerKind::from_id(v.get(1)?))),
        _ => None,
    }
}

/// Train `n` more snowballers at my camp `hi` (n < 0: cancel -n).  Single
/// player and host: at once; a player: asks the host.  What the player
/// is told.
pub fn request_queue(w: &mut World, hi: usize, n: i32) -> String {
    let me = w.me;
    let r = if w.is_server() {
        queue(w, hi, me, n)
    } else {
        // (checked here for the message; the host decides)
        let have = w.halls.get(hi).map(|h| h.queue).unwrap_or(0);
        let r = if !w.halls.get(hi).is_some_and(|_| is_camp_of(w, hi, me)) {
            Err("That isn't a finished training camp of yours".to_string())
        } else if n > 0 {
            let room = MAX_QUEUE.saturating_sub(have) as i32;
            let afford = me.map(|p| crate::tower::stock(w, p, ResKind::Fish)).unwrap_or(0) / TRAIN_FISH;
            let k = n.min(room).min(afford);
            if room == 0 {
                Err(format!("The training camp's queue is full ({})", MAX_QUEUE))
            } else if k <= 0 {
                Err(format!("Not enough fish: a snowballer costs {} fish", TRAIN_FISH))
            } else {
                Ok(k)
            }
        } else {
            let k = (-n).min(have as i32);
            if k == 0 {
                Err("Nothing to cancel: the queue is empty".to_string())
            } else {
                Ok(-k)
            }
        };
        if let Ok(k) = r {
            w.send(Msg::Control { text: format!("{}{} {}", QUEUE_PREFIX, hi, k) });
            // (shown at once; the host's word follows)
            if let Some(h) = w.halls.get_mut(hi) {
                h.queue = (h.queue as i32 + k).max(0) as u32;
            }
        }
        r
    };
    let q = w.halls.get(hi).map(|h| h.queue).unwrap_or(0);
    match r {
        Ok(k) if k > 0 => format!("Training {} ({} fish): {} in the queue", plural(k as usize, "snowballer"), k * TRAIN_FISH, q),
        Ok(k) if k < 0 => format!("Cancelled {} ({} fish back): {} left in the queue", plural(-k as usize, "snowballer"), -k * TRAIN_FISH, q),
        Ok(_) => String::new(),
        Err(e) => e,
    }
}

/// Change a setting of my camp `hi` (shown at once; a player asks the host).
pub fn request_set(w: &mut World, hi: usize, s: Setting) -> bool {
    let me = w.me;
    if !set(w, hi, me, s) {
        return false;
    }
    if !w.is_server() {
        w.send(Msg::Control { text: format!("{}{} {}", SET_PREFIX, hi, setting_text(s)) });
    }
    true
}

fn plural(n: usize, one: &str) -> String {
    format!("{} {}{}", n, one, if n == 1 { "" } else { "s" })
}

/// The host heard from a player (true if it was about training camps).
pub fn host_message(w: &mut World, msg: &str, from: Option<Pid>) -> bool {
    if let Some(rest) = msg.strip_prefix(QUEUE_PREFIX) {
        let v: Vec<&str> = rest.split(' ').collect();
        if let (Some(hi), Some(n)) = (v.first().and_then(|s| s.parse::<usize>().ok()), v.get(1).and_then(|s| s.parse::<i32>().ok())) {
            let n = n.clamp(-(MAX_QUEUE as i32), MAX_QUEUE as i32);
            if let (Err(e), Some(p)) = (queue(w, hi, from, n), from) {
                crate::school::note(w, p, &e);
            }
        }
        return true;
    }
    if let Some(rest) = msg.strip_prefix(SET_PREFIX) {
        let v: Vec<&str> = rest.split(' ').collect();
        if let (Some(hi), Some(s)) = (v.first().and_then(|s| s.parse::<usize>().ok()), parse_setting(&v[1.min(v.len())..])) {
            set(w, hi, from, s);
        }
        return true;
    }
    false
}

/// A player's game heard from the host (true if it was about training
/// camps).
pub fn client_message(w: &mut World, msg: &str) -> bool {
    let Some(rest) = msg.strip_prefix(NEW_UNIT_PREFIX) else { return false };
    let v: Vec<i64> = rest.split(' ').filter_map(|s| s.parse().ok()).collect();
    if v.len() == 5 && v[0] >= 0 && v[4] >= 0 {
        let kind = if v[1] == 1 { UnitKind::Snowballer } else { UnitKind::Worker };
        let ui = v[0] as usize;
        if ui >= w.units.len() {
            make_unit(w, ui, kind, (v[2] as i32, v[3] as i32), v[4] as usize);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snowballer_costs_what_was_asked() {
        assert_eq!(TRAIN_FISH, 5);
    }

    #[test]
    fn then_school_goes_round_the_power_ups_and_back_to_none() {
        let mut p = None;
        let mut seen = Vec::new();
        for _ in 0..4 {
            p = next_recruit(p);
            seen.push(p);
        }
        assert_eq!(seen, [Some(PowerKind::DoubleSnowball), Some(PowerKind::Defense), Some(PowerKind::Range), None]);
    }

    #[test]
    fn settings_survive_a_message() {
        for s in [Setting::Repeat(true), Setting::Repeat(false), Setting::Rally(Some((12, 34))), Setting::Rally(None), Setting::Recruit(Some(PowerKind::Range)), Setting::Recruit(None)] {
            let text = setting_text(s);
            let v: Vec<&str> = text.split(' ').collect();
            assert_eq!(parse_setting(&v), Some(s), "{}", text);
        }
        assert_eq!(parse_setting(&["rally", "x", "1"]), None);
        assert_eq!(parse_setting(&["bogus"]), None);
    }
}
