//! Igloos (buildings/building.py + buildings/igloo.py): warming penguins
//! up, being taken over, smoke.
//!
//! Taking an igloo over goes by how many penguins of each team are inside.
//! The defenders (the owner's penguins) count against the invading team
//! with the most penguins inside (on a tie, the one whose penguin went in
//! last): while that team still has more penguins inside than the
//! defenders, the takeover goes up, else it goes down, both at
//! TAKEOVER_TIME for the whole way. At 100% the leading team takes the
//! igloo; back at 0% the invaders are thrown out.

use std::collections::BTreeMap;

use crate::world::*;

pub fn is_in_range(w: &World, bi: usize, x: i32, y: i32) -> bool {
    let b = &w.buildings[bi];
    if b.construction < 100 {
        return false;
    }
    !(x <= b.x - IGLOO_RANGE || x >= b.x + IGLOO_RANGE || y <= b.y - IGLOO_RANGE || y >= b.y + IGLOO_RANGE)
}

pub fn can_enter(w: &World, bi: usize, ui: usize) -> bool {
    let u = &w.units[ui];
    let owner = w.buildings[bi].player;
    // a penguin of the owner (by its own igloo too: `player` could be stale)
    let own = u.player == owner || w.buildings[u.igloo].player == owner;
    if !own {
        // an ally's igloo is not to be taken
        u.warmth >= 5 && !crate::alliance::allied(w, w.buildings[u.igloo].player, owner)
    } else {
        true
    }
}

fn unit_exit(w: &mut World, bi: usize, ui: usize) -> Step {
    // warm, but changing class: another SWITCH_MS inside first
    if w.units[ui].switch_pending && w.buildings[bi].player == w.igloo_player(ui) {
        if w.units[ui].switch_done_at.is_none() {
            w.units[ui].switch_done_at = Some(w.now().wrapping_add(crate::unit::SWITCH_MS));
        }
        return Step::Wait;
    }
    w.units[ui].state = State::Stray;
    w.buildings[bi].units_in_building.remove(&ui);
    w.units[ui].set_go_to_building(None);
    Step::Go(-1, -1)
}

/// A penguin inside the igloo: warm up, then leave (or take the igloo
/// over, for an enemy).
pub fn in_building(w: &mut World, bi: usize, ui: usize) -> Step {
    let now = w.now();
    if w.buildings[bi].jeopardy {
        // nobody leaves during an invasion (see `tick`)
        return Step::Wait;
    }
    if let Some(t) = w.units[ui].switch_done_at {
        if (now.wrapping_sub(t) as i32) < 0 {
            return Step::Wait;
        }
        crate::unit::finish_switch(w, bi, ui);
        return unit_exit(w, bi, ui);
    }
    let (warmth, max) = (w.units[ui].warmth, w.units[ui].max_warmth);
    if warmth == max {
        // warm: out you go
        return unit_exit(w, bi, ui);
    }
    let counter = w.units[ui].counter as f64;
    let wm = warmth.max(1) as f64;
    if counter + 120000.0 / wm <= now as f64 {
        if warmth > max - 2 {
            // (this used to reset the most warmth to 10, which took the
            // defense power-up's extra warmth away for good)
            w.units[ui].snowballs = 2;
            return unit_exit(w, bi, ui);
        } else if w.num_storage(bi, ResKind::Fish) > 0 {
            w.set_warmth(ui, max);
            w.add_storage(bi, ResKind::Fish, -1);
            w.units[ui].snowballs = 2;
            return unit_exit(w, bi, ui);
        } else if counter + 200000.0 / wm <= now as f64 {
            w.set_warmth(ui, max);
            w.units[ui].snowballs = 2;
            return unit_exit(w, bi, ui);
        }
    }
    Step::Wait
}

/// A penguin goes in (what that does to an invasion: see `tick`).
pub fn unit_enter(w: &mut World, bi: usize, ui: usize) {
    let up = w.units[ui].player;
    let owner = w.buildings[bi].player;
    if let Some(team) = w.igloo_player(ui) {
        // (for a tie between invaders: the last one in leads)
        let now = w.now();
        w.buildings[bi].entered_at.insert(team, now);
    }
    if up == owner {
        // the penguin now lives here (keep the igloos' lists right, or a
        // takeover of its old igloo would change its side)
        let old = w.units[ui].igloo;
        if old != bi {
            w.buildings[old].units.remove(&ui);
            w.buildings[bi].units.insert(ui);
        }
        w.units[ui].igloo = bi;
    }
}

/// (host) Once a frame: each igloo's invasion goes on - the counts, the
/// team in the lead, the takeover's progress; the takeover itself, or the
/// invaders thrown out.
pub fn tick(w: &mut World) {
    if !w.is_server() || !w.started {
        return;
    }
    let now = w.now();
    for bi in 0..w.buildings.len() {
        let owner = w.buildings[bi].player;
        // the penguins inside, per team
        let mut counts: BTreeMap<Pid, u16> = BTreeMap::new();
        for &u in &w.buildings[bi].units_in_building {
            if let Some(team) = w.igloo_player(u) {
                *counts.entry(team).or_insert(0) += 1;
            }
        }
        let defenders = owner.and_then(|o| counts.get(&o).copied()).unwrap_or(0);
        let mut invaders: Vec<(Pid, u16)> = counts.iter().filter(|&(&p, _)| Some(p) != owner).map(|(&p, &n)| (p, n)).collect();
        if invaders.is_empty() {
            if w.buildings[bi].jeopardy {
                end_siege(w, bi);
            }
            continue;
        }
        // the team in the lead first: the most penguins inside, on a tie
        // the one that went in last
        let entered = |p: Pid| w.buildings[bi].entered_at.get(&p).copied().unwrap_or(0);
        invaders.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| (entered(b.0).wrapping_sub(now) as i32).cmp(&(entered(a.0).wrapping_sub(now) as i32))));
        let (leader, n) = invaders[0];
        let rising = n > defenders;

        let b = &w.buildings[bi];
        let progress = siege_progress(b, now);
        let mut shown: Vec<(Pid, u16)> = owner.map(|o| vec![(o, defenders)]).unwrap_or_default();
        shown.extend(invaders.iter().copied());
        let changed = !b.jeopardy || b.player_taking_over != Some(leader) || b.siege_rising != rising || b.siege_counts != shown;

        if changed && std::env::var("SNOWBALLZ_SIEGE_LOG").is_ok() {
            println!("SIEGE t={} igloo={} owner={:?} counts={:?} leader={} lead={:+} progress={}% {}", now, bi, owner, shown, leader, n as i32 - defenders as i32, progress * 100 / TAKEOVER_TIME, if rising { "up" } else { "down" });
        }
        if rising && progress >= TAKEOVER_TIME {
            // takeover! (the other teams' penguins inside now have no more
            // than the new owner's: they are thrown out next frame)
            let r = w.buildings[bi].region;
            w.set_region_player(r, Some(leader));
            // (the schools and training camps by it go with it)
            crate::hall::igloo_taken(w, bi, leader);
            end_siege(w, bi);
            continue;
        }
        if !rising && progress == 0 {
            // the invasion failed (or never got going): the invaders leave
            // (cold, so they don't walk straight back in)
            let out: Vec<usize> = w.buildings[bi].units_in_building.iter().copied().filter(|&u| w.igloo_player(u) != owner).collect();
            for u in out {
                w.set_warmth(u, 4);
                unit_exit(w, bi, u);
            }
            end_siege(w, bi);
            continue;
        }
        if changed {
            let b = &mut w.buildings[bi];
            b.jeopardy = true;
            b.player_taking_over = Some(leader);
            b.siege_ms = progress;
            b.siege_at = now;
            b.siege_rising = rising;
            b.siege_counts = shown;
            w.send_siege(bi);
        }
    }
}

fn end_siege(w: &mut World, bi: usize) {
    if std::env::var("SNOWBALLZ_SIEGE_LOG").is_ok() {
        println!("SIEGE t={} igloo={} over: owner={:?}", w.now(), bi, w.buildings[bi].player);
    }
    let b = &mut w.buildings[bi];
    b.jeopardy = false;
    b.siege_ms = 0;
    b.siege_rising = false;
    b.siege_counts.clear();
    b.entered_at.clear();
    w.send_siege(bi);
}

/// Draw the smoke of the chimney (and make new puffs).
pub fn draw_smoke(w: &mut World, bi: usize) {
    let smoke_tex = w.tex.smoke;
    let elev = w.tiles[w.buildings[bi].tile].elevation;
    let (bx, by) = (w.buildings[bi].x, w.buildings[bi].y);
    let old = std::mem::take(&mut w.buildings[bi].smoke);
    let mut new = Vec::with_capacity(old.len() + 1);
    for ((x, y), life) in old {
        let dx = (bx * 32) as f64 + x;
        let dy = (by * 32) as f64 + y - elev * ELEV_MULT;
        let (opc, s) = if life > 0 { (life as f64 / 60.0, life as f64 / 60.0) } else { (0.0, 0.0) };
        let s = 1.0 - s + 0.7;
        smoke_tex.draw(dx, dy, [1.0, 1.0, 1.0, opc as f32], s);
        let a = (w.rng.randint(0, 1) as f64 - 0.5).max(0.0);
        let life = life - 1;
        if life > 0 {
            new.push(((x + a, y - 0.5), life));
        }
    }
    if !w.buildings[bi].units_in_building.is_empty() {
        let now = w.now();
        if now > w.buildings[bi].smoke_counter.wrapping_add(100) {
            w.buildings[bi].smoke_counter = now;
            let sx = SMOKE_START.0 + w.rng.randint(-2, 2) as f64;
            new.push(((sx, SMOKE_START.1), 60));
        }
    }
    w.buildings[bi].smoke = new;
}
