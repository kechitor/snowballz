//! Drawing a game frame (display.py) - which also runs the clock of the day
//! and moves the penguins, like the original.

use crate::backgrounds;
use crate::clock;
use crate::game::Session;
use crate::gfx;
use crate::hud;
use crate::igloo;
use crate::settings;
use crate::snowball;
use crate::unit;
use crate::world::*;

/// Draw a penguin (into the draw buffer; the warmth bar and group number
/// straight away).
fn draw_unit(w: &mut World, ui: usize, dt: f64) {
    let t = gfx::time();
    if w.units[ui].direction == (0, 0) {
        w.units[ui].direction = (0, 1);
    }
    let (x, y) = w.units[ui].sprite_xy(t);
    let dir = w.units[ui].direction;
    let sheet = sheet_name(w, &w.units[ui]);
    let feet = sheet.as_deref().and_then(|s| w.tex.penguins.get(s)).map(|p| p.feet[dir_index(dir)]);
    // gathering: drawn on a ring round what it gathers
    let spot = gather_spot(w, &w.units[ui], x, y, feet);
    {
        let u = &mut w.units[ui];
        let gathering = spot.is_some();
        // into or out of a gathering sprite: its feet stay where they were
        if let (Some(f), Some(was), true) = (feet, u.drawn_feet, gathering || u.drawn_gathering) {
            u.gather_shift.0 += was.0 - f.0;
            u.gather_shift.1 += was.1 - f.1;
        }
        u.drawn_feet = feet;
        u.drawn_gathering = gathering;
        // then sprung onto the ring (or back): starting and stopping gently
        let aim = spot.map(|s| s.aim).unwrap_or((0.0, 0.0));
        let mut left = (dt / 1000.0).min(0.1);
        while left > 0.0 {
            let h = left.min(1.0 / 120.0);
            left -= h;
            for (s, v, a) in [(&mut u.gather_shift.0, &mut u.gather_vel.0, aim.0), (&mut u.gather_shift.1, &mut u.gather_vel.1, aim.1)] {
                *v += ((a - *s) * GATHER_SPRING * GATHER_SPRING - *v * 2.0 * GATHER_SPRING) * h;
                *s += *v * h;
            }
        }
    }
    let shift = w.units[ui].gather_shift;
    let (x, y) = (x + shift.0, y + shift.1);
    w.units[ui].draw_x = x;
    w.units[ui].draw_y = y;
    let color = w.glcolor(w.igloo_player(ui));
    // hit (its warmth went down): a quick blue flash
    let now = w.now();
    {
        let u = &mut w.units[ui];
        // (not when it was only capped at a lower most warmth: a class
        // change, a lost defense power-up)
        if u.warmth < u.drawn_warmth && u.warmth < u.max_warmth {
            u.hit_at = Some(now);
        }
        u.drawn_warmth = u.warmth;
    }
    let flash = match w.units[ui].hit_at {
        // (full strength for the first part, then fading)
        Some(t) if now.wrapping_sub(t) < HIT_FLASH_MS => ((1.0 - now.wrapping_sub(t) as f32 / HIT_FLASH_MS as f32) / 0.6).min(1.0),
        _ => 0.0,
    };
    let tint = |c: [f32; 4]| -> [f32; 4] {
        let b = [0.12, 0.38, 1.0];
        [c[0] * (1.0 - flash * (1.0 - b[0])), c[1] * (1.0 - flash * (1.0 - b[1])), c[2] * (1.0 - flash * (1.0 - b[2])), c[3]]
    };

    if w.view.zoom < 0.5 {
        // so far out: just a box
        let alpha = (1.0 - (w.view.zoom - 0.2) / 0.2).min(1.0) as f32;
        gfx::fill_rect(x, y, 32.0, 32.0, Some([color[0], color[1], color[2], alpha]));
        if alpha >= 1.0 {
            return;
        }
    }
    if w.units[ui].current_frame > 9 {
        w.units[ui].current_frame = 0;
    }
    let u = &w.units[ui];
    let frame = u.current_frame.clamp(0, 9) as usize;
    let p = &w.tex.penguins;
    let (tex, outfit) = match &sheet {
        None => {
            let (t, o) = w.tex.frozen[u.kind.name()];
            (Some(t), Some(o))
        }
        Some(s) => {
            // (the outfit sheet: "worker" + the name, but walking it's the kind's own)
            let o = match s.strip_prefix("walk") {
                Some("") => format!("{}walk", u.kind.name()),
                Some(h) => format!("workerwalk{}", h),
                None => format!("{}{}", u.kind.name(), s),
            };
            let f = if s == "walk" && !u.moving && !crate::tower::deck_walking(w, ui) { 10 } else { frame };
            (p.get(s.as_str()).map(|x| x.get(f, dir)), p.get(o.as_str()).map(|x| x.get(f, dir)))
        }
    };
    // (up on a tower: in front of it)
    let up = crate::tower::draw_depth(w, ui);
    if u.selected {
        let sk = (1, up.map(|d| d - 0.0005).unwrap_or(y + 32.0), -x);
        w.draw_buffer.push(Rendered { key: sk, item: DrawItem::Tex { tex: w.tex.selected, x, y, color: [1.0; 4] } });
    }
    let key = (1, up.unwrap_or(y + 32.0), -x);
    if let Some(t) = tex {
        w.draw_buffer.push(Rendered { key, item: DrawItem::Tex { tex: t, x, y, color: tint([1.0; 4]) } });
    }
    if let Some(o) = outfit {
        w.draw_buffer.push(Rendered { key, item: DrawItem::Tex { tex: o, x, y, color: tint([color[0], color[1], color[2], 1.0]) } });
    }
    if let Some(s) = spot.filter(|s| s.line) {
        // a fishing line, from the rod down into the hole (once it's there)
        let tip = sheet.as_deref().and_then(|n| w.tex.penguins.get(n)).and_then(|p| p.tip[dir_index(dir)][frame]);
        let off = ((s.aim.0 - shift.0).powi(2) + (s.aim.1 - shift.1).powi(2)).sqrt();
        let alpha = (1.0 - off / 6.0).clamp(0.0, 1.0) as f32 * 0.6;
        if let (Some(tip), true) = (tip, alpha > 0.0) {
            let item = DrawItem::Line { from: (x + tip.0, y + tip.1), to: s.centre, width: 0.45, color: [0.12, 0.13, 0.18, alpha] };
            w.draw_buffer.push(Rendered { key: (key.0, key.1 + 0.01, key.2), item });
        }
    }
    if u.state == State::Frozen && w.frozen_flags {
        // a little flag in its team's colour stuck in the snow beside the ice
        // (drawn right after the ice block, in front of it)
        let fk = (1, y + 32.0 + 0.01, -x);
        let item = DrawItem::Tex { tex: w.tex.frozen_flag, x: x + 22.0, y: y - 6.0, color: [color[0], color[1], color[2], 1.0] };
        w.draw_buffer.push(Rendered { key: fk, item });
    }
    // (behind a tower's roof, or climbing inside: nothing over it)
    if !crate::tower::extras_shown(w, ui) {
        return;
    }
    for e in &u.emblems {
        let et = gfx::texture(&e.image_name);
        w.draw_buffer.push(Rendered::tex(et, x + e.offset.0 as f64, y + e.offset.1 as f64, 5, [1.0, 1.0, 1.0, e.alpha as f32]));
    }
    // warmth bar
    if u.state != State::Frozen && u.warmth < u.max_warmth {
        let m = u.max_warmth as f64;
        let wv = u.warmth as f64;
        let b = ((wv / m * 2.0) - 2.0).abs().clamp(0.0, 1.0) as f32;
        let g = (wv / m * 2.0).clamp(0.0, 1.0) as f32;
        let h = wv * 20.0 / m;
        gfx::fill_rect(x + 32.0, y + 28.0 - h, 2.0, h, Some([0.0, g, b, 1.0]));
    }
    if let Some(g) = u.group {
        // its squad number on a dark tag (white alone vanished on the snow)
        let t = g.to_string();
        let (tw, th) = w.stat_font.size_of(&t);
        gfx::fill_rect(x - 3.0, y - 2.0, tw as f64 + 6.0, th as f64 + 2.0, Some([0.07, 0.09, 0.16, 0.85]));
        w.stat_font.render(x, y, &t, [1.0; 4]);
    }
    // on its way home to change class (mine only)
    if u.switch_pending && w.igloo_player(ui) == w.me && !matches!(u.state, State::InBuilding | State::Entering) {
        let to = match u.kind {
            UnitKind::Worker => "to snowballer",
            UnitKind::Snowballer => "to worker",
        };
        let (tw, _) = w.stat_font.size_of(to);
        w.stat_font.render(x + 16.0 - tw as f64 / 2.0, y - 12.0, to, [0.1, 0.12, 0.25, 1.0]);
    }
}

/// The penguin sheet a penguin is drawn with (`Textures::penguins`), or
/// None for the frozen picture.
fn sheet_name(w: &World, u: &Unit) -> Option<String> {
    Some(match u.state {
        State::Frozen => return None,
        State::Unloading => format!("unload{}", u.holding.unwrap_or(ResKind::Fish).name()),
        State::Throwing => "throwing".into(),
        State::GettingSnowball => "getting_snowball".into(),
        // (snow is dug out with the crystal pick, like walls are built)
        State::Gathering if matches!(gathered(w, u), Some(ResKind::Crystal | ResKind::Snow | ResKind::Ice | ResKind::IceMound)) || wall_worked(w, u).is_some() || u.build_tower.is_some() || u.build_hall.is_some() || crate::tower::at(w, u.x + u.direction.0, u.y + u.direction.1).is_some() || crate::hall::at(w, u.x + u.direction.0, u.y + u.direction.1).is_some() => "gatheringcrystal".into(),
        State::Gathering => "gathering".into(),
        _ if u.kind == UnitKind::Worker && u.holding.is_some() => format!("walk{}", u.holding.unwrap().name()),
        _ => "walk".into(),
    })
}

/// What a gathering penguin works on (in the tile it faces).
fn gathered(w: &World, u: &Unit) -> Option<ResKind> {
    let (dx, dy) = u.direction;
    let r = w.tiles[w.tile_index(u.x + dx, u.y + dy)?].resource?;
    Some(w.resources[r].kind)
}

/// The wall tile a penguin works on (the tile it faces), if it is one.
fn wall_worked(w: &World, u: &Unit) -> Option<usize> {
    let (dx, dy) = u.direction;
    crate::wall::at(w, u.x + dx, u.y + dy)
}

/// How builders gather round a wall tile (like round crystal).
const WALL_RING: (f64, f64, f64) = (24.0, 18.0, 24.0);

/// How penguins gather round a resource.
struct GatherRing {
    /// where its picture is drawn, from where the map puts it
    offset: (f64, f64),
    /// flat on the ground (drawn under the penguins)
    flat: bool,
    /// the middle of it, on the ground, in its picture
    centre: (f64, f64),
    /// how far from that its gatherers stand: beside it, behind it (above)
    /// and in front of it (below: they would hide it)
    ring: (f64, f64, f64),
    /// a line from the tool into it (fishing)
    line: bool,
}

fn gather_ring(kind: ResKind) -> Option<GatherRing> {
    match kind {
        // (the hole is painted high in its tile: down to where the feet of
        // the penguins round it are)
        ResKind::Fish => Some(GatherRing { offset: (-1.0, 12.0), flat: true, centre: (17.7, 13.9), ring: (29.0, 27.0, 33.0), line: true }),
        ResKind::Crystal | ResKind::Ice => Some(GatherRing { offset: (0.0, 0.0), flat: false, centre: (16.3, 21.0), ring: (30.0, 24.0, 30.0), line: false }),
        // (the penguins gather round its edge tiles: see gather_spot)
        ResKind::Snow | ResKind::IceMound => None,
        // anything new to gather: round the middle of its tile
        k if k.gatherable() => Some(GatherRing { offset: (0.0, 0.0), flat: false, centre: (16.0, 20.0), ring: (30.0, 24.0, 30.0), line: false }),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct GatherSpot {
    /// how far to draw the penguin from its place on its tile
    aim: (f64, f64),
    /// the middle of what it gathers, in the world
    centre: (f64, f64),
    line: bool,
}

/// A gathering penguin, drawn at (x, y) with its feet at `feet` in its
/// sprite: where it should be drawn instead, on a ring round what it
/// gathers like the others there.
fn gather_spot(w: &World, u: &Unit, x: f64, y: f64, feet: Option<(f64, f64)>) -> Option<GatherSpot> {
    if u.state != State::Gathering {
        return None;
    }
    let feet = feet?;
    let (dx, dy) = u.direction;
    // building a tower (round the foot of its scaffolding), a school or a
    // training camp (round its foot)
    if let Some((spot, centre)) = crate::tower::build_spot(w, u).or_else(|| crate::hall::build_spot(w, u)) {
        let (sx, sy) = (spot.0 - (x + feet.0), spot.1 - (y + feet.1));
        let l = (sx * sx + sy * sy).sqrt();
        let reach = crate::hall::BUILD_REACH;
        let m = if l > reach { reach / l } else { 1.0 };
        return Some(GatherSpot { aim: (sx * m, sy * m), centre, line: false });
    }
    let ti = w.tile_index(u.x + dx, u.y + dy)?;
    let (centre, ring, line) = match w.tiles[ti].resource {
        // a snow mound: round the tile of it the penguin faces, like
        // round a crystal (more of them fit round its edge)
        Some(r) if matches!(w.resources[r].kind, ResKind::Snow | ResKind::IceMound) => {
            let (tx, ty) = (u.x + dx, u.y + dy);
            let g = gather_ring(ResKind::Crystal)?;
            (((tx * 32 + 16) as f64, (ty * 32 + 22) as f64 - w.elevation(tx, ty) * ELEV_MULT), g.ring, false)
        }
        Some(r) => {
            let r = &w.resources[r];
            let g = gather_ring(r.kind)?;
            ((r.x + g.offset.0 + g.centre.0, r.y + g.offset.1 + g.centre.1), g.ring, g.line)
        }
        // building a wall: round the middle of its tile's ground
        None => {
            let (tx, ty) = (u.x + dx, u.y + dy);
            wall_worked(w, u)?;
            (((tx * 32 + 16) as f64, (ty * 32 + 22) as f64 - w.elevation(tx, ty) * ELEV_MULT), WALL_RING, false)
        }
    };
    let g = GatherRing { offset: (0.0, 0.0), flat: false, centre: (0.0, 0.0), ring, line };
    let n = ((dx * dx + dy * dy) as f64).sqrt();
    let ry = if dy > 0 { g.ring.1 } else { g.ring.2 };
    let (sx, sy) = (centre.0 - dx as f64 / n * g.ring.0 - (x + feet.0), centre.1 - dy as f64 / n * ry - (y + feet.1));
    // (not far off its tile, whatever the hills)
    let l = (sx * sx + sy * sy).sqrt();
    let m = if l > 32.0 { 32.0 / l } else { 1.0 };
    Some(GatherSpot { aim: (sx * m, sy * m), centre, line: g.line })
}

/// An invaded igloo's takeover (%, in the colour of the team in the
/// lead: rising or falling) and, below it, how many
/// penguins of each team are inside - the defenders first, then the
/// invaders - and the lead of the leading invaders over the defenders.
fn draw_siege(w: &World, bi: usize, x: f64, y: f64) {
    let b = &w.buildings[bi];
    let pct = siege_progress(b, w.now()) as f64 * 100.0 / TAKEOVER_TIME as f64;
    let lc = w.glcolor(b.player_taking_over);
    let trend = if b.siege_rising { "rising" } else { "falling" };
    let (px, py) = (gfx::world_to_screen_x(x), gfx::world_to_screen_y(y));
    let f = &w.stat_font;
    let shadow = [0.0, 0.0, 0.0, 0.8];
    let text = |px: i32, py: i32, t: &str, c: [f32; 3]| {
        f.draw_screen(px + 1, py + 1, t, shadow);
        f.draw_screen(px, py, t, [c[0], c[1], c[2], 1.0]);
        px + f.size_of(t).0
    };
    text(px, py, &format!("Takeover {:.0}%, {}", pct.floor(), trend), lc);
    // defenders, invaders, and the leaders' lead
    let py = py + f.size_of("0").1;
    let white = [1.0, 1.0, 1.0];
    let mut cx = px;
    let defenders = b.siege_counts.first().filter(|&&(p, _)| Some(p) == b.player).map(|&(_, n)| n);
    let invaders = if defenders.is_some() { &b.siege_counts[1..] } else { &b.siege_counts[..] };
    cx = text(cx, py, &defenders.unwrap_or(0).to_string(), w.glcolor(b.player));
    cx = text(cx, py, " vs ", white);
    for (i, &(p, n)) in invaders.iter().enumerate() {
        if i > 0 {
            cx = text(cx, py, " / ", white);
        }
        cx = text(cx, py, &n.to_string(), w.glcolor(Some(p)));
    }
    if let Some(&(_, lead)) = invaders.first() {
        let d = lead as i32 - defenders.unwrap_or(0) as i32;
        text(cx, py, &format!("  ({:+})", d), lc);
    }
}

fn draw_building(w: &mut World, bi: usize) {
    let b = &w.buildings[bi];
    let x = (b.x * 32) as f64;
    let y = (b.y * 32) as f64 - w.tiles[b.tile].elevation * ELEV_MULT;
    w.draw_buffer.push(Rendered::tex(w.tex.igloo, x, y, 3, [1.0; 4]));
    if b.jeopardy {
        draw_siege(w, bi, x, y);
    }
    let b = &w.buildings[bi];
    let Some(owner) = b.player else { return };
    let marker_y = y + ((IGLOO_SIZE - 1) * 32) as f64;
    let mx = x + (IGLOO_SIZE * 32 - 32) as f64;
    if b.jeopardy {
        w.draw_buffer.push(Rendered::tex(w.tex.jeopardy_marker, mx, marker_y, 4, [1.0; 4]));
    } else {
        let c = w.glcolor(Some(owner));
        w.draw_buffer.push(Rendered::tex(w.tex.marker, mx, marker_y, 4, [c[0], c[1], c[2], 1.0]));
    }
    if Some(owner) == w.me {
        let mut s = Vec::new();
        if b.storage[0] != 0 {
            s.push(format!("fish: {}", b.storage[0]));
        }
        if b.storage[1] != 0 {
            s.push(format!("crystal: {}", b.storage[1]));
        }
        if b.storage[2] != 0 {
            s.push(format!("snow: {}", b.storage[2]));
        }
        if b.storage[3] != 0 {
            s.push(format!("ice: {}", b.storage[3]));
        }
        w.stat_font.render(x, marker_y + 25.0, &s.join("  "), [0.0, 0.0, 0.0, 1.0]);
    }
}

pub fn draw(s: &mut Session, w: &mut World, dt: u32) {
    crate::alerts::tick(w);
    let now = clock::now();
    gfx::set_time(now);
    let (vw, vh) = (w.view.scale_w() as f64, w.view.scale_h() as f64);

    // the time of day: half a day takes 2 minutes; resources come back at
    // midnight, frozen penguins thaw at noon (or after a minute)
    // (only the server changes the world; clients hear about it)
    if now as f64 > s.last_time_tick as f64 + TIME_TICK_MS {
        s.last_time_tick = now;
        s.time += 1;
        if s.time == 88 {
            s.time = 0;
            if w.is_server() {
                for r in 0..w.resources.len() {
                    // (snow and ice mounds never run out)
                    if w.resources[r].kind.endless() {
                        continue;
                    }
                    let q = w.rng.randint(5, 10);
                    w.set_quantity(r, q);
                }
            }
        }
        if s.time == 44 && w.is_server() {
            for ui in 0..w.units.len() {
                if w.units[ui].warmth <= 0 {
                    w.set_warmth(ui, 4);
                    let u = &mut w.units[ui];
                    u.state = State::Stray;
                    u.frozen_since = None;
                    u.moving = false;
                    u.last_tiles.clear();
                }
            }
        }
    }

    // unselect penguins that can't be ordered
    let sel: Vec<usize> = w.selected.iter().copied().collect();
    for u in sel {
        let un = &w.units[u];
        if un.warmth < 5 || matches!(un.state, State::Frozen | State::Entering | State::InBuilding) {
            w.selected.remove(&u);
            w.units[u].selected = false;
        }
    }

    gfx::clear((0, 0, 0));
    let v = w.view;
    gfx::begin_world(v.x, v.y, v.zoom);
    gfx::color4f(1.0, 1.0, 1.0, 1.0);
    s.terrain.draw(v.x, v.y, vw, vh);

    // dynamic map objects
    for d in &w.dmos {
        if d.hidden {
            continue;
        }
        let x = (d.position.0 * 32) as f64;
        let y = (d.position.1 * 32) as f64 - w.elevation(d.position.0, d.position.1) * ELEV_MULT;
        let t = gfx::texture(&d.image_name);
        let (tw, th) = (t.w as f64, t.h as f64);
        if x + tw > v.x && x < v.x + vw && y + th > v.y && y < v.y + vh + th {
            w.draw_buffer.push(Rendered::tex(t, x, y, 1, [1.0; 4]));
        }
    }
    // resources (trees, fish, ...)
    for r in &w.resources {
        let t = r.texture();
        let ring = gather_ring(r.kind);
        let off = ring.as_ref().map(|g| g.offset).unwrap_or((0.0, 0.0));
        let (x, y) = (r.x + off.0, r.y + off.1);
        if x + t.w as f64 > v.x && x < v.x + vw && y + t.h as f64 > v.y && y < v.y + vh {
            if ring.is_some_and(|g| g.flat) {
                // flat: under the penguins on its tile and round it
                let key = (1, r.y + t.h as f64 - 32.5, -x);
                w.draw_buffer.push(Rendered { key, item: DrawItem::Tex { tex: t, x, y, color: [1.0; 4] } });
            } else {
                w.draw_buffer.push(Rendered::tex(t, x, y, 1, [1.0; 4]));
            }
        }
    }

    let view4 = (v.x, v.y, vw, vh);
    crate::wall::draw(w, view4);
    crate::tower::draw(w, view4);
    crate::hall::draw(w, view4);
    let detail = settings::option_int("snowballdetail");
    if detail >= 2 {
        w.imprints.snowball.draw(now, view4);
        w.imprints.snowball_ice.draw(now, view4);
    }
    if w.footprints {
        w.imprints.foot.draw(now, view4);
    }

    // move and draw the penguins
    for ui in 0..w.units.len() {
        // when it froze (the server's brain sets it too; clients need it
        // for the thaw countdown)
        if !w.is_server() && w.units[ui].switch_pending && w.units[ui].switch_done_at.is_some_and(|t| (w.now().wrapping_sub(t) as i32) >= 0) {
            w.units[ui].switch_pending = false;
            w.units[ui].switch_done_at = None;
        }
        if w.units[ui].state == State::Frozen {
            if w.units[ui].frozen_since.is_none() {
                w.units[ui].frozen_since = Some(w.now());
            }
        } else if !w.is_server() {
            w.units[ui].frozen_since = None;
        }
        unit::move_unit(w, ui);
        unit::animate(w, ui, dt as f64);
        crate::tower::animate_on_top(w, ui);
        let (cx, cy) = w.units[ui].sprite_xy(gfx::time());
        // (climbing up or down inside a tower, in class at a school: out of sight)
        if crate::tower::hidden(w, ui) || w.units[ui].in_hall.is_some() {
            continue;
        }
        if cx + 64.0 > v.x && cx < v.x + vw + 64.0 && cy + 64.0 > v.y && cy < v.y + vh + 64.0 {
            draw_unit(w, ui, dt as f64);
        }
    }
    // igloos
    let mut visible = Vec::new();
    for bi in 0..w.buildings.len() {
        let (bx, by) = ((w.buildings[bi].x * 32) as f64, (w.buildings[bi].y * 32) as f64);
        if bx + 256.0 > v.x && bx < v.x + vw && by + 256.0 > v.y && by < v.y + vh + 246.0 {
            draw_building(w, bi);
            visible.push(bi);
        }
    }
    let mut buf = std::mem::take(&mut w.draw_buffer);
    buf.sort_by(|a, b| a.key.partial_cmp(&b.key).unwrap_or(std::cmp::Ordering::Equal));
    for r in &buf {
        match &r.item {
            DrawItem::Tex { tex, x, y, color } => tex.draw(*x, *y, *color, 1.0),
            DrawItem::Line { from, to, width, color } => {
                let width = (width * gfx::transform().2).max(0.6);
                gfx::draw_line_smooth(from.0, from.1, to.0, to.1, width, *color);
            }
        }
    }
    buf.clear();
    w.draw_buffer = buf;

    if settings::get_option("smoke") == "1" {
        for bi in visible {
            igloo::draw_smoke(w, bi);
        }
    }
    if detail == 3 {
        let tex = w.tex.snowparticle;
        let t = gfx::time();
        w.particles.retain(|p| p.run(t, &tex));
    }

    // snowballs
    let mut i = 0;
    while i < w.snowballs.len() {
        if snowball::move_snowball(w, i) {
            w.snowballs.remove(i);
        } else {
            let sb = &w.snowballs[i];
            w.tex.snowball[0].draw(sb.x, sb.y, [1.0; 4], 1.0);
            w.tex.snowball[1].draw(sb.shadow_x, sb.shadow_y, [1.0; 4], 1.0);
            i += 1;
        }
    }

    crate::wall::draw_bars(w, view4);
    crate::tower::draw_labels(w, view4);
    crate::hall::draw_labels(w, view4);
    w.imprints.moves.draw(now, view4);
    w.imprints.run_moves.draw(now, view4);
    w.imprints.gather_moves.draw(now, view4);

    // selection box
    if let (Some((x, y)), Some((x2, y2))) = (w.select_box_start, w.select_box_end) {
        gfx::fill_rect(x, y, x2 - x, y2 - y, Some([0.0, 0.3, 0.3, 0.3]));
    }
    // the box round wall tiles (ice, taking down)
    if let Some((x, y, bw, bh)) = crate::wall::drag_box(w) {
        let c = if w.wall_mode == Some(crate::wall::WallMode::Ice) { [0.45, 0.8, 1.0, 0.22] } else { [1.0, 0.45, 0.3, 0.22] };
        gfx::fill_rect(x, y, bw, bh, Some(c));
    }

    let mut darkness = ((s.time - 44).abs() * 2 - 20).max(0) as f32 / 255.0;
    darkness = darkness.min(1.0);
    w.flakes.run(darkness > 0.05, gfx::time(), &mut w.rng, view4);

    // the HUD, at screen resolution
    gfx::begin_ui();
    let (sw, sh) = (w.view.w as f64, w.view.h as f64);
    if settings::get_option("daynight") == "1" {
        gfx::fill_rect(0.0, 0.0, sw, sh, Some([0.0, 0.0, 0.0, darkness]));
    }
    hud::draw_resources(w);
    hud::draw_panel(w);
    s.minimap.draw(w);
    if w.show_fps {
        w.chat_font.render(sw - 130.0, sh - 30.0, &format!("FPS: {}", s.fps.round() as i64), [1.0, 1.0, 0.3, 1.0]);
    }
    draw_thaw_countdown(s, w, now);
    draw_drop_countdown(w, now);
    crate::hud::draw_squads(w);
    crate::hud::draw_wall_mode(w);
    crate::hud::draw_hall_hint(w);
    crate::hud::draw_alert(w);
    crate::hud::draw_crystal_race(w);
    crate::hud::draw_alliances(w);
    crate::hud::draw_chat(w);
    draw_countdown(s, w);
    if w.spectating {
        // a banner at the bottom
        let text = "Spectating - you were defeated  (Esc: menu)";
        let (tw, th) = w.chat_font.size_of(text);
        let (tw, th) = (tw as f64, th as f64);
        let (x, top) = ((sw - tw) / 2.0, sh - hud::MARGIN - th - 20.0);
        crate::glass::panel(x - 18.0, top, tw + 36.0, th + 20.0);
        crate::glass::text(w.chat_font, x, top + 10.0, text, crate::glass::TEXT);
    }
    if let Some(m) = &s.game_menu {
        m.draw();
    }
    if s.use_cursor {
        let (mx, my) = gfx::mouse_pos();
        s.cursor.draw(mx as f64, sh - 64.0 - my as f64, [1.0; 4], 1.0);
    }
    // fade the loading screen out
    if s.loading_alpha > 0.0 {
        s.loading_alpha -= 0.05;
        gfx::fill_rect(0.0, 0.0, sw, sh, Some([0.0, 0.0, 0.0, s.loading_alpha]));
        backgrounds::draw("loading", s.loading_alpha.max(0.0));
    }
    gfx::present();
}

/// How long a hit penguin flashes blue (ms).
const HIT_FLASH_MS: u32 = 160;

/// How quickly gathering penguins spring onto their ring (per second;
/// settled in about 5 / this).
const GATHER_SPRING: f64 = 11.0;

/// One tick of the time of day (88 ticks a day: 4 minutes).
pub const TIME_TICK_MS: f64 = 2.0 * 1000.0 * 60.0 / 44.0;

/// Milliseconds until noon, when every frozen penguin thaws.
pub fn ms_until_noon(s: &Session, now: u32) -> u32 {
    // ticks still to come until the time of day is 44
    let k = (43 - s.time).rem_euclid(88) + 1;
    let next = s.last_time_tick as f64 + TIME_TICK_MS - now as f64;
    (next.max(0.0) + (k - 1) as f64 * TIME_TICK_MS) as u32
}

/// When this frozen penguin thaws, in milliseconds from now: next to its
/// own igloo after `THAW_AT_IGLOO_MS`, anywhere after `THAW_MS` (or at
/// noon, if that comes first).
pub fn thaw_in(s: &Session, w: &World, ui: usize, now: u32) -> u32 {
    let u = &w.units[ui];
    let since = u.frozen_since.unwrap_or(now);
    let noon = ms_until_noon(s, now).min(unit::THAW_MS.saturating_sub(now.wrapping_sub(since)));
    if unit::near_own_igloo(w, ui, 3) {
        let igloo = unit::THAW_AT_IGLOO_MS.saturating_sub(now.wrapping_sub(since));
        // (the brain looks every few hundred milliseconds)
        return igloo.min(noon);
    }
    noon
}

/// The frozen penguin under the mouse pointer, if any.
pub fn frozen_under_mouse(w: &World) -> Option<usize> {
    let (mx, my) = gfx::mouse_pos();
    let (px, py) = (w.view.x + mx as f64 / w.view.zoom, w.view.y + my as f64 / w.view.zoom);
    let t = gfx::time();
    // the one drawn on top (lowest on the screen) wins
    (0..w.units.len())
        .filter(|&u| w.units[u].state == State::Frozen)
        .filter(|&u| {
            let (x, y) = w.units[u].sprite_xy(t);
            px >= x && px < x + 32.0 && py >= y && py < y + 32.0
        })
        .max_by(|&a, &b| w.units[a].sprite_xy(t).1.partial_cmp(&w.units[b].sprite_xy(t).1).unwrap_or(std::cmp::Ordering::Equal))
}

/// "Thaws in 0:23" over the frozen penguin under the pointer and over the
/// one clicked last.
fn draw_thaw_countdown(s: &Session, w: &mut World, now: u32) {
    if w.inspected.is_some_and(|u| u >= w.units.len() || w.units[u].state != State::Frozen) {
        w.inspected = None;
    }
    let hover = if s.game_menu.is_none() { frozen_under_mouse(w) } else { None };
    let mut show: Vec<usize> = hover.into_iter().collect();
    if let Some(u) = w.inspected {
        if Some(u) != hover {
            show.push(u);
        }
    }
    let sh = w.view.h as f64;
    let t = gfx::time();
    for ui in show {
        let left = thaw_in(s, w, ui, now);
        let secs = (left + 999) / 1000;
        let text = if secs == 0 { "Thawing...".to_string() } else { if secs >= 60 {
            format!("Thaws in {}m {:02}s", secs / 60, secs % 60)
        } else {
            format!("Thaws in {}s", secs)
        } };
        let (x, y) = w.units[ui].sprite_xy(t);
        let cx = (x + 16.0 - w.view.x) * w.view.zoom;
        let top = (y - w.view.y) * w.view.zoom;
        let (tw, th) = w.chat_font.size_of(&text);
        let (tw, th) = (tw as f64, th as f64);
        let (bx, bh) = ((cx - tw / 2.0).round(), th + 12.0);
        let btop = (top - 8.0 - bh).round();
        let _ = sh;
        crate::glass::tinted_panel(bx - 12.0, btop, tw + 24.0, bh, bh / 2.0, crate::glass::GLASS, crate::glass::EDGE);
        crate::glass::text(w.chat_font, bx, btop + 6.0, &text, [0.75, 0.92, 1.0, 1.0]);
    }
}

/// Top middle: "Power-ups in 42s" (and "New power-ups!" right after a drop).
fn draw_drop_countdown(w: &World, now: u32) {
    use crate::glass;
    let Some(at) = w.powerup_drop_at else { return };
    let (sw, sh) = (w.view.w as f64, w.view.h as f64);
    let fresh = w.powerup_dropped_at.is_some_and(|t| now.wrapping_sub(t) < 4000);
    let left = at.wrapping_sub(now) as i32;
    let secs = (left.max(0) as u32).div_ceil(1000);
    let text = if fresh {
        "New power-ups on the map!".to_string()
    } else if left <= 0 {
        "Power-ups dropping...".to_string()
    } else {
        format!("Power-ups in {}s", secs)
    };
    let soon = !fresh && secs <= 5;
    let font = w.chat_font;
    // a pill: a ring filling up to the drop with the orb in it, the text
    let (number, prefix) = if fresh || left <= 0 { (String::new(), text.clone()) } else { (format!("{}s", secs), "Power-ups in ".to_string()) };
    let (pw, nw) = (glass::text_w(font, &prefix), glass::text_w(font, &number));
    let h = 44.0;
    let width = 8.0 + 30.0 + 12.0 + pw + nw + 18.0;
    let x = ((sw - width) / 2.0).round();
    let top = hud::MARGIN;
    glass::tinted_panel(x, top, width, h, h / 2.0, glass::GLASS, glass::EDGE);
    let (cx, cy) = (x + 8.0 + 15.0, top + h / 2.0);
    let done = if fresh || left <= 0 { 1.0 } else { 1.0 - left as f64 / crate::plugins::DROP_EVERY_MS as f64 };
    if gfx::arc(cx, cy, 12.5, 15.5, 1.0, [1.0, 1.0, 1.0, 0.15]) {
        gfx::arc(cx, cy, 12.5, 15.5, done, if soon || fresh { glass::GOLD } else { glass::ICE });
    }
    // (the orb fills about 18 of the picture's 32 pixels, centred at 15,16)
    let orb = gfx::texture("plugins/powerup/powerup.png");
    orb.draw((cx - 15.0).round(), (sh - (cy - 16.0) - 32.0).round(), [1.0; 4], 1.0);
    let ty = top + (h - glass::text_h(font, &prefix)) / 2.0;
    let color = if fresh {
        [1.0, 0.95, 0.55, 1.0]
    } else if soon {
        [1.0, 0.85, 0.4, 1.0]
    } else {
        glass::TEXT
    };
    let tx = cx + 15.0 + 12.0;
    glass::text(font, tx, ty, &prefix, color);
    glass::text(font, tx + pw, ty, &number, if soon { glass::GOLD } else { glass::ICE });
}

/// The start countdown (3, 2, 1, Go!) over the middle of the screen.
fn draw_countdown(s: &Session, w: &World) {
    let now = crate::sdl::ticks();
    let (sw, sh) = (w.view.w as f64, w.view.h as f64);
    let (text, frac, color) = if let Some(t) = s.countdown_until {
        let left = t.wrapping_sub(now) as i32;
        if left <= 0 {
            return;
        }
        let n = (left as u32).div_ceil(1000);
        // (each number fades as its second runs out)
        let frac = (left as u32 % 1000) as f32 / 1000.0;
        (n.to_string(), if frac == 0.0 { 1.0 } else { frac }, [1.0, 1.0, 1.0])
    } else if let Some(t) = s.go_until {
        let left = t.wrapping_sub(now) as i32;
        if left <= 0 {
            return;
        }
        ("Go!".to_string(), left as f32 / crate::game::GO_MS as f32, [0.55, 1.0, 0.55])
    } else {
        return;
    };
    if s.countdown_until.is_some() {
        gfx::fill_rect(0.0, 0.0, sw, sh, Some([0.03, 0.05, 0.12, 0.35]));
    }
    let big = w.chat_font.with_size(((sh / 4.5).round() as u32).clamp(60, 220));
    let (tw, th) = big.size_of(&text);
    let a = (0.35 + 0.65 * frac).min(1.0);
    let (x, y) = ((sw - tw as f64) / 2.0, (sh - th as f64) / 2.0);
    // a dark outline, then the text
    for (dx, dy) in [(-3.0, 0.0), (3.0, 0.0), (0.0, -3.0), (0.0, 3.0), (-2.0, -2.0), (2.0, 2.0), (-2.0, 2.0), (2.0, -2.0)] {
        big.render(x + dx, y + dy, &text, [0.05, 0.08, 0.2, a * 0.8]);
    }
    big.render(x, y, &text, [color[0], color[1], color[2], a]);
    if s.countdown_until.is_some() {
        let sub = "Get ready!";
        let (stw, _) = w.chat_font.size_of(sub);
        w.chat_font.render((sw - stw as f64) / 2.0, y - 34.0, sub, [1.0, 1.0, 1.0, 0.9]);
    }
}
