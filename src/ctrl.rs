//! Input in the game (ctrl.py): selecting, giving orders, scrolling,
//! zooming, groups, chat.

use crate::clock;
use crate::game::Session;
use crate::gfx;
use crate::hud::{self, PanelClick};
use crate::plugins::PowerKind;
use crate::menu;
use crate::net::Msg;
use crate::sdl;
use crate::settings;
use crate::unit;
use crate::wall::{self, WallMode};
use crate::world::*;

pub const MIN_ZOOM: f64 = 0.1;
pub const MAX_ZOOM: f64 = 3.0;

/// The smallest zoom that keeps the view inside the map.
pub fn min_zoom(w: &World) -> f64 {
    let needed = (w.view.w as f64 / (w.size.0 * 32) as f64).max(w.view.h as f64 / (w.size.1 * 32) as f64);
    MIN_ZOOM.max((needed * 10000.0).ceil() / 10000.0)
}

pub fn bind_screen(w: &mut World) {
    if w.view.zoom < min_zoom(w) {
        w.view.zoom = min_zoom(w);
    }
    let maxx = (w.size.0 * 32 - w.view.scale_w()) as f64;
    let maxy = (w.size.1 * 32 - w.view.scale_h()) as f64;
    w.view.x = w.view.x.min(maxx).max(0.0);
    w.view.y = w.view.y.min(maxy).max(0.0);
}

/// Centre the view on world position (x, y).
pub fn look_at(w: &mut World, x: f64, y: f64) {
    w.view.x = x - (w.view.scale_w() / 2) as f64;
    w.view.y = y - (w.view.scale_h() / 2) as f64;
    bind_screen(w);
}

pub fn change_zoom(w: &mut World, amount: f64, center: Option<(f64, f64)>) {
    let (cx, cy) = center.unwrap_or((w.view.x + w.view.scale_w() as f64 / 2.0, w.view.y + w.view.scale_h() as f64 / 2.0));
    w.view.zoom = min_zoom(w).max(MAX_ZOOM.min(w.view.zoom + amount));
    look_at(w, cx, cy);
}

pub fn look_at_home(w: &mut World) {
    if let Some(b) = w.buildings.iter().find(|b| b.player.is_some() && b.player == w.me) {
        let (x, y) = ((b.x * 32) as f64, (b.y * 32) as f64);
        look_at(w, x, y);
    }
}

fn scaled_mouse(w: &World) -> (f64, f64) {
    let (x, y) = gfx::mouse_pos();
    (x as f64 / w.view.zoom, y as f64 / w.view.zoom)
}

fn end_select(w: &mut World) {
    let mods = sdl::mod_state();
    let shift = mods & sdl::KMOD_SHIFT != 0;
    let ctrl = !shift && mods & sdl::KMOD_CTRL != 0;
    if !(shift || ctrl) {
        for &u in &w.selected {
            w.units[u].selected = false;
        }
        w.selected.clear();
    }
    let Some(start) = w.select_box_start else { return };
    let end = w.select_box_end.unwrap_or(start);
    let (sx, ex) = (start.0.min(end.0), start.0.max(end.0));
    let (sy, ey) = (start.1.min(end.1), start.1.max(end.1));
    let t = gfx::time();
    for ui in 0..w.units.len() {
        // (not the ones out of sight: in class, climbing in a tower)
        if w.units[ui].in_hall.is_some() || crate::tower::hidden(w, ui) {
            continue;
        }
        let (cx, cy) = w.units[ui].sprite_xy(t);
        if cx + 32.0 > sx && cx < ex && cy + 32.0 > sy && cy < ey && w.me.is_some() && w.igloo_player(ui) == w.me {
            if ctrl && w.selected.contains(&ui) {
                w.selected.remove(&ui);
                w.units[ui].selected = false;
            } else {
                w.selected.insert(ui);
                w.units[ui].selected = true;
            }
        }
    }
    w.select_box_start = None;
    w.select_box_end = None;
    // a click on a school or training camp of mine (no penguin there): its
    // panel; anywhere else it goes
    let click = (end.0 - start.0).abs() < 6.0 && (end.1 - start.1).abs() < 6.0;
    if !w.selected.is_empty() {
        w.selected_hall = None;
    } else if !(shift || ctrl) {
        w.selected_hall = if click { crate::hall::pick(w, start).filter(|&h| w.me.is_some() && w.halls[h].owner == w.me) } else { None };
    }
}

/// How soon a second order to the same penguins must follow the first to
/// count as "again" (anywhere on the map).
const ORDER_AGAIN_MS: u32 = 4000;

/// Send the selected penguins somewhere (right click; middle click, or a
/// second order soon after, runs).
/// The tile of the enemy penguin (snowballers selected) or the resource
/// (workers selected) drawn at map pixel `p`, when the tile clicked has
/// nothing of the kind itself.
fn target_under(w: &World, p: (f64, f64), tile: (i32, i32)) -> Option<(i32, i32)> {
    let me = w.me?;
    let kinds: Vec<UnitKind> = w.selected.iter().map(|&u| w.units[u].kind).collect();
    let t = crate::gfx::time();
    if kinds.contains(&UnitKind::Snowballer) {
        let enemy = |u: &Unit| {
            let p = w.buildings[u.igloo].player;
            p != Some(me) && !crate::alliance::allied(w, Some(me), p) && u.warmth > 0 && u.state != State::InBuilding
        };
        if w.units.iter().any(|u| (u.x, u.y) == tile && enemy(u)) {
            return None;
        }
        let hit = w
            .units
            .iter()
            .filter(|u| enemy(u))
            .filter(|u| {
                let (x, y) = u.sprite_xy(t);
                p.0 >= x && p.0 < x + 32.0 && p.1 >= y && p.1 < y + 32.0
            })
            .max_by(|a, b| a.sprite_xy(t).1.partial_cmp(&b.sprite_xy(t).1).unwrap_or(std::cmp::Ordering::Equal));
        if let Some(u) = hit {
            return Some((u.x, u.y));
        }
    }
    if kinds.contains(&UnitKind::Worker) {
        let here = w.tile(tile.0, tile.1)?;
        if here.building.is_some() || here.resource.is_some_and(|r| w.resources[r].kind.gatherable()) {
            return None;
        }
        let hit = w
            .resources
            .iter()
            .filter(|r| r.kind.gatherable() && r.quantity > 0)
            .filter(|r| {
                let tx = r.texture();
                p.0 >= r.x && p.0 < r.x + tx.w as f64 && p.1 >= r.y && p.1 < r.y + tx.h as f64
            })
            .max_by(|a, b| a.y.partial_cmp(&b.y).unwrap_or(std::cmp::Ordering::Equal));
        if let Some(r) = hit {
            let rt = &w.tiles[r.tile];
            return Some((rt.x, rt.y));
        }
    }
    None
}

fn set_job(w: &mut World, pos: (f64, f64), run_mode: bool) {
    if w.selected.is_empty() {
        return;
    }
    let (x, y) = pos;
    let mut tile = w.canvas_to_map(x, y);
    // (clicked on a wall section standing up from the tile below)
    if wall::at(w, tile.0, tile.1).is_none() {
        if let Some(wi) = wall::pick(w, tile) {
            tile = (w.walls[wi].x, w.walls[wi].y);
        }
    }
    // clicked on a tower's picture (not on a penguin up on it): the tower
    if wall::at(w, tile.0, tile.1).is_none() && crate::tower::at(w, tile.0, tile.1).is_none() {
        if let Some(t) = crate::tower::pick(w, (w.view.x + x, w.view.y + y)) {
            tile = (w.towers[t].x, w.towers[t].y);
        }
    }
    // clicked on a school's or a training camp's picture: that hall
    if wall::at(w, tile.0, tile.1).is_none() && crate::tower::at(w, tile.0, tile.1).is_none() && crate::hall::at(w, tile.0, tile.1).is_none() {
        if let Some(h) = crate::hall::pick(w, (w.view.x + x, w.view.y + y)) {
            tile = (w.halls[h].x, w.halls[h].y + 1);
        }
    }
    // clicked on an enemy penguin's or a resource's picture (they stand up
    // from the tile below): that tile is meant
    if wall::at(w, tile.0, tile.1).is_none() && crate::tower::at(w, tile.0, tile.1).is_none() {
        if let Some(t) = target_under(w, (w.view.x + x, w.view.y + y), tile) {
            tile = t;
        }
    }
    // the same penguins sent somewhere again (a second click, anywhere):
    // they drop everything and go there without stopping to fight or make
    // snowballs (like a middle click)
    let mut run_mode = run_mode;
    let now = w.now();
    if let Some((at, who)) = &w.last_order {
        if *who == w.selected && now.wrapping_sub(*at) < ORDER_AGAIN_MS {
            run_mode = true;
        }
    }
    w.last_order = Some((now, w.selected.clone()));
    let sel: Vec<usize> = w.selected.iter().copied().collect();
    if let Some(wi) = wall::at(w, tile.0, tile.1).filter(|&wi| w.walls[wi].built()) {
        let s = &w.walls[wi];
        let sb: Vec<usize> = sel.iter().copied().filter(|&u| w.units[u].kind == UnitKind::Snowballer).collect();
        if !sb.is_empty() && sb.iter().all(|&u| !s.in_front((w.units[u].x, w.units[u].y))) {
            w.notice("Snowballers can only knock a wall down from its front (where its arrows point)");
        }
    }
    if w.is_server() {
        crate::formation::order(w, &sel, tile, run_mode);
    } else {
        let ids = sel.iter().map(|&u| u as u16).collect();
        w.send(Msg::SetJob { pos: (tile.0 as u16, tile.1 as u16), run_mode, unit_ids: ids });
        // (the host calls their class change off)
        for &u in &sel {
            if !matches!(w.units[u].state, State::InBuilding | State::Entering) {
                w.units[u].switch_pending = false;
            }
        }
    }
    let worker = sel.iter().any(|&u| w.units[u].kind == UnitKind::Worker);
    let mx = x + w.view.x - 16.0;
    let my = y + w.view.y - 23.0;
    let color = w.me.and_then(|p| w.players.get(&p)).map(|p| p.color).unwrap_or([255; 3]);
    let t = w.tile(tile.0, tile.1).unwrap();
    let gatherable = t.resource.map(|r| w.resources[r].kind.gatherable()).unwrap_or(false);
    if run_mode || t.building.is_some() {
        w.imprints.run_moves.add_rgb(mx, my, color, now);
    } else if gatherable && worker {
        w.imprints.gather_moves.add_rgb(mx, my, color, now);
    } else {
        w.imprints.moves.add_rgb(mx, my, color, now);
    }
}

/// The oldest alliance offer to me.
fn hud_offer(w: &World) -> Option<Pid> {
    let me = w.me?;
    w.offers.iter().filter(|o| o.1 == me).min_by_key(|o| o.2).map(|o| o.0)
}

fn ally_action(w: &mut World, a: hud::AllyAction) {
    match a {
        hud::AllyAction::Offer(p) => crate::alliance::request_offer(w, p),
        hud::AllyAction::Accept(p) => crate::alliance::request_answer(w, p, true),
        hud::AllyAction::Reject(p) => crate::alliance::request_answer(w, p, false),
        hud::AllyAction::Break(p) => {
            let now = sdl::ticks();
            if w.break_confirm.is_some_and(|(q, at)| q == p && now.wrapping_sub(at) < hud::BREAK_CONFIRM_MS) {
                w.break_confirm = None;
                crate::alliance::request_break(w, p);
            } else {
                w.break_confirm = Some((p, now));
            }
        }
        hud::AllyAction::Level(p) => {
            let next = w.players.get(&p).map(|pl| pl.ai_level.next());
            if let Some(l) = next {
                crate::ai::set_level(w, p, l);
                w.notice(&format!("{} now plays at {}", w.player_name(p), l.label()));
            }
        }
        hud::AllyAction::TogglePanel => w.diplomacy_open = !w.diplomacy_open,
        hud::AllyAction::Nothing => {}
    }
}

/// A client stops showing a class change the host never made after this.
const CLIENT_SWITCH_WAIT_MS: u32 = 120_000;

/// The selected penguins go home and change class (X): workers become
/// snowballers and the other way round, 1 fish each.
pub fn switch_class(w: &mut World) {
    let sel: Vec<usize> = w.selected.iter().copied().filter(|&u| !w.units[u].switch_pending).collect();
    if sel.is_empty() {
        return;
    }
    // (counted here so a client can say it too; the host decides)
    let mut fish: std::collections::HashMap<usize, i32> = Default::default();
    let (mut sent, mut poor) = (Vec::new(), 0);
    for &u in &sel {
        let ig = w.units[u].igloo;
        let promised = w.buildings[ig].units.iter().filter(|&&o| w.units[o].switch_pending).count() as i32 * unit::SWITCH_FISH;
        let left = fish.entry(ig).or_insert(w.num_storage(ig, ResKind::Fish) - promised);
        if *left >= unit::SWITCH_FISH {
            *left -= unit::SWITCH_FISH;
            sent.push(u);
        } else {
            poor += 1;
        }
    }
    let workers = sent.iter().filter(|&&u| w.units[u].kind == UnitKind::Worker).count();
    let snowballers = sent.len() - workers;
    if w.is_server() {
        let me = w.me;
        unit::order_switch(w, me, &sent);
    } else if !sent.is_empty() {
        crate::plugins::request_switch(w, &sent);
        let now = w.now();
        for &u in &sent {
            // (shown until the host says it changed, or gives up)
            w.units[u].switch_pending = true;
            w.units[u].switch_done_at = Some(now.wrapping_add(CLIENT_SWITCH_WAIT_MS));
        }
    }
    let mut parts = Vec::new();
    if snowballers > 0 {
        parts.push(format!("{} snowballer{} to become worker{}", snowballers, if snowballers == 1 { "" } else { "s" }, if snowballers == 1 { "" } else { "s" }));
    }
    if workers > 0 {
        parts.push(format!("{} worker{} to become snowballer{}", workers, if workers == 1 { "" } else { "s" }, if workers == 1 { "" } else { "s" }));
    }
    if !parts.is_empty() {
        let n = sent.len() as i32 * unit::SWITCH_FISH;
        w.notice(&format!("Sent home {} ({} fish)", parts.join(" and "), n));
    }
    if poor > 0 {
        w.notice(&format!("Not enough fish in the igloo for {} more", poor));
    }
}

fn selected_workers(w: &World) -> Vec<usize> {
    w.selected.iter().copied().filter(|&u| w.units[u].kind == UnitKind::Worker).collect()
}

/// B / U / T: plan a snow wall, or pick wall tiles to turn into ice or to
/// take down (with workers selected).
pub fn wall_mode(w: &mut World, mode: WallMode) {
    if selected_workers(w).is_empty() {
        w.notice("Select some workers first: they build walls, towers, schools and training camps, and take walls down");
        return;
    }
    w.wall_mode = if w.wall_mode == Some(mode) { None } else { Some(mode) };
    w.wall_drag = None;
}

fn leave_wall_mode(w: &mut World) {
    w.wall_mode = None;
    w.wall_drag = None;
}

/// (Shift keeps planning)
fn done_planning(w: &mut World) {
    if sdl::mod_state() & sdl::KMOD_SHIFT == 0 {
        leave_wall_mode(w);
    }
}

fn plural(n: usize, one: &str) -> String {
    format!("{} {}{}", n, one, if n == 1 { "" } else { "s" })
}

/// A mouse button pressed while planning walls.  Left: start dragging (a
/// wall's line, or a box round tiles), or - once a wall's line is drawn -
/// put it down with its front towards the mouse.  Right: drop the drag,
/// or stop planning.
fn wall_press(w: &mut World, button: u8, tile: (i32, i32)) {
    if w.wall_mode == Some(WallMode::Tower) {
        match button {
            1 => place_tower(w),
            3 => leave_wall_mode(w),
            _ => {}
        }
        return;
    }
    if let Some(WallMode::Hall(kind)) = w.wall_mode {
        match button {
            1 => place_hall(w, kind),
            3 => leave_wall_mode(w),
            _ => {}
        }
        return;
    }
    match button {
        1 => match w.wall_drag {
            Some(d) if d.fixed => place_wall(w),
            _ => w.wall_drag = Some(wall::Drag { start: tile, end: tile, fixed: false }),
        },
        3 if w.wall_drag.is_some() => w.wall_drag = None,
        3 => leave_wall_mode(w),
        _ => {}
    }
}

/// The left button let go while planning: a wall's line is drawn (the
/// next click picks its front), or the box's tiles get their job.
fn wall_release(w: &mut World, tile: (i32, i32)) {
    let Some(mut d) = w.wall_drag.filter(|d| !d.fixed) else { return };
    d.end = tile;
    match w.wall_mode {
        Some(WallMode::Build) => w.wall_drag = Some(wall::Drag { fixed: true, ..d }),
        Some(mode) => {
            w.wall_drag = None;
            box_job(w, mode, d);
        }
        None => w.wall_drag = None,
    }
}

/// L: the selected penguins on towers come down (and stay by them).
fn leave_tower(w: &mut World) {
    let sel: Vec<usize> = w.selected.iter().copied().collect();
    let n = crate::tower::request_come_down(w, &sel);
    if n == 0 {
        w.notice("None of them is on a tower");
    } else {
        w.notice(&format!("{} coming down from the tower", plural(n, "snowballer")));
    }
}

/// Put a tower down where the mouse is (G).
fn place_tower(w: &mut World) {
    let workers = selected_workers(w);
    let (x, y) = scaled_mouse(w);
    let (ox, oy) = crate::tower::origin_at((w.view.x + x, w.view.y + y));
    match crate::tower::request_place(w, ox, oy, &workers) {
        Ok(()) => {
            w.notice(&format!("Tower placed: {} paid ({} building it)", crate::tower::cost_text(), plural(workers.len(), "worker")));
            done_planning(w);
        }
        Err(e) => w.notice(&e),
    }
}

/// Put a school or a training camp down where the mouse is.
fn place_hall(w: &mut World, kind: crate::hall::HallKind) {
    let workers = selected_workers(w);
    let (x, y) = scaled_mouse(w);
    let (ox, oy) = crate::hall::origin_at((w.view.x + x, w.view.y + y));
    match crate::hall::request_place(w, kind, ox, oy, &workers) {
        Ok(()) => {
            w.notice(&format!("{} placed: {} paid ({} building it)", kind.name(), crate::hall::cost_text(kind), plural(workers.len(), "worker")));
            done_planning(w);
        }
        Err(e) => w.notice(&e),
    }
}

/// Put the wall drawn down, its front facing the mouse.
fn place_wall(w: &mut World) {
    let workers = selected_workers(w);
    let Some((tiles, face)) = wall::planned(w) else { return };
    let Some(d) = w.wall_drag.take() else { return };
    let fits = tiles.iter().filter(|t| t.1).count();
    if fits == 0 || workers.is_empty() {
        w.notice("The wall doesn't fit there (not on trees, ice pinnacles, fish holes, crystal, snow mounds, other walls or by an igloo door)");
        return;
    }
    let have = w.me.map(|p| wall::snow_tiles(w, p)).unwrap_or(0);
    if have == 0 {
        w.notice(&format!("Not enough snow: a wall tile costs {} snow (workers gather it at snow mounds)", wall::SNOW_PER_TILE));
        return;
    }
    wall::request_plan(w, d.start, d.end, face, &workers);
    let n = fits.min(have);
    let skipped = tiles.len() - fits;
    let mut note = if skipped > 0 { format!(", {} in the way left out", skipped) } else { String::new() };
    if n < fits {
        note += &format!(", snow for {} of {}", n, fits);
    }
    w.notice(&format!("Snow wall planned: {}{}: {} snow ({} on it)", plural(n, "tile"), note, n as i32 * wall::SNOW_PER_TILE, plural(workers.len(), "worker")));
    done_planning(w);
}

/// Ice upgrade for the wall tiles in a box (U), or take them down (T).
fn box_job(w: &mut World, mode: WallMode, d: wall::Drag) {
    let workers = selected_workers(w);
    let picked = wall::in_box(w, d.start, d.end);
    match mode {
        WallMode::Ice => {
            let tiles = wall::upgradable(w, &picked);
            if tiles.is_empty() {
                w.notice("Drag over finished snow wall for an ice upgrade");
                return;
            }
            let have = w.me.map(|p| wall::ice_of(w, p)).unwrap_or(0).max(0) as usize;
            if have == 0 {
                w.notice(&format!("Not enough ice: an ice upgrade costs 1 ice for every {} tiles", wall::ICE_TILES));
                return;
            }
            let n = tiles.len().min(have * wall::ICE_TILES);
            wall::request_ice(w, &tiles, &workers);
            let short = if n < tiles.len() { format!(" (ice for {} of {})", n, tiles.len()) } else { String::new() };
            w.notice(&format!("Ice upgrade on {}{}: {} ice", plural(n, "tile"), short, wall::ice_cost(n)));
        }
        WallMode::Dismantle => {
            let tiles = wall::removable(w, &picked);
            if tiles.is_empty() {
                w.notice("Drag over wall tiles to take them down");
                return;
            }
            wall::request_dismantle(w, &tiles, &workers);
            w.notice(&format!("Taking down {} (faster from behind the wall)", plural(tiles.len(), "wall tile")));
        }
        WallMode::Build | WallMode::Tower | WallMode::Hall(_) => {}
    }
    done_planning(w);
}

/// The letter of a key (for the keys that are letters).
fn key_name(key: i32) -> &'static str {
    match key {
        sdl::K_Q => "Q",
        sdl::K_E => "E",
        sdl::K_R => "R",
        _ => "",
    }
}

/// Q / E / R, or a power-up's button: the selected snowballers without
/// that power-up go to school for it.
fn buy_power(w: &mut World, p: PowerKind) {
    let sb: Vec<usize> = w.selected.iter().copied().filter(|&u| w.units[u].kind == UnitKind::Snowballer).collect();
    if sb.is_empty() {
        w.notice("Select some snowballers first: they go to school for power-ups");
        return;
    }
    let plan = crate::school::request(w, p, &sb);
    w.notice(&crate::school::plan_text(p, &plan));
    // (where they go, marked like an order)
    if let Some(&first) = plan.go.first() {
        let (cx, cy) = plan.go.iter().fold((0, 0), |a, &u| (a.0 + w.units[u].x, a.1 + w.units[u].y));
        let n = plan.go.len() as i32;
        let at = (cx / n, cy / n);
        let near = crate::school::nearest_school(w, w.igloo_player(first), at);
        if let Some(hi) = near {
            let h = &w.halls[hi];
            let (x, y) = ((h.x * 32 + 64 - 16) as f64, ((h.y + crate::hall::SIZE) * 32 + 8 - 23) as f64 - w.elevation(h.x, h.y) * ELEV_MULT);
            let color = w.me.and_then(|p| w.players.get(&p)).map(|p| p.color).unwrap_or([255; 3]);
            let now = w.now();
            w.imprints.run_moves.add_rgb(x, y, color, now);
        }
    }
}

/// My finished training camp whose panel shows.
fn shown_camp(w: &World) -> Option<usize> {
    crate::hall::shown(w).filter(|&h| w.halls[h].kind == crate::hall::HallKind::TrainingCamp && w.halls[h].built())
}

/// Q / Train: `n` more snowballers (Shift: a batch); Del / Cancel: n < 0.
fn train(w: &mut World, n: i32) {
    let Some(hi) = shown_camp(w) else { return };
    let text = crate::camp::request_queue(w, hi, n);
    if !text.is_empty() {
        w.notice(&text);
    }
}

/// R / Repeat: the camp keeps training while the fish lasts, or stops.
fn toggle_repeat(w: &mut World) {
    let Some(hi) = shown_camp(w) else { return };
    let on = !w.halls[hi].repeat;
    if crate::camp::request_set(w, hi, crate::camp::Setting::Repeat(on)) {
        w.notice(if on {
            "Repeat on: the camp trains another snowballer whenever its queue runs out, while the fish lasts"
        } else {
            "Repeat off: the camp trains what is in its queue"
        });
    }
}

/// E / Then school: the next power-up new snowballers fetch first (or none).
fn cycle_recruit(w: &mut World) {
    let Some(hi) = shown_camp(w) else { return };
    let next = crate::camp::next_recruit(w.halls[hi].recruit);
    if !crate::camp::request_set(w, hi, crate::camp::Setting::Recruit(next)) {
        return;
    }
    let text = match next {
        Some(p) => {
            let later = if crate::school::has_school(w, w.me) { "" } else { " (once you have a school)" };
            format!("New snowballers fetch {} from a school first ({} fish each){}", p.label().to_lowercase(), crate::school::price(p), later)
        }
        None => "New snowballers go straight to the rally point".to_string(),
    };
    w.notice(&text);
}

/// The Rally point button: clears it, or says how to set it.
fn rally_button(w: &mut World) {
    let Some(hi) = shown_camp(w) else { return };
    if w.halls[hi].rally.is_some() {
        crate::camp::request_set(w, hi, crate::camp::Setting::Rally(None));
        w.notice("Rally point cleared: new snowballers wait by the camp");
    } else {
        w.notice("Right-click the map (or the minimap) where new snowballers should go");
    }
}

/// Right click with my training camp selected: new snowballers go there
/// (on the camp itself: they wait by it).
fn set_rally(w: &mut World, tile: (i32, i32)) {
    let Some(hi) = shown_camp(w) else { return };
    if w.tile_index(tile.0, tile.1).is_none() {
        return;
    }
    if crate::hall::at(w, tile.0, tile.1) == Some(hi) {
        crate::camp::request_set(w, hi, crate::camp::Setting::Rally(None));
        w.notice("Rally point cleared: new snowballers wait by the camp");
        return;
    }
    if crate::camp::request_set(w, hi, crate::camp::Setting::Rally(Some(tile))) {
        let color = w.me.and_then(|p| w.players.get(&p)).map(|p| p.color).unwrap_or([255; 3]);
        let (x, y) = ((tile.0 * 32) as f64, (tile.1 * 32 + 16 - 23) as f64 - w.elevation(tile.0, tile.1) * ELEV_MULT);
        let now = w.now();
        w.imprints.moves.add_rgb(x, y, color, now);
        w.notice("Rally point set: new snowballers from this camp go there");
    }
}

/// Its picture in the panel: look at the hall.
fn look_at_hall(w: &mut World) {
    let Some(hi) = crate::hall::shown(w) else { return };
    let (x, y) = ((w.halls[hi].x * 32 + 64) as f64, (w.halls[hi].y * 32 + 64) as f64);
    look_at(w, x, y);
}

/// Make the selected penguins squad `n` (Ctrl+n), or add them to it
/// (Shift+n).  A penguin is in one squad at a time.
pub fn make_squad(w: &mut World, n: usize, add: bool) {
    if !add {
        for u in std::mem::take(&mut w.groups[n]) {
            w.units[u].group = None;
        }
    }
    let sel: Vec<usize> = w.selected.iter().copied().collect();
    for &u in &sel {
        if let Some(g) = w.units[u].group {
            w.groups[g as usize].remove(&u);
        }
        w.units[u].group = Some(n as u8);
        w.groups[n].insert(u);
    }
    let c = w.groups[n].len();
    w.notice(&format!("Squad {}: {} penguin{}", n, c, if c == 1 { "" } else { "s" }));
}

/// The members of squad `n` that are still mine.
pub fn squad_members(w: &World, n: usize) -> Vec<usize> {
    w.groups[n].iter().copied().filter(|&u| w.igloo_player(u) == w.me).collect()
}

/// Select squad `n` (key n or its button); a second tap soon after moves
/// the view to it.
pub fn tap_squad(w: &mut World, n: usize) {
    let members = squad_members(w, n);
    if members.is_empty() {
        return;
    }
    let now = w.now();
    let again = w.last_squad_tap.is_some_and(|(m, t)| m == n && now.wrapping_sub(t) < SQUAD_DOUBLE_TAP_MS);
    w.last_squad_tap = Some((n, now));
    w.selected_hall = None;
    for &u in &w.selected {
        w.units[u].selected = false;
    }
    w.selected = members.iter().copied().collect();
    for &u in &members {
        w.units[u].selected = true;
    }
    if again {
        // the middle of the squad (penguins inside an igloo count from there)
        let (sx, sy) = members.iter().fold((0.0, 0.0), |a, &u| (a.0 + (w.units[u].x * 32) as f64, a.1 + (w.units[u].y * 32) as f64));
        let k = members.len() as f64;
        look_at(w, sx / k, sy / k);
    }
}

/// Two taps on a squad within this long: look at it.
const SQUAD_DOUBLE_TAP_MS: u32 = 400;

pub fn disban_units(w: &mut World) {
    let sel: Vec<usize> = w.selected.iter().copied().collect();
    if sel.is_empty() {
        return;
    }
    w.wall_mode = None;
    w.wall_drag = None;
    w.notice(&format!("Stopped {}: their orders and jobs are called off", plural(sel.len(), "penguin")));
    if !w.is_server() {
        let ids = sel.iter().map(|&u| u as u16).collect();
        w.send(Msg::DisbanUnits { unit_ids: ids });
    }
    for u in sel {
        unit::disban(w, u);
    }
}

fn scroll_screen(w: &mut World, pos: (i32, i32), dt: u32) {
    let (x, y) = pos;
    let mut speed = dt as f64 / 50.0 * 32.0;
    if w.view.zoom <= 1.0 {
        speed *= 2.0 - w.view.zoom;
    } else {
        speed /= w.view.zoom;
    }
    if x < 10 {
        w.view.x -= speed;
    } else if x > w.view.w - 10 {
        w.view.x += speed;
    }
    if y < 10 {
        w.view.y -= speed;
    } else if y > w.view.h - 10 {
        w.view.y += speed;
    }
    if !w.chat.chatting {
        if sdl::key_pressed(sdl::SCAN_RIGHT) || sdl::key_pressed(sdl::SCAN_D) {
            w.view.x += speed;
        }
        if sdl::key_pressed(sdl::SCAN_LEFT) || sdl::key_pressed(sdl::SCAN_A) {
            w.view.x -= speed;
        }
        if sdl::key_pressed(sdl::SCAN_UP) || sdl::key_pressed(sdl::SCAN_W) {
            w.view.y -= speed;
        }
        if sdl::key_pressed(sdl::SCAN_DOWN) || sdl::key_pressed(sdl::SCAN_S) {
            w.view.y += speed;
        }
    }
    bind_screen(w);
}

/// A key pressed while typing a chat line.
pub fn handle_chatting(w: &mut World, key: i32) {
    let names = w.other_names();
    let now = w.now();
    if let Some(line) = crate::chat::typing_key(&mut w.chat, &mut w.messages, key, &names, now) {
        if let Some(me) = w.me {
            w.player_send_msg(me, &line);
        }
    }
}

/// Keys for the chat while not typing.  Returns false if the key wasn't
/// one of them.
pub fn chat_keys(w: &mut World, key: i32) -> bool {
    let now = w.now();
    crate::chat::idle_key(&mut w.chat, &mut w.messages, key, now)
}

/// Text typed while chatting.
pub fn chat_text(w: &mut World, text: &str) {
    crate::chat::text_input(&mut w.chat, text);
}

/// Hold backspace to delete more.
pub fn chat_backspace_repeat(w: &mut World) {
    let now = w.now();
    crate::chat::backspace_repeat(&mut w.chat, now);
}

/// Handle input; false = leave the game.
pub fn handle_events(w: &mut World, s: &mut Session, dt: u32) -> bool {
    for e in gfx::events() {
        // the Escape menu takes every event while it is open
        if let Some(mut m) = s.game_menu.take() {
            if e.kind() == sdl::QUIT {
                crate::quit(0);
            }
            match m.handle(&e) {
                None => s.game_menu = Some(m),
                Some(crate::game_menu::Outcome::Resume) => clock::set_paused(false),
                Some(crate::game_menu::Outcome::Quit) => {
                    clock::set_paused(false);
                    s.quit_requested = true;
                    return false;
                }
            }
            // settings the game keeps for itself
            w.footprints = settings::get_option("footprints") != "0";
            w.frozen_flags = settings::get_option("flags") != "0";
            let cursor = settings::get_option("cursor") == "1";
            if cursor != s.use_cursor {
                s.use_cursor = cursor;
                sdl::show_cursor(!cursor);
            }
            continue;
        }
        match e.kind() {
            sdl::QUIT => crate::quit(0),
            sdl::MOUSEWHEEL => {
                if w.chat.chatting || w.chat.contains(gfx::mouse_pos()) {
                    // (over the open chat: scroll it)
                    crate::chat::scroll(&mut w.chat, e.wheel_y().signum() * 2);
                } else {
                    let z = w.view.zoom;
                    change_zoom(w, e.wheel_y() as f64 * 0.1 * z, None);
                }
            }
            sdl::KEYDOWN => {
                w.chat.swallow_text = false;
                if e.key_repeat() {
                    if w.chat.chatting && e.key_sym() == sdl::K_BACKSPACE {
                        // (held backspace is handled below)
                    }
                    continue;
                }
                let key = e.key_sym();
                if w.chat.chatting {
                    handle_chatting(w, key);
                    continue;
                }
                let shift = e.key_mod() & sdl::KMOD_SHIFT != 0;
                match key {
                    sdl::K_ESCAPE if w.wall_drag.is_some() => w.wall_drag = None,
                    sdl::K_ESCAPE if w.wall_mode.is_some() => leave_wall_mode(w),
                    sdl::K_ESCAPE if w.selected.is_empty() && crate::hall::shown(w).is_some() => w.selected_hall = None,
                    // power-ups from a school (snowballers selected)
                    sdl::K_Q | sdl::K_E | sdl::K_R if !w.selected.is_empty() => {
                        let p = crate::school::POWERS.into_iter().find(|&p| crate::school::key(p) == key_name(key)).unwrap_or(PowerKind::DoubleSnowball);
                        buy_power(w, p);
                    }
                    // a training camp's panel
                    sdl::K_Q if shown_camp(w).is_some() => train(w, if shift { crate::camp::BATCH } else { 1 }),
                    sdl::K_DELETE | sdl::K_BACKSPACE if shown_camp(w).is_some() => train(w, -1),
                    sdl::K_R if shown_camp(w).is_some() => toggle_repeat(w),
                    sdl::K_E if shown_camp(w).is_some() => cycle_recruit(w),
                    sdl::K_ESCAPE => {
                        let title = if w.spectating {
                            "You were defeated"
                        } else if s.single {
                            "Game paused"
                        } else {
                            "Menu"
                        };
                        let (quit, note) = if s.single {
                            ("Quit game", None)
                        } else if s.hosting_online {
                            ("End match", Some("You are the host: this ends the match for everybody (back to the lobby)."))
                        } else {
                            ("Leave match", Some("Back to the lobby: the computer plays on for you, and you can join again."))
                        };
                        s.game_menu = Some(crate::game_menu::GameMenu::new(title, quit, note));
                        w.select_box_start = None;
                        w.holding_mouse = false;
                        w.minimap_drag = false;
                        if s.single {
                            clock::set_paused(true);
                        }
                    }
                    sdl::K_F3 => w.show_fps = !w.show_fps,
                    sdl::K_F11 => {
                        menu::toggle_fullscreen();
                    }
                    sdl::K_HOME => look_at_home(w),
                    sdl::K_J => {
                        crate::alerts::jump(w);
                    }
                    sdl::K_SPACE => w.draw_minimap = !w.draw_minimap,
                    sdl::K_O => disban_units(w),
                    sdl::K_X if !w.selected.is_empty() => switch_class(w),
                    sdl::K_F if !w.selected.is_empty() => crate::formation::toggle(w),
                    sdl::K_B => wall_mode(w, WallMode::Build),
                    sdl::K_U => wall_mode(w, WallMode::Ice),
                    sdl::K_T => wall_mode(w, WallMode::Dismantle),
                    sdl::K_G => wall_mode(w, WallMode::Tower),
                    sdl::K_L if !w.selected.is_empty() => leave_tower(w),
                    sdl::K_P => w.diplomacy_open = !w.diplomacy_open,
                    sdl::K_Y | sdl::K_N if hud_offer(w).is_some() => {
                        let from = hud_offer(w).unwrap();
                        crate::alliance::request_answer(w, from, key == sdl::K_Y);
                    }
                    k => {
                        chat_keys(w, k);
                    }
                }
                // squads
                if (sdl::K_1..=sdl::K_9).contains(&key) {
                    let n = (key - sdl::K_0) as usize;
                    let m = e.key_mod();
                    if !w.selected.is_empty() && m & sdl::KMOD_CTRL != 0 {
                        make_squad(w, n, false);
                    } else if !w.selected.is_empty() && m & sdl::KMOD_SHIFT != 0 {
                        make_squad(w, n, true);
                    } else {
                        tap_squad(w, n);
                    }
                }
            }
            sdl::TEXTINPUT => chat_text(w, &e.text()),
            sdl::MOUSEBUTTONDOWN if s.minimap.contains(w, gfx::mouse_pos()) => {
                // the minimap: left click / drag moves the view, right
                // click sends the selected penguins there
                if let Some((tx, ty)) = s.minimap.tile_at(w, gfx::mouse_pos()) {
                    match e.button() {
                        1 => {
                            look_at(w, tx * 32.0, ty * 32.0);
                            w.minimap_drag = true;
                        }
                        3 if w.selected.is_empty() && shown_camp(w).is_some() => set_rally(w, (tx.floor() as i32, ty.floor() as i32)),
                        3 if !w.selected.is_empty() => {
                            let (x, y) = (tx.floor() as i32, ty.floor() as i32);
                            let e = w.elevation(x, y) * crate::world::ELEV_MULT;
                            let p = ((x * 32 + 16) as f64 - w.view.x, (y * 32 + 16) as f64 - w.view.y - e);
                            set_job(w, p, false);
                        }
                        _ => {}
                    }
                }
            }
            sdl::MOUSEBUTTONDOWN => {
                let pos = gfx::mouse_pos();
                let squad = if e.button() == 1 { hud::squad_at(w, pos) } else { None };
                let ally = hud::ally_click(w, pos);
                if e.button() == 1 && hud::alert_at(w, pos) {
                    crate::alerts::jump(w);
                } else if let Some(a) = ally {
                    if e.button() == 1 {
                        ally_action(w, a);
                    }
                } else if let Some(n) = squad {
                    tap_squad(w, n);
                } else if w.chat.contains(pos) {
                    // (on the open chat panel: nothing behind it)
                } else if !hud::in_panel(w, pos) {
                    let p = scaled_mouse(w);
                    if w.wall_mode.is_some() {
                        // planning walls: drag out a line (then click its
                        // front) or a box; right click drops it / stops
                        let tile = w.canvas_to_map(p.0, p.1);
                        wall_press(w, e.button(), tile);
                    } else {
                        match e.button() {
                            1 => {
                                // clicking a frozen penguin keeps its thaw countdown shown
                                w.inspected = crate::display::frozen_under_mouse(w);
                                w.select_box_start = Some((w.view.x + p.0, w.view.y + p.1));
                            }
                            2 => set_job(w, p, true),
                            3 if w.selected.is_empty() && shown_camp(w).is_some() => {
                                let tile = w.canvas_to_map(p.0, p.1);
                                set_rally(w, tile);
                            }
                            3 => set_job(w, p, false),
                            _ => {}
                        }
                    }
                    w.holding_mouse = true;
                }
            }
            sdl::MOUSEBUTTONUP => {
                let pos = gfx::mouse_pos();
                if hud::in_panel(w, pos) && e.button() == 1 {
                    match hud::panel_click(w, pos) {
                        PanelClick::Snowballers => hud::keep_kind(w, UnitKind::Snowballer),
                        PanelClick::Workers => hud::keep_kind(w, UnitKind::Worker),
                        PanelClick::Disband => disban_units(w),
                        PanelClick::SnowWall => wall_mode(w, WallMode::Build),
                        PanelClick::IceWall => wall_mode(w, WallMode::Ice),
                        PanelClick::TakeDown => wall_mode(w, WallMode::Dismantle),
                        PanelClick::Tower => wall_mode(w, WallMode::Tower),
                        PanelClick::School => wall_mode(w, WallMode::Hall(crate::hall::HallKind::School)),
                        PanelClick::TrainingCamp => wall_mode(w, WallMode::Hall(crate::hall::HallKind::TrainingCamp)),
                        PanelClick::LeaveTower => leave_tower(w),
                        PanelClick::SwitchClass => switch_class(w),
                        PanelClick::Formation => crate::formation::toggle(w),
                        PanelClick::Power(p) => buy_power(w, p),
                        PanelClick::LookAtHall => look_at_hall(w),
                        PanelClick::Train => {
                            let shift = sdl::mod_state() & sdl::KMOD_SHIFT != 0;
                            train(w, if shift { crate::camp::BATCH } else { 1 });
                        }
                        PanelClick::Untrain => train(w, -1),
                        PanelClick::Repeat => toggle_repeat(w),
                        PanelClick::Recruit => cycle_recruit(w),
                        PanelClick::Rally => rally_button(w),
                        PanelClick::Lesson(p) => {
                            let s = crate::school::price(p);
                            w.notice(&format!("{}: {}. Select snowballers and press {} ({} fish each)", p.label(), crate::school::blurb(p), crate::school::key(p), s));
                        }
                        PanelClick::Nothing => {}
                    }
                }
                if w.select_box_start.is_some() {
                    end_select(w);
                }
                if e.button() == 1 && w.wall_mode.is_some() && w.holding_mouse {
                    let (x, y) = scaled_mouse(w);
                    let tile = w.canvas_to_map(x, y);
                    wall_release(w, tile);
                }
                w.holding_mouse = false;
                w.minimap_drag = false;
            }
            _ => {}
        }
    }
    if s.game_menu.is_some() {
        return true; // no scrolling behind the menu
    }
    // (planning walls needs workers)
    if w.wall_mode.is_some() && selected_workers(w).is_empty() {
        leave_wall_mode(w);
    }
    // dragging out a wall
    if let Some(d) = w.wall_drag.filter(|d| !d.fixed && w.holding_mouse) {
        let (x, y) = scaled_mouse(w);
        let end = w.canvas_to_map(x, y);
        w.wall_drag = Some(wall::Drag { end, ..d });
    }
    chat_backspace_repeat(w);

    let page_up = !w.chat.chatting && sdl::key_pressed(sdl::SCAN_PAGEUP);
    let page_down = !w.chat.chatting && sdl::key_pressed(sdl::SCAN_PAGEDOWN);
    if page_up || page_down {
        let c = (w.view.x + w.view.scale_w() as f64 / 2.0, w.view.y + w.view.scale_h() as f64 / 2.0);
        change_zoom(w, if page_up { 0.02 } else { -0.02 }, Some(c));
    }
    scroll_screen(w, gfx::mouse_pos(), dt);
    if w.minimap_drag {
        // (dragging on the minimap; off its edge it stops at the edge)
        let (mx, my) = gfx::mouse_pos();
        if let Some((tx, ty)) = s.minimap.tile_at(w, (mx, my)) {
            look_at(w, tx * 32.0, ty * 32.0);
        }
    }
    if w.select_box_start.is_some() {
        let (x, y) = scaled_mouse(w);
        w.select_box_end = Some((x + w.view.x, y + w.view.y));
    }
    true
}
