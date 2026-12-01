//! The chat: what was said (and the game's notices), the line being typed,
//! and the chat panel, a frost glass panel like the rest of the HUD
//! (glass.rs).  The lobby and the match share it.
//!
//! Closed, the panel shows the newest lines for a few seconds; open
//! (Enter), it shows the history (the mouse wheel and Page Up / Page Down
//! scroll it), who the line goes to and the line being typed.  ">name
//! text" whispers to one player; Tab completes names.

use crate::gfx::Font;
use crate::glass;
use crate::sdl;

/// The longest line that can be typed.
pub const MAX_LEN: usize = 200;
/// A new line shows this long while the chat is closed, then fades.
const SHOW_MS: u32 = 9_000;
const FADE_MS: u32 = 1_200;
/// Lines kept for the history.
const KEEP: usize = 200;
/// Lines shown at most while closed.
const CLOSED_LINES: usize = 6;
const PAD: f64 = 10.0;
const INPUT_H: f64 = 34.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Say,
    /// I whispered (`name`: to whom)
    WhisperTo,
    /// whispered to me
    WhisperFrom,
    /// the game's own news (nobody said it)
    Notice,
}

pub struct Message {
    pub time: u32,
    /// who said it (for my whispers: to whom); "" for notices
    pub name: String,
    pub text: String,
    /// what Ctrl+C copies ("" = nothing)
    pub copy: String,
    pub color: [f32; 3],
    pub kind: Kind,
    /// cleared away (C): it fades out now
    pub force_close: bool,
}

impl Message {
    pub fn notice(time: u32, text: &str) -> Message {
        Message { time, name: String::new(), text: text.to_string(), copy: text.to_string(), color: [1.0; 3], kind: Kind::Notice, force_close: false }
    }

    pub fn chat(time: u32, kind: Kind, name: &str, text: &str, color: [f32; 3]) -> Message {
        Message { time, name: name.to_string(), text: text.to_string(), copy: text.to_string(), color, kind, force_close: false }
    }

    /// How visible it is with the chat closed (0..1).
    fn alpha(&self, now: u32) -> f32 {
        let age = now.wrapping_sub(self.time);
        if self.force_close {
            return 0.0;
        }
        if age < SHOW_MS {
            1.0
        } else {
            (1.0 - (age - SHOW_MS) as f32 / FADE_MS as f32).max(0.0)
        }
    }
}

/// The chat line being typed.
#[derive(Default)]
pub struct Chat {
    pub chatting: bool,
    pub msg: String,
    /// Tab's choices, when there is more than one
    pub options: Vec<String>,
    pub last_back_press: u32,
    pub last_chat_name: String,
    pub last_received_from: String,
    /// ignore the text event of the key that opened the chat
    pub swallow_text: bool,
    /// (open) how many lines it is scrolled back
    pub scroll: usize,
    /// where the panel was drawn last (x, top, width, height), for the mouse
    pub rect: Option<(f64, f64, f64, f64)>,
}

impl Chat {
    /// Is the (screen) position over the chat panel?
    pub fn contains(&self, p: (i32, i32)) -> bool {
        self.rect.is_some_and(|(x, top, w, h)| glass::hit(p, x, top, w, h))
    }
}

pub fn push(log: &mut Vec<Message>, m: Message) {
    log.push(m);
    if log.len() > KEEP {
        log.remove(0);
    }
}

/// Start typing a line (the key's own character is not typed).
pub fn start(chat: &mut Chat, text: String) {
    chat.chatting = true;
    chat.msg = text;
    chat.swallow_text = true;
    chat.scroll = 0;
    chat.options.clear();
}

fn close(chat: &mut Chat) {
    chat.msg.clear();
    chat.chatting = false;
    chat.options.clear();
    chat.scroll = 0;
}

/// Ctrl (Command on a Mac) is held.
fn shortcut_held() -> bool {
    sdl::mod_state() & (sdl::KMOD_CTRL | sdl::KMOD_GUI) != 0
}

/// Ctrl+V / Cmd+V / Shift+Insert
fn is_paste(key: i32) -> bool {
    (key == sdl::K_V && shortcut_held()) || (key == sdl::K_INSERT && sdl::mod_state() & sdl::KMOD_SHIFT != 0)
}

/// Ctrl+C / Cmd+C / Ctrl+Insert
fn is_copy(key: i32) -> bool {
    (key == sdl::K_C || key == sdl::K_INSERT) && shortcut_held()
}

/// Add the clipboard's text (its first line) to the line.
fn paste(chat: &mut Chat) {
    let text = sdl::clipboard();
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    for c in line.chars() {
        if !c.is_control() && chat.msg.chars().count() < MAX_LEN {
            chat.msg.push(c);
        }
    }
}

/// Copy the newest line on the screen (a chat line without the name).
fn copy_last(log: &mut Vec<Message>, now: u32) {
    let text = log.iter().rev().filter(|m| !m.force_close && !m.copy.is_empty()).map(|m| m.copy.clone()).next();
    let note = match text {
        Some(t) if sdl::set_clipboard(&t) => format!("Copied to the clipboard: {}", t),
        Some(_) => "Could not copy (no clipboard)".to_string(),
        None => "No message to copy".to_string(),
    };
    let mut m = Message::notice(now, &note);
    m.copy.clear();
    push(log, m);
}

fn common_prefix(items: &[String]) -> String {
    let Some(first) = items.first() else { return String::new() };
    let mut p: Vec<char> = first.chars().collect();
    for s in &items[1..] {
        let n = p.iter().zip(s.chars()).take_while(|(a, b)| **a == *b).count();
        p.truncate(n);
    }
    p.into_iter().collect()
}

/// Keys that work while not typing (in the lobby and the game).  Returns
/// false if the key wasn't one of them.
pub fn idle_key(chat: &mut Chat, log: &mut Vec<Message>, key: i32, now: u32) -> bool {
    if is_paste(key) {
        // start a line with the clipboard's text
        start(chat, String::new());
        chat.swallow_text = false;
        paste(chat);
        return true;
    }
    if is_copy(key) {
        copy_last(log, now);
        return true;
    }
    match key {
        sdl::K_C => {
            for m in log.iter_mut() {
                m.force_close = true;
            }
        }
        sdl::K_COMMA => {
            if !chat.last_chat_name.is_empty() {
                let t = format!("{} ", chat.last_chat_name);
                start(chat, t);
            }
        }
        sdl::K_PERIOD => {
            if !chat.last_received_from.is_empty() {
                let t = format!(">{} ", chat.last_received_from);
                start(chat, t);
            }
        }
        sdl::K_RETURN | sdl::K_KP_ENTER => start(chat, String::new()),
        _ => return false,
    }
    true
}

/// A key pressed while typing; `names`: the other players (for Tab).
/// Returns the line when it is sent.
pub fn typing_key(chat: &mut Chat, log: &mut Vec<Message>, key: i32, names: &[String], now: u32) -> Option<String> {
    if is_paste(key) {
        paste(chat);
        return None;
    }
    if is_copy(key) || (key == sdl::K_X && shortcut_held()) {
        if chat.msg.is_empty() {
            copy_last(log, now);
        } else if sdl::set_clipboard(&chat.msg) && key == sdl::K_X {
            chat.msg.clear();
        }
        return None;
    }
    match key {
        sdl::K_RETURN | sdl::K_KP_ENTER => {
            let line = chat.msg.trim().to_string();
            if line.starts_with('>') {
                chat.last_chat_name = line.split_whitespace().next().unwrap_or("").to_string();
            }
            close(chat);
            return (!line.is_empty()).then_some(line);
        }
        sdl::K_ESCAPE => close(chat),
        sdl::K_BACKSPACE => {
            chat.last_back_press = now;
            chat.msg.pop();
            chat.options.clear();
        }
        sdl::K_TAB => {
            // complete a name (">pi" -> ">Pingu ")
            let cur = chat.msg.clone();
            if !cur.starts_with('>') || cur.split_whitespace().count() > 1 {
                return None;
            }
            let options: Vec<String> = names.iter().map(|n| format!(">{}", n)).filter(|o| o.to_lowercase().starts_with(&cur.to_lowercase())).collect();
            if options.len() == 1 {
                chat.msg = format!("{} ", options[0]);
                chat.options.clear();
            } else if options.len() > 1 {
                let p = common_prefix(&options);
                if p.len() > cur.len() {
                    chat.msg = p;
                }
                chat.options = options;
            }
        }
        sdl::K_PAGEUP => scroll(chat, 4),
        sdl::K_PAGEDOWN => scroll(chat, -4),
        _ => {}
    }
    None
}

/// Text typed while chatting.
pub fn text_input(chat: &mut Chat, text: &str) {
    if chat.swallow_text {
        chat.swallow_text = false;
        return;
    }
    if chat.chatting {
        for c in text.chars() {
            if !c.is_control() && chat.msg.chars().count() < MAX_LEN {
                chat.msg.push(c);
            }
        }
        chat.options.clear();
    }
}

/// Hold backspace to delete more.
pub fn backspace_repeat(chat: &mut Chat, now: u32) {
    if chat.chatting && now.wrapping_sub(chat.last_back_press) > 300 && sdl::key_pressed(sdl::SCAN_BACKSPACE) {
        chat.msg.pop();
    }
}

/// Scroll the history back (+) or forward (-) by some lines.
pub fn scroll(chat: &mut Chat, lines: i32) {
    chat.scroll = (chat.scroll as i32 + lines).max(0) as usize;
}

/// Who a line goes to: ("All", None) or ("Pingu", Some(text)).
fn target(msg: &str) -> Option<&str> {
    let rest = msg.strip_prefix('>')?;
    Some(rest.split_whitespace().next().unwrap_or(""))
}

// -- drawing ---------------------------------------------------------------------

/// A player's colour, lightened enough to read on the dark glass.
fn readable(c: [f32; 3]) -> [f32; 3] {
    c.map(|v| v * 0.55 + 0.45)
}

/// Split `text` into lines no wider than `width` pixels (the first line
/// `first` wide).
pub fn wrap(font: Font, text: &str, first: f64, width: f64) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split(' ') {
        let room = if lines.is_empty() { first } else { width };
        let candidate = if cur.is_empty() { word.to_string() } else { format!("{} {}", cur, word) };
        let fits = glass::text_w(font, &candidate) <= room;
        if !fits && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
            cur = word.to_string();
        } else if !fits && lines.is_empty() && first < width {
            // (not even one word fits after the name: on the next line)
            lines.push(String::new());
            cur = word.to_string();
        } else {
            cur = candidate;
        }
    }
    lines.push(cur);
    lines
}

/// One message as drawn lines: (prefix and its colour, text, text colour).
type Line = (Option<(String, [f32; 3])>, String, [f32; 3]);

fn lines_of(m: &Message, font: Font, width: f64) -> Vec<Line> {
    let (prefix, text_color) = match m.kind {
        Kind::Say => (Some((format!("{}: ", m.name), readable(m.color))), [0.92, 0.95, 1.0]),
        Kind::WhisperTo => (Some((format!("to {}: ", m.name), [1.0, 0.82, 0.5])), [1.0, 0.9, 0.72]),
        Kind::WhisperFrom => (Some((format!("{} whispers: ", m.name), readable(m.color))), [1.0, 0.9, 0.72]),
        Kind::Notice => (None, [0.62, 0.8, 0.98]),
    };
    let pw = prefix.as_ref().map(|p| glass::text_w(font, &p.0)).unwrap_or(0.0);
    let mut out = Vec::new();
    for (i, t) in m.text.split('\n').enumerate() {
        let first = if i == 0 { width - pw } else { width };
        for (k, l) in wrap(font, t, first, width).into_iter().enumerate() {
            let p = if i == 0 && k == 0 { prefix.clone() } else { None };
            out.push((p, l, text_color));
        }
    }
    out
}

fn draw_line(font: Font, x: f64, top: f64, l: &Line, a: f32) {
    let mut x = x;
    if let Some((p, c)) = &l.0 {
        glass::text(font, x, top, p, [c[0], c[1], c[2], a]);
        x += glass::text_w(font, p);
    }
    glass::text(font, x, top, &l.1, [l.2[0], l.2[1], l.2[2], a]);
}

/// Draw the chat panel, its bottom left corner at (x, bottom), `width`
/// wide and at most `max_h` high.  `always_open`: the history shows even
/// when not typing (the lobby).
#[allow(clippy::too_many_arguments)]
pub fn draw(chat: &mut Chat, log: &[Message], font: Font, small: Font, x: f64, bottom: f64, width: f64, max_h: f64, now: u32, always_open: bool) {
    let lh = glass::text_h(font, "Ag") + 4.0;
    let inner = width - 2.0 * PAD;
    let open = chat.chatting || always_open;
    if !open {
        // the newest lines, fading out
        let mut shown: Vec<(Line, f32)> = Vec::new();
        for m in log.iter().rev() {
            let a = m.alpha(now);
            if a <= 0.0 {
                break;
            }
            let ls = lines_of(m, font, inner);
            for l in ls.into_iter().rev() {
                shown.push((l, a));
            }
            if shown.len() >= CLOSED_LINES {
                break;
            }
        }
        shown.truncate(CLOSED_LINES);
        chat.rect = None;
        if shown.is_empty() {
            return;
        }
        let h = shown.len() as f64 * lh + 2.0 * 7.0;
        let top = bottom - h;
        let a = shown.iter().map(|s| s.1).fold(0.0f32, f32::max);
        let g = glass::GLASS;
        glass::tinted_panel(x, top, width, h, glass::RADIUS, [g[0], g[1], g[2], g[3] * 0.82 * a], [glass::EDGE[0], glass::EDGE[1], glass::EDGE[2], glass::EDGE[3] * a]);
        let mut y = bottom - 7.0 - lh;
        for (l, a) in &shown {
            draw_line(font, x + PAD, y + 2.0, l, *a);
            y -= lh;
        }
        return;
    }
    // open: a header, the history and the line being typed
    let header = 30.0;
    let options_h = if chat.options.is_empty() { 0.0 } else { 28.0 };
    let input_h = if chat.chatting { INPUT_H + 8.0 } else { 26.0 };
    let all: Vec<Line> = log.iter().flat_map(|m| lines_of(m, font, inner)).collect();
    let room = ((max_h - header - options_h - input_h - 2.0 * PAD) / lh).floor().max(2.0) as usize;
    let rows = all.len().min(room).max(if always_open { room } else { 2 });
    let h = header + rows as f64 * lh + options_h + input_h + 2.0 * PAD;
    let top = bottom - h;
    chat.rect = Some((x, top, width, h));
    glass::panel(x, top, width, h);
    // header: title, who the line goes to, keys
    glass::text(small, x + PAD + 4.0, top + PAD, "CHAT", glass::DIM);
    if chat.chatting {
        let (label, gold) = match target(&chat.msg) {
            Some(n) if !n.is_empty() => (format!("To {}", n), true),
            Some(_) => ("Whisper to...".to_string(), true),
            None => ("To everybody".to_string(), false),
        };
        let cx = x + PAD + 4.0 + glass::text_w(small, "CHAT") + 12.0;
        let cw = glass::text_w(small, &label) + 18.0;
        let col = if gold { [1.0, 0.79, 0.3, 0.22] } else { [0.5, 0.82, 1.0, 0.18] };
        glass::fill(cx, top + PAD - 3.0, cw, 22.0, 11.0, col);
        glass::text(small, cx + 9.0, top + PAD, &label, if gold { glass::GOLD } else { glass::ICE });
        let mut kx = x + width - PAD;
        for (key, what) in [("Esc", "close"), ("Enter", "send")] {
            kx -= glass::text_w(small, what);
            glass::text(small, kx, top + PAD + 1.0, what, glass::DIM);
            kx -= glass::text_w(small, key) + 12.0 + 6.0;
            glass::keycap(small, kx, top + PAD - 2.0, key);
            kx -= 12.0;
        }
    }
    // history (scrolled back `scroll` lines)
    let max_scroll = all.len().saturating_sub(rows);
    chat.scroll = chat.scroll.min(max_scroll);
    let end = all.len() - chat.scroll;
    let start = end.saturating_sub(rows);
    let hist_top = top + header + PAD;
    glass::fill(x + 6.0, hist_top - 4.0, width - 12.0, rows as f64 * lh + 8.0, 10.0, [0.0, 0.0, 0.0, 0.16]);
    let mut y = hist_top + (rows - (end - start)) as f64 * lh;
    for l in &all[start..end] {
        draw_line(font, x + PAD + 4.0, y + 2.0, l, 1.0);
        y += lh;
    }
    if chat.scroll > 0 {
        let t = format!("{} newer lines below  (Page Down)", chat.scroll);
        let tw = glass::text_w(small, &t);
        glass::fill(x + width - PAD - tw - 16.0, hist_top + rows as f64 * lh - 22.0, tw + 12.0, 20.0, 10.0, [0.047, 0.086, 0.172, 0.9]);
        glass::text(small, x + width - PAD - tw - 10.0, hist_top + rows as f64 * lh - 20.0, &t, glass::ICE);
    } else if all.is_empty() {
        glass::text(small, x + PAD + 4.0, hist_top + 4.0, "Nothing said yet.", glass::DIM);
    }
    let mut y = hist_top + rows as f64 * lh + 8.0;
    // Tab's choices
    if !chat.options.is_empty() {
        let mut ox = x + PAD;
        for o in &chat.options {
            let ow = glass::text_w(small, o) + 16.0;
            if ox + ow > x + width - PAD {
                break;
            }
            glass::fill(ox, y, ow, 22.0, 11.0, [1.0, 1.0, 1.0, 0.1]);
            glass::text(small, ox + 8.0, y + 3.0, o, glass::TEXT);
            ox += ow + 6.0;
        }
        y += options_h;
    }
    // the line being typed
    if chat.chatting {
        glass::tile(x + PAD, y, width - 2.0 * PAD, INPUT_H, true);
        let tx = x + PAD + 10.0;
        let ty = y + (INPUT_H - glass::text_h(font, "Ag")) / 2.0;
        let room = width - 2.0 * PAD - 26.0;
        // (a long line: its end shows)
        let mut shown = chat.msg.as_str();
        while glass::text_w(font, shown) > room {
            let mut it = shown.chars();
            it.next();
            shown = it.as_str();
        }
        if chat.msg.is_empty() {
            glass::text(font, tx, ty, "Say something...   (>name: whisper, Tab: complete)", [0.66, 0.75, 0.85, 0.7]);
        } else {
            glass::text(font, tx, ty, shown, glass::TEXT);
        }
        if (crate::sdl::ticks() / 500).is_multiple_of(2) {
            let cx = tx + if chat.msg.is_empty() { 0.0 } else { glass::text_w(font, shown) } + 1.0;
            glass::fill(cx, y + 8.0, 2.0, INPUT_H - 16.0, 1.0, glass::ICE);
        }
    } else {
        let t = "Enter: chat";
        glass::text(small, x + PAD + 4.0, y + 2.0, t, glass::DIM);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whisper_targets() {
        assert_eq!(target("hello"), None);
        assert_eq!(target(">Pingu hi"), Some("Pingu"));
        assert_eq!(target(">"), Some(""));
    }

    #[test]
    fn closed_lines_fade() {
        let m = Message::notice(1000, "x");
        assert_eq!(m.alpha(1000 + SHOW_MS - 1), 1.0);
        assert!(m.alpha(1000 + SHOW_MS + FADE_MS / 2) < 1.0);
        assert_eq!(m.alpha(1000 + SHOW_MS + FADE_MS + 1), 0.0);
    }

    #[test]
    fn the_log_keeps_the_newest() {
        let mut log = Vec::new();
        for i in 0..KEEP + 10 {
            push(&mut log, Message::notice(i as u32, &i.to_string()));
        }
        assert_eq!(log.len(), KEEP);
        assert_eq!(log[0].text, "10");
    }
}
