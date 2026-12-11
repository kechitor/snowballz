//! Formations (F): selected snowballers that keep a loose battle order
//! whenever they are sent somewhere, standing or on the way: defense
//! carriers in front, rapid-fire (and plain) snowballers in the middle,
//! range carriers at the back.  Once there they act as usual (fight,
//! wander about a little); F again leaves them on their own.
//!
//! The host decides (only it knows who carries which power-up); a player's
//! game asks with a control message.

use crate::plugins::{self, PowerKind};
use crate::world::*;

const PREFIX: &str = "#formation ";

/// Tiles between the rows (front to back) and between neighbours in a row.
const ROW_GAP: f64 = 2.0;
const COL_GAP: f64 = 1.0;
/// Rows wider than this many penguins start another row behind.
const MAX_ROW: usize = 7;

fn in_formation(w: &World, u: usize) -> bool {
    w.units[u].formation && w.units[u].kind == UnitKind::Snowballer
}

/// The selected snowballers (mine).
fn selected_snowballers(w: &World) -> Vec<usize> {
    let mut v: Vec<usize> = w.selected.iter().copied().filter(|&u| w.units[u].kind == UnitKind::Snowballer).collect();
    v.sort_unstable();
    v
}

/// Are all the selected snowballers in formation (the button lights up)?
pub fn selected_on(w: &World) -> bool {
    let sb = selected_snowballers(w);
    !sb.is_empty() && sb.iter().all(|&u| w.units[u].formation)
}

/// F / the button: the selected snowballers form up, or (all in formation
/// already) break it up.
pub fn toggle(w: &mut World) {
    let sb = selected_snowballers(w);
    if sb.is_empty() {
        w.notice("Select some snowballers first: they march in formation");
        return;
    }
    let on = !sb.iter().all(|&u| w.units[u].formation);
    if w.is_server() {
        let me = w.me;
        set(w, me, &sb, on);
    } else {
        for &u in &sb {
            w.units[u].formation = on;
        }
        let list: Vec<String> = sb.iter().map(|u| u.to_string()).collect();
        w.send(crate::net::Msg::Control { text: format!("{}{} {}", PREFIX, on as u8, list.join(",")) });
    }
    let n = sb.len();
    let s = if n == 1 { "" } else { "s" };
    if on {
        w.notice(&format!("{} snowballer{} in formation: defense in front, rapid fire in the middle, range at the back", n, s));
    } else {
        w.notice(&format!("{} snowballer{} out of formation", n, s));
    }
}

/// Host: a control message from a player.
pub fn host_message(w: &mut World, msg: &str, from: Option<Pid>) -> bool {
    let Some(rest) = msg.strip_prefix(PREFIX) else { return false };
    let mut it = rest.splitn(2, ' ');
    let on = it.next() == Some("1");
    let ids: Vec<usize> = it.next().unwrap_or("").split(',').filter_map(|v| v.trim().parse().ok()).filter(|&u| u < w.units.len()).collect();
    if from.is_some() {
        set(w, from, &ids, on);
    }
    true
}

/// Host: put these snowballers of `player` in formation (and form up where
/// they stand, or where they are going) or out of it.
pub fn set(w: &mut World, player: Option<Pid>, ids: &[usize], on: bool) {
    let ids: Vec<usize> = ids.iter().copied().filter(|&u| w.igloo_player(u) == player && w.units[u].kind == UnitKind::Snowballer).collect();
    for &u in &ids {
        w.units[u].formation = on;
    }
    if !on || ids.is_empty() {
        return;
    }
    let out: Vec<usize> = ids.iter().copied().filter(|&u| !matches!(w.units[u].state, State::InBuilding | State::Entering)).collect();
    if out.is_empty() {
        return;
    }
    let centre = centroid(w, &out);
    // on the way somewhere: form up there; standing: right here
    let goals: Vec<(f64, f64)> = out
        .iter()
        .filter_map(|&u| {
            let un = &w.units[u];
            un.target_pos.filter(|t| (t.0 - un.x).abs().max((t.1 - un.y).abs()) > 2).map(|t| (t.0 as f64, t.1 as f64))
        })
        .collect();
    let (anchor, run_mode) = if goals.len() * 2 >= out.len() && !goals.is_empty() {
        let k = goals.len() as f64;
        let a = goals.iter().fold((0.0, 0.0), |a, g| (a.0 + g.0 / k, a.1 + g.1 / k));
        (a, out.iter().any(|&u| w.units[u].run_mode))
    } else {
        (centre, false)
    };
    arrange(w, &out, anchor, centre, run_mode);
}

/// Host: the selected penguins `units` sent to `pos` (right click): the
/// ones in formation take their places round it, the rest go as usual.
pub fn order(w: &mut World, units: &[usize], pos: (i32, i32), run_mode: bool) {
    let n = units.len();
    let (form, rest): (Vec<usize>, Vec<usize>) = units.iter().partition(|&&u| in_formation(w, u) && !matches!(w.units[u].state, State::Entering | State::InBuilding));
    // an igloo, a wall or a penguin clicked: that's a job, not a place
    let plain_ground = w.tile(pos.0, pos.1).is_some_and(|t| t.building.is_none() && t.tower.is_none() && t.hall.is_none())
        && crate::wall::at(w, pos.0, pos.1).is_none()
        && !(0..w.units.len()).any(|o| (w.units[o].x, w.units[o].y) == pos && !units.contains(&o));
    if form.len() < 2 || !plain_ground {
        for &u in units {
            crate::unit::set_job(w, u, pos, run_mode, n);
        }
        return;
    }
    for &u in &rest {
        crate::unit::set_job(w, u, pos, run_mode, n);
    }
    let centre = centroid(w, &form);
    arrange(w, &form, (pos.0 as f64, pos.1 as f64), centre, run_mode);
}

fn centroid(w: &World, us: &[usize]) -> (f64, f64) {
    let k = us.len().max(1) as f64;
    us.iter().fold((0.0, 0.0), |a, &u| (a.0 + w.units[u].x as f64 / k, a.1 + w.units[u].y as f64 / k))
}

/// Which way the formation faces: the way it is going; standing, towards
/// the nearest enemy penguin, else the way the penguins look.
fn facing(w: &World, us: &[usize], anchor: (f64, f64), from: (f64, f64)) -> (f64, f64) {
    let (dx, dy) = (anchor.0 - from.0, anchor.1 - from.1);
    let d = (dx * dx + dy * dy).sqrt();
    if d >= 2.0 {
        return (dx / d, dy / d);
    }
    let me = w.igloo_player(us[0]);
    let enemy = (0..w.units.len())
        .filter(|&o| w.igloo_player(o) != me && w.units[o].warmth > 0 && !matches!(w.units[o].state, State::InBuilding | State::Entering))
        .map(|o| (w.units[o].x as f64 - anchor.0, w.units[o].y as f64 - anchor.1))
        .filter(|v| v.0.hypot(v.1) <= 25.0)
        .min_by(|a, b| a.0.hypot(a.1).partial_cmp(&b.0.hypot(b.1)).unwrap_or(std::cmp::Ordering::Equal));
    if let Some((ex, ey)) = enemy {
        let d = ex.hypot(ey);
        if d > 0.5 {
            return (ex / d, ey / d);
        }
    }
    let (sx, sy) = us.iter().fold((0.0, 0.0), |a, &u| (a.0 + w.units[u].direction.0 as f64, a.1 + w.units[u].direction.1 as f64));
    let d = sx.hypot(sy);
    if d > 0.1 {
        (sx / d, sy / d)
    } else {
        (0.0, 1.0)
    }
}

/// Send each of `us` to its place: rows across the way they face, the
/// first row at `anchor`, the others behind it.
fn arrange(w: &mut World, us: &[usize], anchor: (f64, f64), from: (f64, f64), run_mode: bool) {
    let f = facing(w, us, anchor, from);
    let side = (-f.1, f.0);
    // the rows, front to back
    let mut bands: [Vec<usize>; 3] = Default::default();
    for &u in us {
        let band = match plugins::power_of(w, u) {
            Some(PowerKind::Defense) => 0,
            Some(PowerKind::Range) => 2,
            _ => 1,
        };
        bands[band].push(u);
    }
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for mut b in bands.into_iter().filter(|b| !b.is_empty()) {
        // left to right as they stand now, so they don't cross over
        b.sort_by(|&a, &c| {
            let pa = w.units[a].x as f64 * side.0 + w.units[a].y as f64 * side.1;
            let pc = w.units[c].x as f64 * side.0 + w.units[c].y as f64 * side.1;
            pa.partial_cmp(&pc).unwrap_or(std::cmp::Ordering::Equal)
        });
        let k = b.len().div_ceil(MAX_ROW);
        let per = b.len().div_ceil(k);
        for chunk in b.chunks(per) {
            rows.push(chunk.to_vec());
        }
    }
    let n = us.len();
    let (mw, mh) = (w.size.0 - 1, w.size.1 - 1);
    for (r, row) in rows.iter().enumerate() {
        let back = r as f64 * ROW_GAP;
        let half = (row.len() as f64 - 1.0) / 2.0;
        for (i, &u) in row.iter().enumerate() {
            let across = (i as f64 - half) * COL_GAP;
            let x = anchor.0 + side.0 * across - f.0 * back;
            let y = anchor.1 + side.1 * across - f.1 * back;
            let spot = ((x.round() as i32).clamp(0, mw), (y.round() as i32).clamp(0, mh));
            // (an igloo, a wall or another penguin on its spot would make
            // it a job: then just walk there)
            let job = w.tile_index(spot.0, spot.1).is_none_or(|ti| w.tiles[ti].building.is_some())
                || crate::wall::at(w, spot.0, spot.1).is_some()
                || (0..w.units.len()).any(|o| (w.units[o].x, w.units[o].y) == spot && !us.contains(&o));
            if job {
                crate::unit::disban(w, u);
                w.units[u].run_mode = run_mode;
                w.units[u].target_pos = Some(spot);
            } else {
                crate::unit::set_job(w, u, spot, run_mode, n);
            }
            // (its own spot, roaming a little round it)
            if w.units[u].target_pos == Some(spot) {
                w.units[u].stray_range = 1;
            }
        }
    }
}
