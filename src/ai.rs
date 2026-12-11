//! The computer players (ai.py): an offensive and a revengeful
//! personality, guarding, gathering, and some trash talk; and on top of
//! that (smarts below): a difficulty of their own, a strategy that follows
//! the situation (build up, attack, defend), defending their igloos,
//! picking up power-ups, changing penguins' classes and building walls;
//! and (Normal and Hard, `buildings` below) everything else a player can
//! do: a training camp, a school and towers built by their igloos (the snow
//! and ice fetched for them), snowballers trained and sent to school for
//! power-ups, their towers manned, enemy towers climbed and fought for,
//! attacks in formation, and enemy walls by their igloos taken down.

use crate::alliance;
use crate::hall::HallKind;
use crate::plugins::PowerKind;
use crate::unit;
use crate::world::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Default)]
pub struct Ai {
    pub pid: Pid,
    units: BTreeSet<usize>,
    attacking: BTreeSet<usize>,
    guarding: BTreeSet<usize>,
    being_attacked: bool,
    warring: BTreeSet<Pid>,
    spite: HashMap<String, i32>,
    regions: BTreeSet<usize>,
    pub send_msgs: Vec<String>,
    workers: Vec<usize>,
    // the revengeful personality
    grudges: BTreeSet<Pid>,
    last_spite_increase: u32,
    last_grudge_release: u32,
    // alliances
    next_offer: Option<u32>,
    // the smarts
    next_think: u32,
    pub mode: Mode,
    next_switch: u32,
    next_wall: u32,
    walls_planned: u32,
    /// when the strategy last changed
    mode_since: u32,
    /// snowballers sent to pick up a power-up: where it lies
    runners: BTreeMap<usize, (i32, i32)>,
    /// snowballers sent home to defend
    defenders: BTreeSet<usize>,
    /// snowballers sent up its towers, or up an enemy's to take it
    tower_guards: BTreeSet<usize>,
    /// when it may put up its next building, take enemy walls down, buy
    /// power-ups (game time)
    next_build: u32,
    next_clear: u32,
    next_shop: u32,
    /// (per `Project`) no room for it until then: the next one first
    no_room_until: [u32; 3],
}

/// How well a computer player plays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AiLevel {
    /// slow to act, poor aim, no power-ups, class changes, walls or other
    /// buildings
    Easy,
    #[default]
    Normal,
    /// quick, good aim, everything
    Hard,
}

impl AiLevel {
    pub const ALL: [AiLevel; 3] = [AiLevel::Easy, AiLevel::Normal, AiLevel::Hard];

    pub fn label(self) -> &'static str {
        match self {
            AiLevel::Easy => "Easy",
            AiLevel::Normal => "Normal",
            AiLevel::Hard => "Hard",
        }
    }

    pub fn index(self) -> u8 {
        self as u8
    }

    pub fn from_index(i: u8) -> AiLevel {
        *AiLevel::ALL.get(i as usize).unwrap_or(&AiLevel::Normal)
    }

    pub fn next(self) -> AiLevel {
        AiLevel::from_index((self.index() + 1) % 3)
    }

    /// How often it thinks (ms).
    fn think_ms(self) -> u32 {
        match self {
            AiLevel::Easy => 5000,
            AiLevel::Normal => 3000,
            AiLevel::Hard => 1500,
        }
    }

    /// Its snowballers' aim: the share of further throws on target,
    /// against a player's.
    pub fn aim(self) -> f64 {
        match self {
            AiLevel::Easy => 0.6,
            AiLevel::Normal => 1.0,
            AiLevel::Hard => 1.3,
        }
    }

    /// It attacks when its warm snowballers outnumber the strongest
    /// enemy's this many times.
    fn attack_ratio(self) -> f64 {
        match self {
            AiLevel::Easy => 1.6,
            AiLevel::Normal => 1.2,
            AiLevel::Hard => 0.95,
        }
    }
}

/// The default level for new computer players (Settings).
pub fn default_level() -> AiLevel {
    AiLevel::from_index(crate::settings::get_option("ailevel").trim().parse().unwrap_or(1))
}

/// A player's level (Normal for people).
pub fn level_of(w: &World, p: Option<Pid>) -> AiLevel {
    p.and_then(|p| w.players.get(&p)).filter(|p| p.kind == PlayerKind::Ai).map(|p| p.ai_level).unwrap_or_default()
}

const LEVEL_PREFIX: &str = "#ai-level ";

/// Set a computer player's level (the host; everybody is told).
pub fn set_level(w: &mut World, pid: Pid, level: AiLevel) {
    let Some(p) = w.players.get_mut(&pid) else { return };
    if p.kind != PlayerKind::Ai {
        return;
    }
    p.ai_level = level;
    if w.role == Role::Server {
        let m = level_message(pid, level);
        w.send(m);
    }
}

fn level_message(pid: Pid, level: AiLevel) -> crate::net::Msg {
    crate::net::Msg::Control { text: format!("{}{} {}", LEVEL_PREFIX, pid, level.index()) }
}

/// Host: every computer player's level, to a player who joined.
pub fn send_levels_to(w: &mut World, c: crate::net::ConnId) {
    let all: Vec<(Pid, AiLevel)> = w.players.values().filter(|p| p.kind == PlayerKind::Ai).map(|p| (p.id, p.ai_level)).collect();
    for (pid, l) in all {
        let m = level_message(pid, l);
        w.send_to(m, &[c], &[]);
    }
}

/// Host: every computer player's level, to everybody (the match starts).
pub fn send_levels(w: &mut World) {
    if w.role != Role::Server {
        return;
    }
    let all: Vec<(Pid, AiLevel)> = w.players.values().filter(|p| p.kind == PlayerKind::Ai).map(|p| (p.id, p.ai_level)).collect();
    for (pid, l) in all {
        let m = level_message(pid, l);
        w.send(m);
    }
}

/// A player's game heard a level (true if it was one).
pub fn client_message(w: &mut World, msg: &str) -> bool {
    let Some(rest) = msg.strip_prefix(LEVEL_PREFIX) else { return false };
    let mut it = rest.split_whitespace();
    if let (Some(Ok(pid)), Some(Ok(l))) = (it.next().map(|v| v.parse::<Pid>()), it.next().map(|v| v.parse::<u8>())) {
        if let Some(p) = w.players.get_mut(&pid) {
            p.ai_level = AiLevel::from_index(l);
        }
    }
    true
}

/// The strategy of the moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// gather, make more workers, wall up
    #[default]
    Build,
    /// strong enough: go and take igloos
    Attack,
    /// enemies at home: everybody back, more snowballers
    Defend,
}

impl Ai {
    pub fn new(pid: Pid) -> Ai {
        Ai { pid, ..Default::default() }
    }
}

fn take(w: &mut World, pid: Pid) -> Option<Ai> {
    w.players.get_mut(&pid).map(|p| std::mem::take(&mut p.ai))
}

fn put(w: &mut World, pid: Pid, ai: Ai) {
    if let Some(p) = w.players.get_mut(&pid) {
        p.ai = ai;
    }
}

/// What the AI answers a human's chat (and it may hold a grudge).
pub fn reply(w: &mut World, pid: Pid, msg: &str, from: &str) -> String {
    let msg = msg.to_lowercase();
    let words: Vec<&str> = msg.split_whitespace().collect();
    let has = |x: &str| words.contains(&x);
    let mut to_player = true;
    let r = if has("hi") || has("hello") {
        "Hi".to_string()
    } else if msg.contains("bye") {
        format!("Yes, {}, adieu!", from)
    } else if has("how") && has("are") && has("you") {
        "Better than a n00b like you!".into()
    } else if (msg.contains("freez") || msg.contains("froz") || msg.contains("cold")) && msg.contains("you") {
        "Don't worry, I'll be sure to make it up to you!".into()
    } else if msg.contains("die") {
        if let Some(p) = w.players.get_mut(&pid) {
            p.ai.spite.insert(from.to_string(), 5);
        }
        "No no, YOU die! MUHAHAHAHA".into()
    } else if msg.contains("dum") || msg.contains("stupid") || msg.contains("idiot") {
        "I'll take that as a compliment".into()
    } else if msg.contains("fair") {
        "Life isn't fair!".into()
    } else if msg.contains("bot") {
        "What's a bot? I'm not a bot! You're the bot! DIE BOT!".into()
    } else if has("go") && has("away") {
        "I'll go away when I want to!".into()
    } else if msg.contains("no") {
        "YEEEEES!".into()
    } else if msg.contains("attack") || msg.contains("stop") {
        "Uuu... no!".into()
    } else if msg.contains("thank") {
        "You're quite welcome!".into()
    } else if msg.contains("loser") {
        to_player = false;
        format!("All hail {}, king of the losers!", from)
    } else {
        "Stop babbling".into()
    };
    if to_player {
        format!(">{} {}", from, r)
    } else {
        r
    }
}

/// Recount regions and penguins (whenever a region changes hands).
pub fn setup(w: &mut World, pid: Pid) {
    let Some(mut ai) = take(w, pid) else { return };
    for (ri, r) in w.regions.iter().enumerate() {
        if r.player == Some(pid) {
            ai.regions.insert(ri);
        }
    }
    ai.units.clear();
    ai.workers.clear();
    for ui in 0..w.units.len() {
        if w.igloo_player(ui) == Some(pid) {
            if w.units[ui].kind == UnitKind::Snowballer {
                ai.units.insert(ui);
            } else {
                ai.workers.push(ui);
            }
        }
    }
    // gather what the map asks for
    if let Some(g) = w.ai_cfg.gather {
        for &wk in &ai.workers {
            unit::disban(w, wk);
        }
        let n = (ai.workers.len() as f64 * (w.ai_cfg.gather_force as f64 / 100.0)) as usize;
        for &wk in ai.workers.iter().take(n) {
            w.units[wk].going_for = Some(g);
        }
    }
    put(w, pid, ai);
}

fn spite(ai: &mut Ai, name: &str) -> i32 {
    *ai.spite.entry(name.to_string()).or_insert(0)
}

fn offensive_attack_region(w: &World, ai: &Ai) -> i32 {
    // (the strategy: no new attacks while building up or defending)
    if ai.mode != Mode::Attack {
        return -30;
    }
    if (ai.units.len() as i32) - (ai.attacking.len() as i32) < 4 {
        return -10;
    }
    let warm = ai.units.iter().filter(|&&u| w.units[u].warmth >= 5).count();
    if warm < 5 {
        return -20;
    }
    if ai.being_attacked {
        return -5;
    }
    if !ai.warring.is_empty() {
        return -8;
    }
    5
}

fn revengeful_attack_region(w: &World, ai: &mut Ai, ri: usize) -> i32 {
    match w.regions[ri].player {
        None => 0,
        Some(p) => {
            let name = w.player_name(p);
            spite(ai, &name).min(7)
        }
    }
}

/// A former ally `by` broke the alliance with this computer player: it
/// says so, and won't take them back (spite).
pub fn betrayed(w: &mut World, pid: Pid, by: Pid) {
    let name = w.player_name(by);
    if let Some(pl) = w.players.get_mut(&pid) {
        *pl.ai.spite.entry(name.clone()).or_insert(0) += 3;
        pl.ai.grudges.insert(by);
    }
    w.player_send_msg(pid, &format!(">{} Traitor! You'll pay for this!", name));
}

fn attacked_by(w: &mut World, ai: &mut Ai, enemy: Option<Pid>) {
    let Some(enemy) = enemy else { return };
    let name = w.player_name(enemy);
    spite(ai, &name);
    let now = w.now();
    if ai.last_spite_increase.wrapping_add(20000) < now {
        *ai.spite.get_mut(&name).unwrap() += 1;
        ai.last_spite_increase = now;
    }
    ai.warring.clear();
    if ai.last_grudge_release.wrapping_add(30000) < now {
        ai.grudges.clear();
        ai.last_grudge_release = now;
    }
    if ai.grudges.insert(enemy) {
        let s = ai.spite[&name];
        let text = if s > 6 {
            None
        } else if s > 4 {
            Some("Dirty swine, leave me alone!")
        } else if s > 2 {
            Some("*SIGH*, just leave me alone will you?!")
        } else if s > 1 {
            Some("I see you! Just what do you think you're doing in MY territory?")
        } else if s > 0 {
            Some("*AHEM* I would recommend that you leave me alone!")
        } else {
            None
        };
        if let Some(t) = text {
            w.player_send_msg(ai.pid, &format!(">{} {}", name, t));
        }
    }
}

fn attack(w: &mut World, ai: &mut Ai, ri: usize) {
    let Some(enemy) = w.regions[ri].player else { return };
    let target = w.buildings.iter().find(|b| b.region == ri).map(|b| (b.x, b.y));
    let max = ai.units.difference(&ai.attacking).count();
    let mut selected = Vec::new();
    for &u in &ai.units {
        if selected.len() >= max {
            break;
        }
        if !ai.attacking.contains(&u) && !ai.defenders.contains(&u) && !ai.runners.contains_key(&u) && w.units[u].warmth > 4 && !busy_elsewhere(w, ai, u) {
            selected.push(u);
        }
    }
    // (Normal and Hard: a wave of three or more goes in formation, defense
    // carriers in front, to a place in front of the igloo; the takeover
    // below sends them in from there)
    let level = level_of(w, Some(ai.pid));
    let stage = if level != AiLevel::Easy && selected.len() >= 3 { target.and_then(|t| stage_spot(w, ai.pid, t)) } else { None };
    if let Some(stage) = stage {
        for &u in &selected {
            w.units[u].formation = true;
        }
        crate::formation::order(w, &selected, stage, false);
        if crate::unit::throw_log() {
            println!("AI t={} {} attacks {} with {} in formation from {:?}", secs(w), w.player_name(ai.pid), w.player_name(enemy), selected.len(), stage);
        }
    } else {
        for &u in &selected {
            w.units[u].target_pos = target;
        }
    }
    for u in selected {
        ai.attacking.insert(u);
    }
    if ai.warring.insert(enemy) {
        let name = w.player_name(enemy);
        let s = spite(ai, &name);
        let text = if s > 6 {
            None
        } else if s > 4 {
            Some("DIE DIE DIE!!!")
        } else if s > 3 {
            Some("You are getting on my nerves... prepare to die!")
        } else if s > 1 {
            Some("hmm... I think I'll attack... YOU! MUHAHAHA!!")
        } else {
            Some("I think I'll try picking on you... no hard feelings")
        };
        if let Some(t) = text {
            w.player_send_msg(ai.pid, &format!(">{} {}", name, t));
        }
    }
}

/// Could this player ally with `other` without leaving nobody to fight
/// (an AI doesn't make an alliance that ends the game at once, nor one
/// that makes its side too big)?
fn team_ok(w: &World, pid: Pid, other: Pid) -> bool {
    let mut side: Vec<Pid> = alliance::side_of(w, pid);
    side.extend(alliance::side_of(w, other));
    side.sort_unstable();
    side.dedup();
    let size = side.len();
    let alive = w.players.keys().filter(|&&p| alliance::alive(w, p)).count();
    size < alive && size <= (alive / 2).max(2)
}

/// Answer offers and now and then make one.
fn diplomacy(w: &mut World, ai: &mut Ai) {
    let pid = ai.pid;
    let now = w.now();
    // offers to me (give it a moment's thought)
    let mine: Vec<(Pid, u32)> = w.offers.iter().filter(|o| o.1 == pid).map(|o| (o.0, o.2)).collect();
    for (from, when) in mine {
        if now.wrapping_sub(when) < 4000 {
            continue;
        }
        let name = w.player_name(from);
        let grudge = spite(ai, &name) >= 3 || ai.grudges.contains(&from);
        let rich = alliance::fish_of(w, pid) >= alliance::ALLIANCE_FISH;
        let yes = rich && !grudge && team_ok(w, pid, from) && w.rng.random() < 0.65;
        let text = if yes {
            "Deal! Together we'll bury them in snow."
        } else if !rich {
            "I'd love to, but I can't spare the fish."
        } else if grudge {
            "After what you did? Not a chance!"
        } else {
            "Thanks, but I work alone."
        };
        w.player_send_msg(pid, &format!(">{} {}", name, text));
        alliance::answer(w, from, pid, yes);
        if yes {
            // no more attacks on the new ally
            ai.warring.remove(&from);
            ai.grudges.remove(&from);
        }
    }
    // an offer of my own, every few minutes
    let next = *ai.next_offer.get_or_insert(now.wrapping_add(w.rng.randint(60_000, 150_000) as u32));
    if (now.wrapping_sub(next) as i32) < 0 {
        return;
    }
    ai.next_offer = Some(now.wrapping_add(w.rng.randint(90_000, 200_000) as u32));
    if alliance::fish_of(w, pid) < alliance::ALLIANCE_FISH + 10 || w.rng.random() < 0.4 {
        return;
    }
    let candidates: Vec<Pid> = w
        .players
        .keys()
        .copied()
        .filter(|&p| p != pid && alliance::alive(w, p) && !alliance::allied(w, Some(pid), Some(p)))
        .filter(|&p| !ai.warring.contains(&p) && !ai.grudges.contains(&p) && team_ok(w, pid, p))
        .filter(|&p| !w.offers.iter().any(|o| (o.0 == pid && o.1 == p) || (o.0 == p && o.1 == pid)))
        .collect();
    if candidates.is_empty() {
        return;
    }
    let to = candidates[w.rng.randint(0, candidates.len() as i32 - 1) as usize];
    let name = w.player_name(to);
    if spite(ai, &name) >= 3 {
        return;
    }
    w.player_send_msg(pid, &format!(">{} How about an alliance? We could take on the others together.", name));
    alliance::offer(w, pid, to);
}

/// One AI turn (every 3 seconds).
pub fn run(w: &mut World, pid: Pid) {
    let Some(mut ai) = take(w, pid) else { return };
    // (each thinks at its own pace)
    let now = w.now();
    if (now.wrapping_sub(ai.next_think) as i32) < 0 {
        put(w, pid, ai);
        return;
    }
    let level = level_of(w, Some(pid));
    ai.next_think = now.wrapping_add(level.think_ms());
    refresh_units(w, &mut ai);
    choose_mode(w, &mut ai, level);
    for m in std::mem::take(&mut ai.send_msgs) {
        w.player_send_msg(pid, &m);
    }
    diplomacy(w, &mut ai);
    // allies are left alone
    let allies: Vec<Pid> = alliance::allies_of(w, pid);
    ai.warring.retain(|p| !allies.contains(p));
    ai.grudges.retain(|p| !allies.contains(p));
    let recall: Vec<usize> = ai
        .attacking
        .iter()
        .copied()
        .filter(|&u| {
            let t = w.units[u].target_pos.and_then(|(x, y)| w.tile(x, y)).map(|t| w.regions[t.region].player);
            t.is_some_and(|p| p.is_some_and(|p| allies.contains(&p)))
        })
        .collect();
    for u in recall {
        w.units[u].target_pos = None;
        ai.attacking.remove(&u);
    }

    // has it taken over a region?
    for ri in 0..w.regions.len() {
        if w.regions[ri].player == Some(pid) && !ai.regions.contains(&ri) {
            ai.regions.insert(ri);
            for &u in &ai.attacking {
                w.units[u].target_pos = None;
                w.units[u].set_go_to_building(None);
            }
            ai.attacking.clear();
            ai.warring.clear();
            break;
        }
    }

    // guard somewhere?
    if let Some(gp) = w.ai_cfg.guard_pos {
        if ai.guarding.is_empty() {
            let free: Vec<usize> = ai.units.difference(&ai.attacking).copied().collect();
            let limit = free.len() / 3;
            let mut n = 0;
            for u in free {
                if n > limit {
                    break;
                }
                ai.guarding.insert(u);
                n += 1;
            }
        }
        for &u in &ai.guarding {
            w.units[u].target_pos = Some(gp);
        }
        ai.units = ai.units.difference(&ai.guarding).copied().collect();
    }

    // attack somebody?
    let mut best: Option<(usize, i32)> = None;
    for ri in 0..w.regions.len() {
        if alliance::friendly(w, w.regions[ri].player, Some(pid)) {
            continue;
        }
        let amount = offensive_attack_region(w, &ai) + revengeful_attack_region(w, &mut ai, ri);
        match best {
            None => best = Some((ri, amount)),
            Some((_, b)) => {
                if amount > b || (amount == b && w.rng.randint(0, 1) == 1) {
                    best = Some((ri, amount));
                }
            }
        }
    }
    if let Some((ri, amount)) = best {
        if amount > 0 {
            attack(w, &mut ai, ri);
        }
    }
    let done: Vec<usize> = ai
        .attacking
        .iter()
        .copied()
        .filter(|&u| w.units[u].target_pos.is_none() && w.units[u].go_to_building().is_none())
        .collect();
    for u in done {
        ai.attacking.remove(&u);
    }
    if ai.attacking.len() < 3 {
        // retreat!
        for u in std::mem::take(&mut ai.attacking) {
            w.units[u].target_pos = None;
            let ig = w.units[u].igloo;
            w.units[u].set_go_to_building(Some(ig));
            ai.warring.clear();
        }
    }

    // enemies in our regions?
    let mut enemy_in: BTreeMap<usize, (i32, Option<Pid>)> = BTreeMap::new();
    for ui in 0..w.units.len() {
        let u = &w.units[ui];
        let Some(t) = w.tile(u.x, u.y) else { continue };
        if w.regions[t.region].player == Some(pid) && !alliance::friendly(w, w.igloo_player(ui), Some(pid)) && u.warmth > 4 {
            enemy_in.entry(t.region).and_modify(|e| e.0 += 1).or_insert((1, u.player));
        }
    }
    ai.being_attacked = false;
    for (ri, (n, enemy)) in enemy_in {
        if n >= 4 {
            // defend!
            ai.being_attacked = true;
            for &u in &ai.attacking {
                if w.buildings[w.units[u].igloo].region == ri {
                    w.units[u].target_pos = None;
                }
            }
            attacked_by(w, &mut ai, enemy);
        }
    }

    // can we take an igloo over?
    let mut attacking_in: BTreeMap<usize, (i32, usize)> = BTreeMap::new();
    for &u in &ai.attacking {
        if let Some(t) = w.tile(w.units[u].x, w.units[u].y) {
            attacking_in.entry(t.region).and_modify(|e| e.0 += 1).or_insert((1, u));
        }
    }
    for (ri, (n, u)) in attacking_in {
        let Some(ig) = w.regions[ri].igloo else { continue };
        if n >= 2 {
            let (ix, iy) = (w.buildings[ig].x, w.buildings[ig].y);
            let enemies = w
                .units_around(ix, iy)
                .into_iter()
                .filter(|&o| !alliance::friendly(w, w.igloo_player(o), Some(pid)) && w.units[o].kind == UnitKind::Snowballer && w.units[o].warmth > 4)
                .count();
            if enemies <= 1 {
                w.units[u].set_go_to_building(Some(ig));
                w.units[u].last_tiles.clear();
                w.units[u].target_pos = None;
            }
        }
    }
    defend(w, &mut ai, level);
    if level != AiLevel::Easy {
        powerups(w, &mut ai, level);
        switch_classes(w, &mut ai, level);
        buildings(w, &mut ai, level);
        man_towers(w, &mut ai, level);
        raid_towers(w, &mut ai, level);
        train(w, &mut ai, level);
        shop(w, &mut ai, level);
        clear_walls(w, &mut ai, level);
    }
    put(w, pid, ai);
}

// -- the smarts ----------------------------------------------------------------------

/// Its penguins as they are now (classes change, igloos are won and lost).
fn refresh_units(w: &mut World, ai: &mut Ai) {
    let pid = ai.pid;
    let mut snow = BTreeSet::new();
    let mut workers = Vec::new();
    for ui in 0..w.units.len() {
        if w.igloo_player(ui) != Some(pid) {
            continue;
        }
        if w.units[ui].kind == UnitKind::Snowballer {
            snow.insert(ui);
        } else {
            workers.push(ui);
        }
    }
    ai.attacking.retain(|u| snow.contains(u));
    ai.guarding.retain(|u| snow.contains(u));
    ai.defenders.retain(|u| snow.contains(u));
    ai.runners.retain(|u, _| snow.contains(u));
    // (guards that came down, frozen or cold, are free again)
    ai.tower_guards.retain(|&u| snow.contains(&u) && (w.units[u].tower.is_some() || w.units[u].go_tower.is_some()));
    ai.units = snow.difference(&ai.guarding).copied().collect();
    // new workers (a class change) go gathering
    let gather = w.ai_cfg.gather.unwrap_or(ResKind::Fish);
    for &wk in &workers {
        if !ai.workers.contains(&wk) && w.units[wk].going_for.is_none() && w.units[wk].build_wall.is_none() {
            w.units[wk].going_for = Some(gather);
        }
    }
    ai.workers = workers;
}

fn warm_snowballers(w: &World, p: Pid) -> usize {
    (0..w.units.len()).filter(|&u| w.igloo_player(u) == Some(p) && w.units[u].kind == UnitKind::Snowballer && w.units[u].warmth >= 5).count()
}

/// My igloos.
fn my_igloos(w: &World, pid: Pid) -> Vec<usize> {
    (0..w.buildings.len()).filter(|&b| w.buildings[b].player == Some(pid)).collect()
}

/// Enemy snowballers (warm) within `r` tiles of an igloo.
fn threat_at(w: &World, pid: Pid, b: usize, r: i32) -> usize {
    let (bx, by) = (w.buildings[b].x + 1, w.buildings[b].y + 1);
    (0..w.units.len())
        .filter(|&u| {
            let un = &w.units[u];
            un.kind == UnitKind::Snowballer && un.warmth >= 5 && (un.x - bx).abs().max((un.y - by).abs()) <= r && !alliance::friendly(w, w.igloo_player(u), Some(pid))
        })
        .count()
}

/// Build up, attack or defend: by how strong it is against its enemies
/// and what is happening at home.
fn choose_mode(w: &mut World, ai: &mut Ai, level: AiLevel) {
    let pid = ai.pid;
    let mine = warm_snowballers(w, pid) as f64;
    let strongest = w.players.keys().copied().filter(|&p| p != pid && alliance::alive(w, p) && !alliance::friendly(w, Some(p), Some(pid))).map(|p| warm_snowballers(w, p)).max().unwrap_or(0) as f64;
    let home = my_igloos(w, pid);
    let threatened = home.iter().any(|&b| w.buildings[b].jeopardy || threat_at(w, pid, b, 10) >= 3);
    let still_threat = home.iter().any(|&b| w.buildings[b].jeopardy || threat_at(w, pid, b, 12) >= 1);
    // (a strategy holds a while, and attacks go on until clearly too weak)
    let now = w.now();
    let settled = now.wrapping_sub(ai.mode_since) >= 15_000;
    // (building up a long time, it grows impatient: armies that grow alike,
    // trained at their camps, would otherwise wait for each other for ever)
    let building_min = if ai.mode == Mode::Build { now.wrapping_sub(ai.mode_since) as f64 / 60_000.0 } else { 0.0 };
    let ratio = level.attack_ratio() * (1.0 - 0.1 * building_min.min(3.0));
    let strong = mine >= 5.0 && mine >= strongest * ratio;
    let still_strong = mine >= 4.0 && mine >= strongest * level.attack_ratio() * 0.75;
    let mode = if threatened || (ai.mode == Mode::Defend && still_threat) {
        Mode::Defend
    } else if !settled {
        ai.mode
    } else if strong || (ai.mode == Mode::Attack && still_strong) {
        Mode::Attack
    } else {
        Mode::Build
    };
    if mode != ai.mode {
        ai.mode_since = now;
        if crate::unit::throw_log() {
            println!("AI {} ({}) {:?} -> {:?} (mine {}, strongest {})", w.player_name(pid), level.label(), ai.mode, mode, mine, strongest);
        }
        ai.mode = mode;
    }
}

/// Enemies at home: send snowballers back (into the igloo if it is being
/// taken: that stops the takeover), more on harder levels.
fn defend(w: &mut World, ai: &mut Ai, level: AiLevel) {
    let pid = ai.pid;
    // defenders whose igloo is safe again go back to what they did
    let safe: Vec<usize> = ai.defenders.iter().copied().filter(|&u| {
        let b = w.units[u].igloo;
        !w.buildings[b].jeopardy && threat_at(w, pid, b, 10) == 0
    }).collect();
    for u in safe {
        ai.defenders.remove(&u);
        w.units[u].target_pos = None;
    }
    if ai.mode != Mode::Defend {
        return;
    }
    let per_igloo = match level {
        AiLevel::Easy => 2,
        AiLevel::Normal => 4,
        AiLevel::Hard => 7,
    };
    for b in my_igloos(w, pid) {
        let jeopardy = w.buildings[b].jeopardy;
        let threat = threat_at(w, pid, b, 10);
        if !jeopardy && threat < 3 {
            continue;
        }
        let door = (w.buildings[b].x, w.buildings[b].y);
        let have = ai.defenders.iter().filter(|&&u| w.units[u].igloo == b).count();
        let want = per_igloo.min(threat + 2).saturating_sub(have);
        // the nearest warm snowballers (attackers far away too on Normal / Hard)
        let mut cands: Vec<(i32, usize)> = ai
            .units
            .iter()
            .copied()
            .filter(|u| !ai.defenders.contains(u) && w.units[*u].warmth >= 4 && !busy_elsewhere(w, ai, *u))
            .filter(|u| level == AiLevel::Hard || !ai.attacking.contains(u) || jeopardy)
            .map(|u| ((w.units[u].x - door.0).abs().max((w.units[u].y - door.1).abs()), u))
            .collect();
        cands.sort();
        for (_, u) in cands.into_iter().take(want) {
            ai.attacking.remove(&u);
            ai.runners.remove(&u);
            ai.defenders.insert(u);
            let un = &mut w.units[u];
            un.last_tiles.clear();
            if jeopardy {
                un.target_pos = None;
                un.set_go_to_building(Some(b));
            } else {
                un.set_go_to_building(None);
                un.target_pos = Some((door.0 + 1, door.1 + 2));
                un.stray_range = 3;
            }
        }
    }
}

/// Send a snowballer for a power-up lying near (one each).
fn powerups(w: &mut World, ai: &mut Ai, level: AiLevel) {
    // runners that got it (or it is gone)
    let lying = crate::plugins::powerups_on_ground(w);
    let done: Vec<usize> = ai.runners.iter().filter(|(&u, p)| !lying.contains(p) || crate::plugins::power_of(w, u).is_some()).map(|(&u, _)| u).collect();
    for u in done {
        if let Some(p) = ai.runners.remove(&u) {
            if w.units[u].target_pos == Some(p) {
                w.units[u].target_pos = None;
            }
        }
    }
    if ai.mode == Mode::Defend {
        return;
    }
    let reach = if level == AiLevel::Hard { 22 } else { 13 };
    for p in lying {
        if ai.runners.values().any(|&q| q == p) {
            continue;
        }
        let best = ai
            .units
            .iter()
            .copied()
            .filter(|u| !ai.runners.contains_key(u) && !ai.defenders.contains(u) && w.units[*u].warmth >= 5 && crate::plugins::power_of(w, *u).is_none() && !busy_elsewhere(w, ai, *u))
            .filter(|u| !matches!(w.units[*u].state, State::InBuilding | State::Entering | State::Frozen))
            .map(|u| ((w.units[u].x - p.0).abs().max((w.units[u].y - p.1).abs()), u))
            .filter(|&(d, _)| d <= reach)
            .min();
        if let Some((_, u)) = best {
            ai.attacking.remove(&u);
            ai.runners.insert(u, p);
            let un = &mut w.units[u];
            un.set_go_to_building(None);
            un.target_pos = Some(p);
            un.stray_range = 0;
            un.last_tiles.clear();
        }
    }
}

/// Keep the mix of snowballers and workers fitting the strategy (a fish
/// a change, like a player's).
fn switch_classes(w: &mut World, ai: &mut Ai, level: AiLevel) {
    let now = w.now();
    if (now.wrapping_sub(ai.next_switch) as i32) < 0 {
        return;
    }
    let snow = ai.units.len() + ai.guarding.len();
    let total = snow + ai.workers.len();
    if total < 4 {
        return;
    }
    let gather_map = w.ai_cfg.gather.is_some();
    let want = match ai.mode {
        Mode::Defend => 0.75,
        Mode::Attack => 0.7,
        Mode::Build => if gather_map { 0.4 } else { 0.5 },
    };
    let share = snow as f64 / total as f64;
    let n = if level == AiLevel::Hard { 2 } else { 1 };
    let pid = ai.pid;
    let mut ids: Vec<usize> = Vec::new();
    if share < want - 0.12 {
        // more snowballers: workers not carrying anything, near home
        ids = ai.workers.iter().copied().filter(|&u| w.units[u].holding.is_none() && !building(w, u) && w.units[u].warmth >= 3).take(n).collect();
    } else if share > want + 0.15 && ai.mode == Mode::Build {
        ids = ai
            .units
            .iter()
            .copied()
            .filter(|u| !ai.attacking.contains(u) && !ai.defenders.contains(u) && !ai.runners.contains_key(u) && crate::plugins::power_of(w, *u).is_none() && w.units[*u].warmth >= 3 && !busy_elsewhere(w, ai, *u))
            .take(n)
            .collect();
    }
    if ids.is_empty() {
        return;
    }
    let (sent, _poor) = crate::unit::order_switch(w, Some(pid), &ids);
    if sent > 0 {
        ai.next_switch = now.wrapping_add(if level == AiLevel::Hard { 8000 } else { 20_000 });
        if crate::unit::throw_log() {
            println!("AI {} switches {} penguins ({:?}, share {:.2} want {:.2})", w.player_name(pid), sent, ai.mode, share, want);
        }
    }
}

/// Workers at the snow mounds while walls are to be built and there isn't
/// snow for two pieces, or the next building needs snow (Normal: one, Hard:
/// two); back to their usual gathering once there is snow for four pieces
/// and the building, or nothing needs any.
fn snow_diggers(w: &mut World, ai: &Ai, level: AiLevel, want_walls: bool, extra: usize) {
    let pid = ai.pid;
    let have = crate::wall::snow_tiles(w, pid);
    let diggers: Vec<usize> = ai.workers.iter().copied().filter(|&u| w.units[u].going_for == Some(ResKind::Snow)).collect();
    let (lo, hi) = if want_walls { (2 * crate::wall::PIECE_TILES + extra, 4 * crate::wall::PIECE_TILES + extra) } else { (extra, extra) };
    if lo == 0 || have >= hi {
        let usual = w.ai_cfg.gather.unwrap_or(ResKind::Fish);
        for u in diggers {
            w.units[u].going_for = Some(usual);
            w.units[u].target_resource = None;
        }
        return;
    }
    // (more of them for a building)
    let max = if level == AiLevel::Hard { 2 } else { 1 } + (extra > 0) as usize;
    if have >= lo || diggers.len() >= max || !w.resources.iter().any(|r| r.kind == ResKind::Snow) {
        return;
    }
    let free = ai.workers.iter().copied().find(|&u| {
        let un = &w.units[u];
        !is_ice(un.going_for) && un.going_for != Some(ResKind::Snow) && !building(w, u) && un.holding.is_none() && un.warmth >= 4 && !un.switch_pending && !matches!(un.state, State::InBuilding | State::Entering | State::Frozen)
    });
    if let Some(u) = free {
        let un = &mut w.units[u];
        un.going_for = Some(ResKind::Snow);
        un.target_resource = None;
        if un.state == State::Gathering {
            un.state = State::Stray;
            un.gathering_from = None;
        }
    }
}

fn is_ice(k: Option<ResKind>) -> bool {
    matches!(k, Some(ResKind::Ice | ResKind::IceMound))
}

/// The snow tiles of the walls a player built that could still get an ice
/// upgrade.
fn own_upgradable(w: &World, pid: Pid) -> Vec<usize> {
    let mine: Vec<usize> = (0..w.walls.len()).filter(|&i| w.walls[i].builder == Some(pid)).collect();
    crate::wall::upgradable(w, &mine)
}

/// Where ice is quickest to fetch from home: blocks (quick to cut, but they
/// run out) or a mound (slow, never runs out), by a rough trip time (there
/// and back, plus the cutting); None if the map has no ice left.
fn best_ice(w: &World, pid: Pid) -> Option<ResKind> {
    /// (about how long a worker takes to walk a tile)
    const TILE_MS: u32 = 300;
    let b = my_igloos(w, pid).first().copied()?;
    let door = (w.buildings[b].x + 1, w.buildings[b].y + 1);
    let base = w.worker_cfg.gather_time;
    [ResKind::Ice, ResKind::IceMound]
        .into_iter()
        .filter_map(|k| {
            let d = w
                .resources
                .iter()
                .filter(|r| r.kind == k && r.quantity > 0)
                .map(|r| {
                    let t = &w.tiles[r.tile];
                    let n = k.size() - 1;
                    (door.0.clamp(t.x, t.x + n) - door.0).abs().max((door.1.clamp(t.y, t.y + n) - door.1).abs()) as u32
                })
                .min()?;
            Some((2 * d * TILE_MS + unit::gather_time(base, k), k))
        })
        .min_by_key(|x| x.0)
        .map(|x| x.1)
}

/// Workers fetching ice while walls it built wait for an ice upgrade, or
/// the next building needs ice, and it has too little (Normal: one, Hard:
/// two); from blocks or a mound, whichever is quicker (blocks used up: the
/// mound); back to their usual gathering once there is ice for all of it.
fn ice_diggers(w: &mut World, ai: &Ai, level: AiLevel, extra: i32) {
    let pid = ai.pid;
    let need = crate::wall::ice_cost(own_upgradable(w, pid).len()) + extra;
    let have = crate::wall::ice_of(w, pid);
    let diggers: Vec<usize> = ai.workers.iter().copied().filter(|&u| is_ice(w.units[u].going_for)).collect();
    let best = best_ice(w, pid);
    let usual = w.ai_cfg.gather.unwrap_or(ResKind::Fish);
    // (ice enough, or none to be had: back to work; one carrying ice home
    // finishes the trip first, it keeps what it holds)
    let Some(kind) = best.filter(|_| have < need) else {
        for u in diggers {
            w.units[u].going_for = Some(usual);
            w.units[u].target_resource = None;
        }
        return;
    };
    // (the quickest ice changed, like the blocks running out)
    for &u in &diggers {
        if w.units[u].going_for != Some(kind) && w.units[u].state != State::Gathering {
            w.units[u].going_for = Some(kind);
            w.units[u].target_resource = None;
        }
    }
    // (more of them for a building)
    let max = if level == AiLevel::Hard { 2 } else { 1 } + (extra > 0) as usize;
    // (no more than the ice still missing needs)
    if diggers.len() >= max.min((need - have).max(0) as usize) {
        return;
    }
    let free = ai.workers.iter().copied().find(|&u| {
        let un = &w.units[u];
        !is_ice(un.going_for) && un.going_for != Some(ResKind::Snow) && !building(w, u) && un.holding.is_none() && un.warmth >= 4 && !un.switch_pending && !matches!(un.state, State::InBuilding | State::Entering | State::Frozen)
    });
    if let Some(u) = free {
        let un = &mut w.units[u];
        un.going_for = Some(kind);
        un.target_resource = None;
        if un.state == State::Gathering {
            un.state = State::Stray;
            un.gathering_from = None;
        }
        if crate::unit::throw_log() {
            println!("AI {} sends a worker for ice ({:?}; has {}, needs {})", w.player_name(pid), kind, have, need);
        }
    }
}

/// A wall piece between home and the nearest enemy, its front facing them
/// (Normal: one, Hard: up to three), and ice upgrades on them when it has
/// the ice (fetched by `ice_diggers`); the snow and ice the next building
/// needs (`extra_snow`, `extra_ice`) are left for it.
fn walls(w: &mut World, ai: &mut Ai, level: AiLevel, extra_snow: usize, extra_ice: i32) {
    let now = w.now();
    let pid = ai.pid;
    let max = if level == AiLevel::Hard { 3 } else { 1 };
    // (ice upgrades on the walls it built, as far as its ice goes)
    let have = (crate::wall::ice_of(w, pid) - extra_ice).max(0) as usize;
    if have > 0 {
        let walls: Vec<usize> = own_upgradable(w, pid).into_iter().take(have * crate::wall::ICE_TILES).collect();
        let n = if level == AiLevel::Hard { 2 } else { 1 };
        let workers: Vec<usize> = ai.workers.iter().copied().filter(|&u| w.units[u].holding.is_none() && !building(w, u) && !is_ice(w.units[u].going_for)).take(n).collect();
        if !walls.is_empty() && !workers.is_empty() {
            let (started, _) = crate::wall::upgrade(w, Some(pid), &walls, &workers);
            if started > 0 && crate::unit::throw_log() {
                println!("AI {} starts an ice upgrade on {} tiles", w.player_name(pid), started);
            }
        }
    }
    snow_diggers(w, ai, level, ai.walls_planned < max, extra_snow);
    ice_diggers(w, ai, level, extra_ice);
    if ai.walls_planned >= max || (now.wrapping_sub(ai.next_wall) as i32) < 0 || ai.mode == Mode::Attack {
        return;
    }
    // (no snow for a piece yet, besides the next building's: the diggers
    // are on it)
    if crate::wall::snow_tiles(w, pid) < crate::wall::PIECE_TILES + extra_snow {
        return;
    }
    // (not in the first minute)
    if now.wrapping_sub(w.started_at) < 60_000 {
        return;
    }
    let home = my_igloos(w, pid);
    let Some(&b) = home.first() else { return };
    let door = (w.buildings[b].x + 1, w.buildings[b].y + 1);
    // facing the nearest enemy igloo first, then the next nearest, ...
    let mut enemies: Vec<usize> = (0..w.buildings.len()).filter(|&e| w.buildings[e].player.is_some() && !alliance::friendly(w, w.buildings[e].player, Some(pid))).collect();
    enemies.sort_by_key(|&e| (w.buildings[e].x - door.0).abs() + (w.buildings[e].y - door.1).abs());
    let Some(&enemy) = enemies.get(ai.walls_planned as usize % enemies.len().max(1)) else { return };
    let (dx, dy) = (w.buildings[enemy].x - door.0, w.buildings[enemy].y - door.1);
    let (ax, ay) = (dx.abs() as f64, dy.abs() as f64);
    // the way to the enemy, in 8 directions; the wall lies across it
    let dir = if ax > 2.0 * ay { (dx.signum(), 0) } else if ay > 2.0 * ax { (0, dy.signum()) } else { (dx.signum(), dy.signum()) };
    let rot = match dir {
        (_, 0) => 2,
        (0, _) => 0,
        (a, b) if a == b => 3,
        _ => 1,
    };
    let workers: Vec<usize> = {
        let mut v: Vec<(i32, usize)> = ai
            .workers
            .iter()
            .copied()
            .filter(|&u| !building(w, u) && w.units[u].warmth >= 4 && !matches!(w.units[u].state, State::InBuilding | State::Entering | State::Frozen))
            .map(|u| ((w.units[u].x - door.0).abs().max((w.units[u].y - door.1).abs()), u))
            .collect();
        v.sort();
        v.into_iter().take(if level == AiLevel::Hard { 4 } else { 3 }).map(|x| x.1).collect()
    };
    if workers.is_empty() {
        return;
    }
    for dist in [7, 8, 9, 6, 10] {
        for side in [0, 1, -1, 2, -2] {
            let perp = (-dir.1, dir.0);
            let c = (door.0 + dir.0 * dist + perp.0 * side, door.1 + dir.1 * dist + perp.1 * side);
            let tiles = crate::wall::piece_tiles(c, rot);
            // (not right next to a wall of its own: a new side)
            let near_own = w.walls.iter().any(|s| s.alive && s.builder == Some(pid) && (s.x - c.0).abs().max((s.y - c.1).abs()) <= 4);
            if !near_own && tiles.iter().all(|&(x, y)| crate::wall::can_place(w, x, y)) {
                let n = crate::wall::plan(w, Some(pid), tiles[0], tiles[tiles.len() - 1], dir, &workers);
                if n > 0 {
                    ai.walls_planned += 1;
                    ai.next_wall = now.wrapping_add(if level == AiLevel::Hard { 45_000 } else { 90_000 });
                    if crate::unit::throw_log() {
                        println!("AI {} plans a wall at {:?} ({} workers)", w.player_name(pid), c, workers.len());
                    }
                    return;
                }
            }
        }
    }
    // (nowhere to put it: try again later)
    ai.next_wall = now.wrapping_add(30_000);
}

// -- everything else: towers, schools, training camps, formations ----------------------

/// Game seconds since the match started (for the log).
fn secs(w: &World) -> u32 {
    w.now().wrapping_sub(w.started_at) / 1000
}

/// A snowballer that has something else to do: up a tower or on its way up
/// one, or on a school trip (left out of attacks, defending and errands).
fn busy_elsewhere(w: &World, ai: &Ai, u: usize) -> bool {
    let un = &w.units[u];
    ai.tower_guards.contains(&u) || un.tower.is_some() || un.go_tower.is_some() || un.trip.is_some()
}

/// A worker on a building job (a wall, a tower, a school or training camp).
fn building(w: &World, u: usize) -> bool {
    let un = &w.units[u];
    un.build_wall.is_some() || un.build_tower.is_some() || un.build_hall.is_some()
}

/// Where an attack wave forms up: plain ground about 6 tiles in front of the
/// enemy igloo at `door`, on the side towards this player's nearest igloo.
fn stage_spot(w: &World, pid: Pid, door: (i32, i32)) -> Option<(i32, i32)> {
    let c = (door.0 + IGLOO_SIZE / 2, door.1 + IGLOO_SIZE / 2);
    let home = my_igloos(w, pid).into_iter().min_by_key(|&b| (w.buildings[b].x - c.0).pow(2) + (w.buildings[b].y - c.1).pow(2))?;
    let h = (w.buildings[home].x + IGLOO_SIZE / 2, w.buildings[home].y + IGLOO_SIZE / 2);
    let (vx, vy) = ((h.0 - c.0) as f64, (h.1 - c.1) as f64);
    let n = (vx * vx + vy * vy).sqrt();
    if n < 1.0 {
        return None;
    }
    let at = (c.0 as f64 + vx / n * 6.0, c.1 as f64 + vy / n * 6.0);
    let plain = |p: (i32, i32)| w.tile(p.0, p.1).is_some_and(|t| t.building.is_none() && t.tower.is_none() && t.hall.is_none() && t.resource.is_none() && t.wall.is_none());
    let mut best: Option<(f64, (i32, i32))> = None;
    for dy in -3..=3 {
        for dx in -3..=3 {
            let p = (at.0.round() as i32 + dx, at.1.round() as i32 + dy);
            let d = (p.0 as f64 - at.0).powi(2) + (p.1 as f64 - at.1).powi(2);
            if plain(p) && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, p));
            }
        }
    }
    best.map(|b| b.1)
}

/// What it puts up (besides walls), in this order.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Project {
    Camp = 0,
    School = 1,
    Tower = 2,
}

impl Project {
    fn cost(self) -> &'static [(ResKind, i32)] {
        match self {
            Project::Camp => HallKind::TrainingCamp.cost(),
            Project::School => HallKind::School.cost(),
            Project::Tower => &crate::tower::COST,
        }
    }

    fn needs(self, k: ResKind) -> i32 {
        self.cost().iter().filter(|c| c.0 == k).map(|c| c.1).sum()
    }
}

/// Fish it keeps to warm up with (and a class change or two).
const FISH_RESERVE: i32 = 8;

/// Its school or training camp (finished or not).
fn hall_of(w: &World, pid: Pid, kind: HallKind) -> Option<usize> {
    (0..w.halls.len()).find(|&h| w.halls[h].alive && w.halls[h].kind == kind && w.halls[h].owner == Some(pid))
}

/// Its towers (finished or not).
fn towers_of(w: &World, pid: Pid) -> Vec<usize> {
    (0..w.towers.len()).filter(|&t| w.towers[t].alive && w.towers[t].owner == Some(pid)).collect()
}

/// The next building it wants (Normal and Hard, not in the first minute or
/// so): a training camp, a school, then towers (Normal: one, Hard: two);
/// one there was no room for is tried again later.
fn next_project(w: &World, ai: &Ai, level: AiLevel) -> Option<Project> {
    let pid = ai.pid;
    if level == AiLevel::Easy || my_igloos(w, pid).is_empty() {
        return None;
    }
    let now = w.now();
    let wait = if level == AiLevel::Hard { 45_000 } else { 75_000 };
    if now.wrapping_sub(w.started_at) < wait {
        return None;
    }
    let mut want = Vec::new();
    if hall_of(w, pid, HallKind::TrainingCamp).is_none() {
        want.push(Project::Camp);
    }
    if hall_of(w, pid, HallKind::School).is_none() {
        want.push(Project::School);
    }
    if towers_of(w, pid).len() < if level == AiLevel::Hard { 2 } else { 1 } {
        want.push(Project::Tower);
    }
    want.into_iter().find(|&p| (now.wrapping_sub(ai.no_room_until[p as usize]) as i32) >= 0)
}

/// (Normal and Hard) The walls as before, and its next building: the snow
/// and ice for it fetched (`snow_diggers`, `ice_diggers`; walls leave them
/// alone), and put up by its igloo once it is paid for, keeping some fish
/// to warm up with (not while defending).
fn buildings(w: &mut World, ai: &mut Ai, level: AiLevel) {
    let project = next_project(w, ai, level);
    let (snow, ice) = project.map(|p| (p.needs(ResKind::Snow).max(0) as usize, p.needs(ResKind::Ice))).unwrap_or((0, 0));
    walls(w, ai, level, snow, ice);
    let Some(p) = project else { return };
    let now = w.now();
    if ai.mode == Mode::Defend || (now.wrapping_sub(ai.next_build) as i32) < 0 {
        return;
    }
    let pid = ai.pid;
    let short = p.cost().iter().any(|&(k, n)| crate::tower::stock(w, pid, k) < n + if k == ResKind::Fish { FISH_RESERVE } else { 0 });
    if short {
        return;
    }
    let placed = match p {
        Project::Camp => place_hall(w, ai, level, HallKind::TrainingCamp),
        Project::School => place_hall(w, ai, level, HallKind::School),
        Project::Tower => place_tower(w, ai, level),
    };
    match placed {
        Some(true) => ai.next_build = now.wrapping_add(15_000),
        // (no worker free just now)
        Some(false) => ai.next_build = now.wrapping_add(8_000),
        // (no room for it: the next one first, this one later)
        None => ai.no_room_until[p as usize] = now.wrapping_add(120_000),
    }
}

/// Its free workers nearest to `at` (not building, carrying or changing
/// class; warm), at most `n`.
fn free_workers_near(w: &World, ai: &Ai, at: (i32, i32), n: usize) -> Vec<usize> {
    let mut v: Vec<(i32, usize)> = ai
        .workers
        .iter()
        .copied()
        .filter(|&u| {
            let un = &w.units[u];
            !building(w, u) && un.holding.is_none() && un.warmth >= 5 && !un.switch_pending && !matches!(un.state, State::InBuilding | State::Entering | State::Frozen)
        })
        .map(|u| ((w.units[u].x - at.0).abs().max((w.units[u].y - at.1).abs()), u))
        .collect();
    v.sort();
    v.into_iter().take(n).map(|x| x.1).collect()
}

/// The way from `from` to the nearest enemy igloo (a unit vector; none:
/// nothing).
fn enemy_way(w: &World, pid: Pid, from: (i32, i32)) -> (f64, f64) {
    let centre = |b: usize| (w.buildings[b].x + IGLOO_SIZE / 2, w.buildings[b].y + IGLOO_SIZE / 2);
    let e = (0..w.buildings.len())
        .filter(|&b| w.buildings[b].player.is_some() && !alliance::friendly(w, w.buildings[b].player, Some(pid)))
        .min_by_key(|&b| (centre(b).0 - from.0).pow(2) + (centre(b).1 - from.1).pow(2));
    let Some(b) = e else { return (0.0, 0.0) };
    let (dx, dy) = ((centre(b).0 - from.0) as f64, (centre(b).1 - from.1) as f64);
    let n = (dx * dx + dy * dy).sqrt().max(1e-6);
    (dx / n, dy / n)
}

/// Where its school or training camp goes (top left tile): 5 to 12 tiles
/// from its igloo `home`, on the side away from its enemies, and with that
/// igloo the nearest one (so it goes with it).
fn hall_spot(w: &World, pid: Pid, home: usize) -> Option<(i32, i32)> {
    let b = &w.buildings[home];
    let c = (b.x + IGLOO_SIZE / 2, b.y + IGLOO_SIZE / 2);
    let way = enemy_way(w, pid, c);
    let half = crate::hall::SIZE / 2;
    let mut cands: Vec<(i64, (i32, i32))> = Vec::new();
    for dy in -12..=12i32 {
        for dx in -12..=12i32 {
            let d = ((dx * dx + dy * dy) as f64).sqrt();
            if (5.0..=12.0).contains(&d) {
                // (near, and away from the enemy)
                let score = d + 4.0 * (dx as f64 * way.0 + dy as f64 * way.1) / d;
                cands.push(((score * 100.0) as i64, (c.0 + dx - half, c.1 + dy - half)));
            }
        }
    }
    cands.sort();
    cands.into_iter().map(|c| c.1).find(|&(x, y)| crate::hall::can_place(w, x, y) && crate::hall::closest_igloo_to(w, x, y) == Some(home))
}

/// Where its tower goes (top left tile): 5 to 9 tiles from its igloo
/// `home`, towards the nearest enemy, and away from its other towers.
fn tower_spot(w: &World, pid: Pid, home: usize) -> Option<(i32, i32)> {
    let b = &w.buildings[home];
    let c = (b.x + IGLOO_SIZE / 2, b.y + IGLOO_SIZE / 2);
    let way = enemy_way(w, pid, c);
    let mine = towers_of(w, pid);
    let mut cands: Vec<(i64, (i32, i32))> = Vec::new();
    for dy in -9..=9i32 {
        for dx in -9..=9i32 {
            let d = ((dx * dx + dy * dy) as f64).sqrt();
            if (5.0..=9.0).contains(&d) {
                let score = d - 5.0 * (dx as f64 * way.0 + dy as f64 * way.1) / d;
                cands.push(((score * 100.0) as i64, (c.0 + dx - 1, c.1 + dy - 1)));
            }
        }
    }
    cands.sort();
    cands.into_iter().map(|c| c.1).find(|&(x, y)| crate::tower::can_place(w, x, y) && mine.iter().all(|&t| (w.towers[t].x - x).abs().max((w.towers[t].y - y).abs()) >= 6))
}

/// Put up its school or training camp. None: no room for it; Some(false):
/// no worker free (or it couldn't).
fn place_hall(w: &mut World, ai: &Ai, level: AiLevel, kind: HallKind) -> Option<bool> {
    let pid = ai.pid;
    let home = *my_igloos(w, pid).first()?;
    let (x, y) = hall_spot(w, pid, home)?;
    let workers = free_workers_near(w, ai, (x + 2, y + 2), if level == AiLevel::Hard { 3 } else { 2 });
    if workers.is_empty() {
        return Some(false);
    }
    let r = crate::hall::place(w, kind, Some(pid), x, y, &workers);
    if crate::unit::throw_log() {
        println!("AI t={} {} puts up a {} at {},{} ({} workers): {:?}", secs(w), w.player_name(pid), kind.name().to_lowercase(), x, y, workers.len(), r.as_ref().map(|_| ()));
    }
    Some(r.is_ok())
}

/// Put up a tower (like `place_hall`).
fn place_tower(w: &mut World, ai: &Ai, level: AiLevel) -> Option<bool> {
    let pid = ai.pid;
    let home = *my_igloos(w, pid).first()?;
    let (x, y) = tower_spot(w, pid, home)?;
    let workers = free_workers_near(w, ai, (x + 1, y + 1), if level == AiLevel::Hard { 3 } else { 2 });
    if workers.is_empty() {
        return Some(false);
    }
    let r = crate::tower::place(w, Some(pid), x, y, &workers);
    if crate::unit::throw_log() {
        println!("AI t={} {} puts up a tower at {},{} ({} workers): {:?}", secs(w), w.player_name(pid), x, y, workers.len(), r.as_ref().map(|_| ()));
    }
    Some(r.is_ok())
}

/// Snowballers up each of its finished towers (Normal: two, Hard: three):
/// idle warm ones from near it.  Up there they shoot far and can't be hit
/// from the ground; they come down by themselves when cold.
fn man_towers(w: &mut World, ai: &mut Ai, level: AiLevel) {
    let pid = ai.pid;
    let per = if level == AiLevel::Hard { crate::tower::MAX_INSIDE } else { 2 };
    for t in towers_of(w, pid) {
        if !w.towers[t].built() {
            continue;
        }
        let have = (0..w.units.len()).filter(|&u| w.igloo_player(u) == Some(pid) && (w.units[u].tower == Some(t) || w.units[u].go_tower == Some(t))).count();
        if have >= per {
            continue;
        }
        let (tx, ty) = (w.towers[t].x, w.towers[t].y);
        let mut cands: Vec<(i32, usize)> = ai
            .units
            .iter()
            .copied()
            .filter(|&u| !ai.attacking.contains(&u) && !ai.defenders.contains(&u) && !ai.runners.contains_key(&u) && !busy_elsewhere(w, ai, u))
            .filter(|&u| w.units[u].warmth >= 8 && !matches!(w.units[u].state, State::InBuilding | State::Entering | State::Frozen))
            .map(|u| ((w.units[u].x - tx).abs().max((w.units[u].y - ty).abs()), u))
            .filter(|&(d, _)| d <= 20)
            .collect();
        cands.sort();
        for (_, u) in cands.into_iter().take(per - have) {
            if crate::tower::order(w, u, t) {
                ai.tower_guards.insert(u);
                if crate::unit::throw_log() {
                    println!("AI t={} {} sends snowballer {} up its tower {}", secs(w), w.player_name(pid), u, t);
                }
            }
        }
    }
}

/// An enemy tower by the fighting (attacking or defending), or by one of
/// its igloos (it shoots everybody at home): when three or more of its warm
/// snowballers are near it, they go up it to fight on its deck and take it
/// (an empty one is theirs at once).
fn raid_towers(w: &mut World, ai: &mut Ai, _level: AiLevel) {
    let pid = ai.pid;
    let homes: Vec<(i32, i32)> = my_igloos(w, pid).into_iter().map(|b| (w.buildings[b].x + IGLOO_SIZE / 2, w.buildings[b].y + IGLOO_SIZE / 2)).collect();
    for t in 0..w.towers.len() {
        let tw = &w.towers[t];
        if !tw.alive || !tw.built() || alliance::friendly(w, tw.owner, Some(pid)) {
            continue;
        }
        let (tx, ty) = (tw.x, tw.y);
        let by_home = homes.iter().any(|&(hx, hy)| (hx - tx).abs().max((hy - ty).abs()) <= 12);
        if ai.mode == Mode::Build && !by_home {
            continue;
        }
        let mine_up = (0..w.units.len()).filter(|&u| w.igloo_player(u) == Some(pid) && (w.units[u].tower == Some(t) || w.units[u].go_tower == Some(t))).count();
        let room = crate::tower::MAX_INSIDE.saturating_sub(mine_up);
        if room == 0 {
            continue;
        }
        let mut near: Vec<(i32, usize)> = ai
            .units
            .iter()
            .copied()
            .filter(|&u| !ai.runners.contains_key(&u) && !busy_elsewhere(w, ai, u) && w.units[u].warmth >= 8 && !matches!(w.units[u].state, State::InBuilding | State::Entering | State::Frozen))
            .map(|u| ((w.units[u].x - tx).abs().max((w.units[u].y - ty).abs()), u))
            .filter(|&(d, _)| d <= 9)
            .collect();
        // (up there they fight alone: only with enough of them)
        if near.len() + mine_up < 3 {
            continue;
        }
        near.sort();
        for (_, u) in near.into_iter().take(room) {
            if crate::tower::order(w, u, t) {
                ai.attacking.remove(&u);
                ai.defenders.remove(&u);
                ai.tower_guards.insert(u);
                if crate::unit::throw_log() {
                    println!("AI t={} {} sends snowballer {} up enemy tower {}", secs(w), w.player_name(pid), u, t);
                }
            }
        }
    }
}

/// How many of its snowballers carry a power-up or are fetching one
/// (a share).
fn powered_share(w: &World, ai: &Ai) -> f64 {
    let all: Vec<usize> = ai.units.iter().chain(ai.guarding.iter()).copied().collect();
    if all.is_empty() {
        return 1.0;
    }
    all.iter().filter(|&&u| crate::plugins::carried(w, u).is_some() || w.units[u].trip.is_some()).count() as f64 / all.len() as f64
}

/// Snowballers from its training camp (Normal: one, Hard: two in its queue;
/// one more while defending) while it has the fish (keeping some to warm up
/// with, and what its next building needs; with a school, while fewer than
/// half its snowballers have power-ups, the price of one more for the
/// school); with a school, the new ones fetch rapid fire there first.
fn train(w: &mut World, ai: &mut Ai, level: AiLevel) {
    let pid = ai.pid;
    let Some(camp) = hall_of(w, pid, HallKind::TrainingCamp).filter(|&h| w.halls[h].built()) else { return };
    let mut want = if level == AiLevel::Hard { 2 } else { 1 };
    if ai.mode == Mode::Defend {
        want += 1;
    }
    let for_school = if crate::school::has_school(w, Some(pid)) && powered_share(w, ai) < 0.5 { crate::school::price(PowerKind::Defense) } else { 0 };
    let keep = FISH_RESERVE + next_project(w, ai, level).map(|p| p.needs(ResKind::Fish)).unwrap_or(0) + for_school;
    let fish = crate::tower::stock(w, pid, ResKind::Fish);
    if w.halls[camp].queue < want && fish >= keep + crate::camp::TRAIN_FISH && crate::camp::queue(w, camp, Some(pid), 1).is_ok() && crate::unit::throw_log() {
        println!("AI t={} {} trains a snowballer ({} in the queue)", secs(w), w.player_name(pid), w.halls[camp].queue);
    }
    let recruit = crate::school::has_school(w, Some(pid)).then_some(PowerKind::DoubleSnowball);
    if w.halls[camp].recruit != recruit {
        crate::camp::set(w, camp, Some(pid), crate::camp::Setting::Recruit(recruit));
    }
}

/// (with a school) Power-ups for its idle snowballers while it has fish to
/// spare (Normal: one every 6 s, Hard: two every 3 s): what its army lacks
/// most of about half rapid fire, a third defense and the rest range.
fn shop(w: &mut World, ai: &mut Ai, level: AiLevel) {
    let pid = ai.pid;
    if !crate::school::has_school(w, Some(pid)) {
        return;
    }
    let now = w.now();
    if (now.wrapping_sub(ai.next_shop) as i32) < 0 {
        return;
    }
    ai.next_shop = now.wrapping_add(if level == AiLevel::Hard { 3000 } else { 6000 });
    let keep = FISH_RESERVE + next_project(w, ai, level).map(|p| p.needs(ResKind::Fish)).unwrap_or(0);
    let mut budget = crate::tower::stock(w, pid, ResKind::Fish) - keep;
    if budget < crate::school::price(PowerKind::DoubleSnowball) {
        return;
    }
    let all: Vec<usize> = ai.units.iter().copied().chain(ai.guarding.iter().copied()).collect();
    if all.is_empty() {
        return;
    }
    let mut count: Vec<(PowerKind, f64, usize)> = [(PowerKind::DoubleSnowball, 0.45), (PowerKind::Defense, 0.3), (PowerKind::Range, 0.25)]
        .into_iter()
        .map(|(p, share)| (p, share, all.iter().filter(|&&u| crate::plugins::carried(w, u) == Some(p) || w.units[u].trip == Some(p)).count()))
        .collect();
    let school_at = |w: &World, u: usize| crate::school::nearest_school(w, Some(pid), (w.units[u].x, w.units[u].y)).map(|h| crate::hall::middle(&w.halls[h]));
    let mut idle: Vec<(i32, usize)> = ai
        .units
        .iter()
        .copied()
        .filter(|&u| !ai.attacking.contains(&u) && !ai.defenders.contains(&u) && !ai.runners.contains_key(&u) && !busy_elsewhere(w, ai, u))
        .filter(|&u| crate::plugins::carried(w, u).is_none() && w.units[u].warmth >= 6 && !matches!(w.units[u].state, State::InBuilding | State::Entering | State::Frozen))
        .filter_map(|u| school_at(w, u).map(|s| ((w.units[u].x - s.0).abs().max((w.units[u].y - s.1).abs()), u)))
        .collect();
    idle.sort();
    let n = if level == AiLevel::Hard { 2 } else { 1 };
    let total = all.len() as f64;
    for (_, u) in idle.into_iter().take(n) {
        // (what the army lacks most, if there is the fish; else rapid fire)
        count.sort_by(|a, b| (a.2 as f64 / total - a.1).partial_cmp(&(b.2 as f64 / total - b.1)).unwrap_or(std::cmp::Ordering::Equal));
        let Some(i) = (0..count.len()).find(|&i| crate::school::price(count[i].0) <= budget) else { break };
        let p = count[i].0;
        let plan = crate::school::order(w, Some(pid), p, &[u]);
        if plan.go.is_empty() {
            continue;
        }
        budget -= plan.fish;
        count[i].2 += 1;
        if crate::unit::throw_log() {
            println!("AI t={} {} sends snowballer {} to school for {}", secs(w), w.player_name(pid), u, p.label().to_lowercase());
        }
    }
}

/// (every 20 s) Enemy wall tiles right by its igloos (penning it in): its
/// workers take them down (Normal: one, Hard: two).
fn clear_walls(w: &mut World, ai: &mut Ai, level: AiLevel) {
    let now = w.now();
    if (now.wrapping_sub(ai.next_clear) as i32) < 0 {
        return;
    }
    ai.next_clear = now.wrapping_add(20_000);
    let pid = ai.pid;
    let homes: Vec<(i32, i32)> = my_igloos(w, pid).into_iter().map(|b| (w.buildings[b].x + IGLOO_SIZE / 2, w.buildings[b].y + IGLOO_SIZE / 2)).collect();
    let near_home = |x: i32, y: i32| homes.iter().any(|&(bx, by)| (x - bx).abs().max((y - by).abs()) <= 6);
    let theirs: Vec<usize> = (0..w.walls.len())
        .filter(|&i| {
            let s = &w.walls[i];
            s.alive && s.dismantle.is_none() && s.builder.is_some_and(|b| !alliance::friendly(w, Some(b), Some(pid))) && near_home(s.x, s.y)
        })
        .take(8)
        .collect();
    let Some(&first) = theirs.first() else { return };
    let at = (w.walls[first].x, w.walls[first].y);
    let workers = free_workers_near(w, ai, at, if level == AiLevel::Hard { 2 } else { 1 });
    if workers.is_empty() {
        return;
    }
    let n = crate::wall::dismantle(w, Some(pid), &theirs, &workers);
    if n > 0 && crate::unit::throw_log() {
        println!("AI t={} {} takes down {} enemy wall tiles by its igloo", secs(w), w.player_name(pid), n);
    }
}

/// Test hook (SNOWBALLZ_RAID_TEST, with SNOWBALLZ_AUTOPLAY): the nearest
/// enemy gets a finished tower 7 tiles from my igloo with one of its
/// snowballers up it; my computer player should go up and take it.  Every
/// 2 s who has the tower and who is up it.
pub fn raid_test(w: &mut World, elapsed: u32) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(3000);
    static TOWER: AtomicU32 = AtomicU32::new(u32::MAX);
    if elapsed < NEXT.load(Ordering::Relaxed) || !w.started {
        return;
    }
    NEXT.store(elapsed + 2000, Ordering::Relaxed);
    let Some(me) = w.me else { return };
    // (=walls: an enemy wall piece right by my igloo instead; my computer
    // player's workers should take it down)
    if std::env::var("SNOWBALLZ_RAID_TEST").as_deref() == Ok("walls") {
        static BUILT: AtomicU32 = AtomicU32::new(0);
        let enemy = w.players.keys().copied().find(|&p| p != me && !my_igloos(w, p).is_empty());
        let Some(&home) = my_igloos(w, me).first() else { return };
        if BUILT.swap(1, Ordering::Relaxed) == 0 {
            let (bx, by) = (w.buildings[home].x, w.buildings[home].y);
            let tiles: Vec<(i32, i32)> = (-1..=4).map(|dx| (bx + dx, by + IGLOO_SIZE + 2)).collect();
            let n = crate::wall::test_build(w, enemy, &tiles, (0, -1));
            println!("RAIDTEST t={} enemy {:?} wall of {} tiles below my igloo", elapsed, enemy, n);
            return;
        }
        let left = (0..w.walls.len()).filter(|&i| w.walls[i].alive && w.walls[i].builder == enemy).count();
        let working = (0..w.units.len()).filter(|&u| w.igloo_player(u) == Some(me) && w.units[u].build_wall.is_some()).count();
        println!("RAIDTEST t={} enemy wall tiles left {} (my workers on walls {})", elapsed, left, working);
        return;
    }
    let t = TOWER.load(Ordering::Relaxed);
    if t == u32::MAX {
        let Some(&home) = my_igloos(w, me).first() else { return };
        let c = (w.buildings[home].x + IGLOO_SIZE / 2, w.buildings[home].y + IGLOO_SIZE / 2);
        let way = enemy_way(w, me, c);
        let enemy = (0..w.buildings.len())
            .filter(|&b| w.buildings[b].player.is_some_and(|p| p != me))
            .min_by_key(|&b| (w.buildings[b].x - c.0).pow(2) + (w.buildings[b].y - c.1).pow(2))
            .and_then(|b| w.buildings[b].player);
        let Some(enemy) = enemy else { return };
        let spot = (0..40).map(|i| {
            let a = (i as f64) * 0.157 + way.1.atan2(way.0);
            (c.0 + (a.cos() * 7.0).round() as i32, c.1 + (a.sin() * 7.0).round() as i32)
        }).find(|&(x, y)| crate::tower::can_place(w, x, y));
        let Some((x, y)) = spot else { println!("RAIDTEST no room"); return };
        if let Some(b) = my_igloos(w, enemy).first().copied() {
            for &(k, n) in &crate::tower::COST {
                w.add_storage(b, k, n);
            }
        }
        match crate::tower::place(w, Some(enemy), x, y, &[]) {
            Ok(ti) => {
                w.towers[ti].work = crate::tower::BUILD_MS;
                // (one of theirs up it)
                if let Some(u) = (0..w.units.len()).find(|&u| w.igloo_player(u) == Some(enemy) && w.units[u].kind == UnitKind::Snowballer && w.units[u].warmth >= 8 && w.units[u].state != State::InBuilding) {
                    crate::tower::order(w, u, ti);
                }
                println!("RAIDTEST t={} tower {} of player {} at {},{} by my igloo", elapsed, ti, enemy, x, y);
                TOWER.store(ti as u32, Ordering::Relaxed);
            }
            Err(e) => println!("RAIDTEST {}", e),
        }
        return;
    }
    let tw = &w.towers[t as usize];
    let up: Vec<String> = tw.inside.iter().map(|&u| format!("{}:{:?}", u, w.igloo_player(u))).collect();
    let going = (0..w.units.len()).filter(|&u| w.units[u].go_tower == Some(t as usize)).count();
    println!("RAIDTEST t={} tower {} owner {:?} up [{}] going {}", elapsed, t, tw.owner, up.join(" "), going);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_buildings_cost_what_a_players_do() {
        for (p, kind) in [(Project::Camp, Some(HallKind::TrainingCamp)), (Project::School, Some(HallKind::School)), (Project::Tower, None)] {
            let cost: Vec<(ResKind, i32)> = match kind {
                Some(k) => k.cost().to_vec(),
                None => crate::tower::COST.to_vec(),
            };
            for k in [ResKind::Fish, ResKind::Snow, ResKind::Ice] {
                let want: i32 = cost.iter().filter(|c| c.0 == k).map(|c| c.1).sum();
                assert_eq!(p.needs(k), want, "{:?} {:?}", p, k);
            }
        }
        assert_eq!(Project::Camp.needs(ResKind::Fish), 0);
        assert_eq!(Project::School.needs(ResKind::Fish), 10);
    }
}
