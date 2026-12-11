//! Networking (IPv4 and IPv6) over TCP.
//!
//! - Every message travels in a frame: a u32 length, then the message (a
//!   type byte and big-endian fields; strings are a u16 length + UTF-8).
//!   A message of a type this version doesn't know is skipped, not fatal.
//! - A connection opens with a handshake: the player sends `Hello` (the
//!   protocol and game version, and their name), the host answers
//!   `Welcome` or `Refused` (a different version, a full lobby).
//! - Both sides ping each other every `PING_MS`; the answer gives the
//!   round trip time, and a connection that stays silent for `TIMEOUT_MS`
//!   is closed (a pulled cable is noticed, not waited on forever).
//! - Every connection has a reader and a writer thread.  The writer sends
//!   everything queued at once (a frame's worth of messages goes out as
//!   one packet, not dozens), and a player who falls too far behind is
//!   dropped instead of eating the host's memory.  The game polls a
//!   channel of events (messages and disconnections) once per frame.

use std::io::{BufReader, BufWriter, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const PORT: u16 = 5555;
/// Bumped whenever the messages change: games of another protocol are
/// refused with a clear reason.
pub const PROTOCOL: u16 = 9;
pub type ConnId = u32;

/// A ping this often ...
const PING_MS: u64 = 1000;
/// ... and a connection silent this long is dead.
pub const TIMEOUT_MS: u64 = 15_000;
/// The biggest frame either side accepts.
const MAX_FRAME: usize = 256 * 1024;
/// A connection with this much still to send has fallen behind for good.
const MAX_BACKLOG: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    // -- the connection ------------------------------------------------------
    /// player -> host: the first message
    Hello { protocol: u16, version: String, name: String },
    /// host -> player: you're in, with this id
    Welcome { player_id: u16 },
    /// host -> player: you're not (the connection is closed after it)
    Refused { reason: String },
    /// either way: leaving (the reason is shown to the other side)
    Bye { reason: String },
    Ping { t: u32 },
    Pong { t: u32 },

    // -- the lobby -----------------------------------------------------------
    /// host -> players: a player in the lobby (new or changed); `state`:
    /// see `LobbyState`, `ping` in ms
    LobbyPlayer { player_id: u16, name: String, color: [u8; 3], state: u8, ping: u16 },
    LobbyLeft { player_id: u16 },
    /// host -> players: the map chosen for the next match
    LobbyMap { mapname: String },
    /// host -> players: load this map, a match starts (or runs: join it)
    MatchLoad { mapname: String },
    /// player -> host: let me into the match that runs
    MatchJoin,
    /// player -> host: I left the match (back in the lobby)
    MatchLeave,
    /// host -> players: the match is over, back to the lobby
    MatchEnd,

    // -- the match -----------------------------------------------------------
    UnitPosition { unit_id: u16, x: i16, y: i16, dir_x: i8, dir_y: i8, state_id: u8, holding_id: u8 },
    /// everything about a penguin, for a player joining a running match
    UnitSnapshot { unit_id: u16, x: i16, y: i16, dir_x: i8, dir_y: i8, state_id: u8, holding_id: u8, warmth: i16, igloo: u16, snowballer: bool, snowballs: i16 },
    UnitAddEmblem { unit_id: u16, image_name: String, animate: bool, offset: (i16, i16) },
    UnitRemoveEmblem { unit_id: u16 },
    Warmth { unit_id: u16, warmth: i16 },
    Snowball { unit_id: u16, start_x: i32, start_y: i32, end_x: i32, end_y: i32, end_tile_x: u16, end_tile_y: u16, snowballs_left: i16, px: u16, py: u16 },
    UnitIglooChange { unit_id: u16, building_id: u16 },
    BuildingOwner { building_id: u16, player_id: u16 },
    /// an igloo's invasion: the takeover's progress (ms) now and whether
    /// it goes up; `counts`: [team, penguins inside, ...], the owner first
    BuildingJeopardy { building_id: u16, jeopardy: u8, player_taking_over_id: u16, progress: u16, rising: bool, counts: Vec<u16> },
    BuildingStorage { building_id: u16, fish: i16, crystal: i16, snow: i16, ice: i16 },
    CreateDmo { dmo_id: u16, image_name: String, position: (u16, u16), obstruction: bool, hidden: bool, minimapimage: String },
    DmoHidden { dmo_id: u16, hidden: u8 },
    ResourceQuantity { tx: i16, ty: i16, q: i16 },
    NewPlayer { player_id: u16, name: String, color: [u8; 3], loading: bool },
    WhoYouAre { player_id: u16 },
    SetJob { pos: (u16, u16), run_mode: bool, unit_ids: Vec<u16> },
    DisbanUnits { unit_ids: Vec<u16> },
    ClientFinishedLoading { player_id: u16 },
    GameStart,
    ChatMessage { msg: String, from_id: u16, to_id: u16 },
    PlayerVictory { player_id: u16, victory: Option<bool> },
    /// before the match: a player's choice (building_id 0xffff) or, from
    /// the host, the snowballers an igloo starts with
    Loadout { building_id: u16, snowballers: u16 },
    /// The game's own requests and news that have no message of their own
    /// (walls, alliances, power-ups, statistics, ...): a keyword and its
    /// values, as text (see the modules' `host_message` / `client_message`).
    Control { text: String },
}

/// Clamp a number into an integer field (a value that doesn't fit is
/// clamped instead of crashing the game).
pub fn clamp_i16(v: f64) -> i16 {
    v.clamp(i16::MIN as f64, i16::MAX as f64) as i16
}
pub fn clamp_i32(v: f64) -> i32 {
    v.clamp(i32::MIN as f64, i32::MAX as f64) as i32
}

struct W(Vec<u8>);

impl W {
    fn u8(&mut self, v: u8) {
        self.0.push(v)
    }
    fn i8(&mut self, v: i8) {
        self.0.push(v as u8)
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_be_bytes())
    }
    fn i16(&mut self, v: i16) {
        self.0.extend_from_slice(&v.to_be_bytes())
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes())
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_be_bytes())
    }
    fn string(&mut self, s: &str) {
        let b = s.as_bytes();
        let n = b.len().min(u16::MAX as usize);
        self.u16(n as u16);
        self.0.extend_from_slice(&b[..n]);
    }
    fn multi(&mut self, v: &[u16]) {
        self.u16(v.len().min(u16::MAX as usize) as u16);
        for x in v.iter().take(u16::MAX as usize) {
            self.u16(*x);
        }
    }
}

impl Msg {
    pub fn type_id(&self) -> u8 {
        match self {
            Msg::Hello { .. } => 1,
            Msg::Welcome { .. } => 2,
            Msg::Refused { .. } => 3,
            Msg::Bye { .. } => 4,
            Msg::Ping { .. } => 5,
            Msg::Pong { .. } => 6,
            Msg::LobbyPlayer { .. } => 10,
            Msg::LobbyLeft { .. } => 11,
            Msg::LobbyMap { .. } => 12,
            Msg::MatchLoad { .. } => 13,
            Msg::MatchJoin => 14,
            Msg::MatchLeave => 15,
            Msg::MatchEnd => 16,
            Msg::UnitPosition { .. } => 100,
            Msg::UnitSnapshot { .. } => 101,
            Msg::UnitAddEmblem { .. } => 102,
            Msg::UnitRemoveEmblem { .. } => 103,
            Msg::Warmth { .. } => 104,
            Msg::Snowball { .. } => 105,
            Msg::UnitIglooChange { .. } => 109,
            Msg::BuildingOwner { .. } => 110,
            Msg::BuildingJeopardy { .. } => 111,
            Msg::BuildingStorage { .. } => 112,
            Msg::CreateDmo { .. } => 114,
            Msg::DmoHidden { .. } => 115,
            Msg::ResourceQuantity { .. } => 117,
            Msg::NewPlayer { .. } => 120,
            Msg::WhoYouAre { .. } => 121,
            Msg::SetJob { .. } => 122,
            Msg::DisbanUnits { .. } => 123,
            Msg::ClientFinishedLoading { .. } => 124,
            Msg::GameStart => 224,
            Msg::ChatMessage { .. } => 225,
            Msg::PlayerVictory { .. } => 226,
            Msg::Loadout { .. } => 228,
            Msg::Control { .. } => 229,
        }
    }

    /// The message's bytes, without the frame.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W(Vec::with_capacity(32));
        w.u8(self.type_id());
        match self {
            Msg::Hello { protocol, version, name } => {
                w.u16(*protocol);
                w.string(version);
                w.string(name);
            }
            Msg::Welcome { player_id } => w.u16(*player_id),
            Msg::Refused { reason } | Msg::Bye { reason } => w.string(reason),
            Msg::Ping { t } | Msg::Pong { t } => w.u32(*t),
            Msg::LobbyPlayer { player_id, name, color, state, ping } => {
                w.u16(*player_id);
                w.string(name);
                w.u8(color[0]);
                w.u8(color[1]);
                w.u8(color[2]);
                w.u8(*state);
                w.u16(*ping);
            }
            Msg::LobbyLeft { player_id } => w.u16(*player_id),
            Msg::LobbyMap { mapname } | Msg::MatchLoad { mapname } => w.string(mapname),
            Msg::MatchJoin | Msg::MatchLeave | Msg::MatchEnd | Msg::GameStart => {}
            Msg::UnitPosition { unit_id, x, y, dir_x, dir_y, state_id, holding_id } => {
                w.u16(*unit_id);
                w.i16(*x);
                w.i16(*y);
                w.i8(*dir_x);
                w.i8(*dir_y);
                w.u8(*state_id);
                w.u8(*holding_id);
            }
            Msg::UnitSnapshot { unit_id, x, y, dir_x, dir_y, state_id, holding_id, warmth, igloo, snowballer, snowballs } => {
                w.u16(*unit_id);
                w.i16(*x);
                w.i16(*y);
                w.i8(*dir_x);
                w.i8(*dir_y);
                w.u8(*state_id);
                w.u8(*holding_id);
                w.i16(*warmth);
                w.u16(*igloo);
                w.u8(*snowballer as u8);
                w.i16(*snowballs);
            }
            Msg::UnitAddEmblem { unit_id, image_name, animate, offset } => {
                w.u16(*unit_id);
                w.string(image_name);
                w.u8(*animate as u8);
                w.i16(offset.0);
                w.i16(offset.1);
            }
            Msg::UnitRemoveEmblem { unit_id } => w.u16(*unit_id),
            Msg::Warmth { unit_id, warmth } => {
                w.u16(*unit_id);
                w.i16(*warmth);
            }
            Msg::Snowball { unit_id, start_x, start_y, end_x, end_y, end_tile_x, end_tile_y, snowballs_left, px, py } => {
                w.u16(*unit_id);
                w.i32(*start_x);
                w.i32(*start_y);
                w.i32(*end_x);
                w.i32(*end_y);
                w.u16(*end_tile_x);
                w.u16(*end_tile_y);
                w.i16(*snowballs_left);
                w.u16(*px);
                w.u16(*py);
            }
            Msg::UnitIglooChange { unit_id, building_id } => {
                w.u16(*unit_id);
                w.u16(*building_id);
            }
            Msg::BuildingOwner { building_id, player_id } => {
                w.u16(*building_id);
                w.u16(*player_id);
            }
            Msg::BuildingJeopardy { building_id, jeopardy, player_taking_over_id, progress, rising, counts } => {
                w.u16(*building_id);
                w.u8(*jeopardy);
                w.u16(*player_taking_over_id);
                w.u16(*progress);
                w.u8(*rising as u8);
                w.multi(counts);
            }
            Msg::BuildingStorage { building_id, fish, crystal, snow, ice } => {
                w.u16(*building_id);
                w.i16(*fish);
                w.i16(*crystal);
                w.i16(*snow);
                w.i16(*ice);
            }
            Msg::CreateDmo { dmo_id, image_name, position, obstruction, hidden, minimapimage } => {
                w.u16(*dmo_id);
                w.string(image_name);
                w.u16(position.0);
                w.u16(position.1);
                w.u8((*hidden as u8) | ((*obstruction as u8) << 1));
                w.string(minimapimage);
            }
            Msg::DmoHidden { dmo_id, hidden } => {
                w.u16(*dmo_id);
                w.u8(*hidden);
            }
            Msg::ResourceQuantity { tx, ty, q } => {
                w.i16(*tx);
                w.i16(*ty);
                w.i16(*q);
            }
            Msg::NewPlayer { player_id, name, color, loading } => {
                w.u16(*player_id);
                w.string(name);
                w.u8(color[0]);
                w.u8(color[1]);
                w.u8(color[2]);
                w.u8(*loading as u8);
            }
            Msg::WhoYouAre { player_id } => w.u16(*player_id),
            Msg::SetJob { pos, run_mode, unit_ids } => {
                w.u16(pos.0);
                w.u16(pos.1);
                w.u8(*run_mode as u8);
                w.multi(unit_ids);
            }
            Msg::DisbanUnits { unit_ids } => w.multi(unit_ids),
            Msg::ClientFinishedLoading { player_id } => w.u16(*player_id),
            Msg::ChatMessage { msg, from_id, to_id } => {
                w.string(msg);
                w.u16(*from_id);
                w.u16(*to_id);
            }
            Msg::PlayerVictory { player_id, victory } => {
                w.u16(*player_id);
                w.u8(match victory {
                    Some(true) => b't',
                    Some(false) => b'f',
                    None => b'n',
                });
            }
            Msg::Loadout { building_id, snowballers } => {
                w.u16(*building_id);
                w.u16(*snowballers);
            }
            Msg::Control { text } => w.string(text),
        }
        w.0
    }

    /// The message in its frame (as sent).
    pub fn frame(&self) -> Vec<u8> {
        let body = self.encode();
        let mut out = Vec::with_capacity(body.len() + 4);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    /// Read one message from a frame's bytes (`Ok(None)`: a type this
    /// version doesn't know).
    pub fn decode(b: &[u8]) -> Result<Option<Msg>, String> {
        let mut rd = Rd(b);
        let t = rd.u8()?;
        Ok(Some(match t {
            1 => Msg::Hello { protocol: rd.u16()?, version: rd.string()?, name: rd.string()? },
            2 => Msg::Welcome { player_id: rd.u16()? },
            3 => Msg::Refused { reason: rd.string()? },
            4 => Msg::Bye { reason: rd.string()? },
            5 => Msg::Ping { t: rd.u32()? },
            6 => Msg::Pong { t: rd.u32()? },
            10 => Msg::LobbyPlayer { player_id: rd.u16()?, name: rd.string()?, color: [rd.u8()?, rd.u8()?, rd.u8()?], state: rd.u8()?, ping: rd.u16()? },
            11 => Msg::LobbyLeft { player_id: rd.u16()? },
            12 => Msg::LobbyMap { mapname: rd.string()? },
            13 => Msg::MatchLoad { mapname: rd.string()? },
            14 => Msg::MatchJoin,
            15 => Msg::MatchLeave,
            16 => Msg::MatchEnd,
            100 => Msg::UnitPosition { unit_id: rd.u16()?, x: rd.i16()?, y: rd.i16()?, dir_x: rd.u8()? as i8, dir_y: rd.u8()? as i8, state_id: rd.u8()?, holding_id: rd.u8()? },
            101 => Msg::UnitSnapshot {
                unit_id: rd.u16()?,
                x: rd.i16()?,
                y: rd.i16()?,
                dir_x: rd.u8()? as i8,
                dir_y: rd.u8()? as i8,
                state_id: rd.u8()?,
                holding_id: rd.u8()?,
                warmth: rd.i16()?,
                igloo: rd.u16()?,
                snowballer: rd.u8()? != 0,
                snowballs: rd.i16()?,
            },
            102 => Msg::UnitAddEmblem { unit_id: rd.u16()?, image_name: rd.string()?, animate: rd.u8()? != 0, offset: (rd.i16()?, rd.i16()?) },
            103 => Msg::UnitRemoveEmblem { unit_id: rd.u16()? },
            104 => Msg::Warmth { unit_id: rd.u16()?, warmth: rd.i16()? },
            105 => Msg::Snowball {
                unit_id: rd.u16()?,
                start_x: rd.i32()?,
                start_y: rd.i32()?,
                end_x: rd.i32()?,
                end_y: rd.i32()?,
                end_tile_x: rd.u16()?,
                end_tile_y: rd.u16()?,
                snowballs_left: rd.i16()?,
                px: rd.u16()?,
                py: rd.u16()?,
            },
            109 => Msg::UnitIglooChange { unit_id: rd.u16()?, building_id: rd.u16()? },
            110 => Msg::BuildingOwner { building_id: rd.u16()?, player_id: rd.u16()? },
            111 => Msg::BuildingJeopardy {
                building_id: rd.u16()?,
                jeopardy: rd.u8()?,
                player_taking_over_id: rd.u16()?,
                progress: rd.u16()?,
                rising: rd.u8()? != 0,
                counts: rd.multi()?,
            },
            112 => Msg::BuildingStorage { building_id: rd.u16()?, fish: rd.i16()?, crystal: rd.i16()?, snow: rd.i16()?, ice: rd.i16()? },
            114 => {
                let dmo_id = rd.u16()?;
                let image_name = rd.string()?;
                let position = (rd.u16()?, rd.u16()?);
                let v = rd.u8()?;
                let minimapimage = rd.string()?;
                Msg::CreateDmo { dmo_id, image_name, position, obstruction: v & 2 != 0, hidden: v & 1 != 0, minimapimage }
            }
            115 => Msg::DmoHidden { dmo_id: rd.u16()?, hidden: rd.u8()? },
            117 => Msg::ResourceQuantity { tx: rd.i16()?, ty: rd.i16()?, q: rd.i16()? },
            120 => Msg::NewPlayer { player_id: rd.u16()?, name: rd.string()?, color: [rd.u8()?, rd.u8()?, rd.u8()?], loading: rd.u8()? != 0 },
            121 => Msg::WhoYouAre { player_id: rd.u16()? },
            122 => {
                let pos = (rd.u16()?, rd.u16()?);
                let run_mode = rd.u8()? != 0;
                Msg::SetJob { pos, run_mode, unit_ids: rd.multi()? }
            }
            123 => Msg::DisbanUnits { unit_ids: rd.multi()? },
            124 => Msg::ClientFinishedLoading { player_id: rd.u16()? },
            224 => Msg::GameStart,
            225 => Msg::ChatMessage { msg: rd.string()?, from_id: rd.u16()?, to_id: rd.u16()? },
            226 => {
                let player_id = rd.u16()?;
                let victory = match rd.u8()? {
                    b't' => Some(true),
                    b'f' => Some(false),
                    _ => None,
                };
                Msg::PlayerVictory { player_id, victory }
            }
            228 => Msg::Loadout { building_id: rd.u16()?, snowballers: rd.u16()? },
            229 => Msg::Control { text: rd.string()? },
            _ => return Ok(None),
        }))
    }
}

/// Read one frame's bytes from a stream.
fn read_frame(r: &mut impl Read) -> Result<Vec<u8>, String> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).map_err(read_error)?;
    let n = u32::from_be_bytes(len) as usize;
    if n == 0 || n > MAX_FRAME {
        return Err(format!("a broken message ({} bytes) - are both players running the same version?", n));
    }
    let mut b = vec![0u8; n];
    r.read_exact(&mut b).map_err(read_error)?;
    Ok(b)
}

struct Rd<'a>(&'a [u8]);

/// A readable reason for a failed read.
fn read_error(e: std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        UnexpectedEof => "the other side closed the connection".to_string(),
        ConnectionReset | ConnectionAborted | BrokenPipe => "the connection was cut".to_string(),
        TimedOut | WouldBlock => format!("no answer for {} seconds", TIMEOUT_MS / 1000),
        _ => e.to_string(),
    }
}

impl Rd<'_> {
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], String> {
        if self.0.len() < N {
            return Err("a message was cut short".into());
        }
        let (a, rest) = self.0.split_at(N);
        self.0 = rest;
        Ok(a.try_into().unwrap())
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.bytes::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_be_bytes(self.bytes()?))
    }
    fn i16(&mut self) -> Result<i16, String> {
        Ok(i16::from_be_bytes(self.bytes()?))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(self.bytes()?))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_be_bytes(self.bytes()?))
    }
    fn string(&mut self) -> Result<String, String> {
        let n = self.u16()? as usize;
        if self.0.len() < n {
            return Err("a message was cut short".into());
        }
        let (a, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(String::from_utf8_lossy(a).into_owned())
    }
    fn multi(&mut self) -> Result<Vec<u16>, String> {
        let n = self.u16()? as usize;
        (0..n).map(|_| self.u16()).collect()
    }
}

/// What the network tells the game.
#[derive(Debug)]
pub enum Event {
    Msg(Msg, ConnId),
    Disconnected(ConnId, String),
}

static NEXT_ID: AtomicU32 = AtomicU32::new(1);

/// What the reader and writer threads share with the game.
struct Shared {
    closed: AtomicBool,
    /// bytes queued and not sent yet (every frame queued is counted)
    backlog: AtomicUsize,
    /// the last round trip time (ms), and whether there was one yet
    rtt: AtomicU32,
    measured: AtomicBool,
}

pub struct Connection {
    pub id: ConnId,
    tx: Sender<Option<Vec<u8>>>,
    shared: Arc<Shared>,
    stream: TcpStream,
    /// (host) the handshake is done: the player gets what goes to everybody
    pub joined: bool,
}

impl Connection {
    fn new(stream: TcpStream, events: Sender<Event>) -> std::io::Result<Connection> {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(TIMEOUT_MS)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(TIMEOUT_MS)));
        let shared = Arc::new(Shared { closed: AtomicBool::new(false), backlog: AtomicUsize::new(0), rtt: AtomicU32::new(0), measured: AtomicBool::new(false) });
        let (tx, rx) = channel::<Option<Vec<u8>>>();
        let born = Instant::now();
        let lost = {
            let (sh, ev) = (shared.clone(), events.clone());
            move |s: &TcpStream, reason: String| {
                if !sh.closed.swap(true, Ordering::SeqCst) {
                    let _ = s.shutdown(Shutdown::Both);
                    let _ = ev.send(Event::Disconnected(id, reason));
                }
            }
        };
        // writer: everything queued goes out together; a ping when idle
        let ws = stream.try_clone()?;
        let (sh, lost_w) = (shared.clone(), lost.clone());
        std::thread::Builder::new().name(format!("net-send-{}", id)).spawn(move || {
            let mut out = BufWriter::with_capacity(64 * 1024, ws.try_clone().expect("socket"));
            let mut last_ping = Instant::now() - Duration::from_millis(PING_MS);
            loop {
                let first = match rx.recv_timeout(Duration::from_millis(PING_MS / 2)) {
                    Ok(item) => Some(item),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                let mut items: Vec<Option<Vec<u8>>> = first.into_iter().collect();
                items.extend(rx.try_iter());
                if last_ping.elapsed() >= Duration::from_millis(PING_MS) {
                    last_ping = Instant::now();
                    let ping = Msg::Ping { t: born.elapsed().as_millis() as u32 }.frame();
                    sh.backlog.fetch_add(ping.len(), Ordering::Relaxed);
                    items.push(Some(ping));
                }
                let mut closing = false;
                for item in items {
                    match item {
                        Some(data) => {
                            sh.backlog.fetch_sub(data.len(), Ordering::Relaxed);
                            if let Err(e) = out.write_all(&data) {
                                lost_w(&ws, format!("send: {}", read_error(e)));
                                return;
                            }
                        }
                        None => closing = true,
                    }
                }
                if let Err(e) = out.flush() {
                    lost_w(&ws, format!("send: {}", read_error(e)));
                    return;
                }
                if closing {
                    lost_w(&ws, "closed".into());
                    return;
                }
            }
        })?;
        // reader: answers pings itself (so a busy or loading game is not
        // taken for a dead one), hands the rest to the game
        let rs = stream.try_clone()?;
        let (sh, ptx) = (shared.clone(), tx.clone());
        std::thread::Builder::new().name(format!("net-recv-{}", id)).spawn(move || {
            let mut r = BufReader::with_capacity(64 * 1024, rs.try_clone().expect("socket"));
            loop {
                let m = read_frame(&mut r).and_then(|b| Msg::decode(&b));
                match m {
                    Ok(Some(Msg::Ping { t })) => {
                        let pong = Msg::Pong { t }.frame();
                        sh.backlog.fetch_add(pong.len(), Ordering::Relaxed);
                        let _ = ptx.send(Some(pong));
                    }
                    Ok(Some(Msg::Pong { t })) => {
                        let now = born.elapsed().as_millis() as u32;
                        sh.rtt.store(now.wrapping_sub(t).min(60_000), Ordering::Relaxed);
                        sh.measured.store(true, Ordering::Relaxed);
                    }
                    Ok(Some(m)) => {
                        if events.send(Event::Msg(m, id)).is_err() {
                            return;
                        }
                    }
                    Ok(None) => {} // (a newer message: skipped)
                    Err(e) => {
                        lost(&rs, e);
                        return;
                    }
                }
            }
        })?;
        Ok(Connection { id, tx, shared, stream, joined: false })
    }

    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst)
    }

    /// The last round trip time in ms (None until measured).
    pub fn ping(&self) -> Option<u32> {
        self.shared.measured.load(Ordering::Relaxed).then(|| self.shared.rtt.load(Ordering::Relaxed))
    }

    fn send_frame(&self, b: Vec<u8>) {
        if self.is_closed() {
            return;
        }
        let queued = self.shared.backlog.fetch_add(b.len(), Ordering::Relaxed) + b.len();
        if queued > MAX_BACKLOG {
            // (it can't keep up: better gone than taking the host down)
            self.close_now();
            return;
        }
        let _ = self.tx.send(Some(b));
    }

    pub fn send(&self, m: &Msg) {
        self.send_frame(m.frame());
    }

    /// Close after sending what is queued.
    pub fn close(&self) {
        let _ = self.tx.send(None);
    }

    /// Say why, then close.
    pub fn close_with(&self, m: &Msg) {
        self.send(m);
        self.close();
    }

    /// Close right away.
    pub fn close_now(&self) {
        if !self.shared.closed.swap(true, Ordering::SeqCst) {
            let _ = self.stream.shutdown(Shutdown::Both);
        }
    }
}

impl Drop for Connection {
    /// (a dropped connection is closed once what is queued is sent)
    fn drop(&mut self) {
        self.close();
    }
}

pub struct Server {
    listeners: Vec<TcpListener>,
    pub connections: Vec<Connection>,
    events_tx: Sender<Event>,
    events: Receiver<Event>,
}

/// Listen on `port` for IPv4 and IPv6.  Where the system allows it, one
/// IPv6 socket takes both; otherwise there is one socket for each.
fn listen(port: u16) -> std::io::Result<Vec<TcpListener>> {
    let v4 = || TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, port));
    match TcpListener::bind((std::net::Ipv6Addr::UNSPECIFIED, port)) {
        Ok(v6) => {
            #[allow(deprecated)]
            let dual = matches!(v6.only_v6(), Ok(false));
            if dual {
                Ok(vec![v6])
            } else {
                Ok(vec![v4()?, v6])
            }
        }
        // no IPv6 on this computer (or the port is taken: then v4 fails too)
        Err(_) => Ok(vec![v4()?]),
    }
}

impl Server {
    pub fn start(port: u16) -> Result<Server, String> {
        let listeners = listen(port).map_err(|e| format!("Could not open port {} ({}). Is another Snowballz game still hosting?", port, e))?;
        for l in &listeners {
            l.set_nonblocking(true).map_err(|e| e.to_string())?;
        }
        let (events_tx, events) = channel();
        Ok(Server { listeners, connections: Vec::new(), events_tx, events })
    }

    /// Whether IPv6 players can connect.
    pub fn has_ipv6(&self) -> bool {
        self.listeners.iter().any(|l| l.local_addr().map(|a| a.is_ipv6()).unwrap_or(false))
    }

    /// New connections since the last call (not joined until `join`).
    pub fn accept(&mut self) -> Vec<ConnId> {
        let mut out = Vec::new();
        for l in &self.listeners {
            // until WouldBlock: no more for now
            while let Ok((s, _addr)) = l.accept() {
                let _ = s.set_nonblocking(false);
                if let Ok(c) = Connection::new(s, self.events_tx.clone()) {
                    out.push(c.id);
                    self.connections.push(c);
                }
            }
        }
        out
    }

    /// The handshake is done: the connection gets what goes to everybody.
    pub fn join(&mut self, id: ConnId) {
        if let Some(c) = self.connections.iter_mut().find(|c| c.id == id) {
            c.joined = true;
        }
    }

    pub fn poll(&mut self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    /// Send to the joined connections (`to`: only these ones, joined or
    /// not), except `exclude`.
    pub fn send(&mut self, m: &Msg, to: Option<&[ConnId]>, exclude: &[ConnId]) {
        let data = m.frame();
        self.connections.retain(|c| !c.is_closed());
        for c in &self.connections {
            if exclude.contains(&c.id) {
                continue;
            }
            match to {
                Some(to) if !to.contains(&c.id) => continue,
                None if !c.joined => continue,
                _ => {}
            }
            c.send_frame(data.clone());
        }
    }

    pub fn get(&self, id: ConnId) -> Option<&Connection> {
        self.connections.iter().find(|c| c.id == id)
    }

    pub fn drop_connection(&mut self, id: ConnId) {
        self.connections.retain(|c| c.id != id);
    }

    /// Say why to everybody, and close every connection (the port is
    /// freed when the server is dropped).
    pub fn stop(&mut self, reason: &str) {
        for c in &self.connections {
            c.close_with(&Msg::Bye { reason: reason.to_string() });
        }
        self.connections.clear();
    }
}

pub struct Client {
    pub conn: Connection,
    events: Receiver<Event>,
    /// the id the host gave this player
    pub player_id: u16,
}

impl Client {
    /// Connect to an address as typed by the player (a name or an IPv4 /
    /// IPv6 address, optionally with a port: `host:port`, `[v6]:port`) and
    /// shake hands as `name`.
    pub fn connect(address: &str, default_port: u16, name: &str) -> Result<Client, String> {
        let (host, port) = parse_address(address, default_port)?;
        let addrs: Vec<_> = (host.as_str(), port).to_socket_addrs().map_err(|_| format!("Could not find the computer '{}'", host))?.collect();
        let mut last = "no address".to_string();
        for a in addrs {
            match TcpStream::connect_timeout(&a, Duration::from_secs(6)) {
                Ok(s) => return Client::handshake(s, name),
                Err(e) => {
                    use std::io::ErrorKind::*;
                    last = match e.kind() {
                        ConnectionRefused => "nobody is hosting a game there".to_string(),
                        TimedOut | WouldBlock => format!("no answer (check the address; the host's router must forward port {} and their firewall must allow the game)", port),
                        _ => {
                            let t = e.to_string();
                            t.split(" (os error").next().unwrap_or(&t).to_string()
                        }
                    }
                }
            }
        }
        Err(format!("Could not connect to {}: {}", address.trim(), last))
    }

    /// Say hello and wait for the host's answer.
    fn handshake(s: TcpStream, name: &str) -> Result<Client, String> {
        let (tx, rx) = channel();
        let conn = Connection::new(s, tx).map_err(|e| e.to_string())?;
        conn.send(&Msg::Hello { protocol: PROTOCOL, version: crate::crashlog::version().to_string(), name: name.to_string() });
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(Event::Msg(Msg::Welcome { player_id }, _)) => return Ok(Client { conn, events: rx, player_id }),
                Ok(Event::Msg(Msg::Refused { reason }, _)) => return Err(format!("The host said no: {}", reason)),
                Ok(Event::Msg(..)) => continue,
                Ok(Event::Disconnected(_, reason)) => return Err(format!("The host closed the connection ({}). Is it running the same version of Snowballz ({})?", reason, crate::crashlog::version())),
                Err(_) => {
                    conn.close_now();
                    return Err("The host did not answer. Is it running the same version of Snowballz?".into());
                }
            }
        }
    }

    pub fn poll(&mut self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}

/// Split "host", "host:port", "[v6]", "[v6]:port" or a bare IPv6 address
/// into (host, port).  Spaces and a pasted "http://" or trailing "/" are
/// ignored.
pub fn parse_address(text: &str, default_port: u16) -> Result<(String, u16), String> {
    let mut t: &str = text.trim();
    for prefix in ["snowballz://", "http://", "https://"] {
        if t.len() >= prefix.len() && t[..prefix.len()].eq_ignore_ascii_case(prefix) {
            t = &t[prefix.len()..];
        }
    }
    let t = t.trim_end_matches('/').trim();
    if t.is_empty() {
        return Err("Type the host's address first".into());
    }
    let bad_port = |p: &str| format!("'{}' is not a port number (1-65535)", p);
    let port_of = |p: &str| p.parse::<u16>().ok().filter(|&n| n > 0).ok_or_else(|| bad_port(p));
    if let Some(rest) = t.strip_prefix('[') {
        let (h, after) = rest.split_once(']').ok_or("A ']' is missing in the address")?;
        let port = match after.strip_prefix(':') {
            Some(p) => port_of(p)?,
            None if after.is_empty() => default_port,
            None => return Err(format!("Strange text after the address: '{}'", after)),
        };
        return Ok((h.to_string(), port));
    }
    match t.matches(':').count() {
        0 => Ok((t.to_string(), default_port)),
        1 => {
            let (h, p) = t.split_once(':').unwrap();
            Ok((h.to_string(), port_of(p)?))
        }
        _ => Ok((t.to_string(), default_port)), // a bare IPv6 address
    }
}

/// The address to give to other players: `host` or `host:port`, with
/// brackets around IPv6 addresses that have a port.
pub fn format_address(host: &str, port: u16, default_port: u16) -> String {
    match (port == default_port, host.contains(':')) {
        (true, _) => host.to_string(),
        (false, true) => format!("[{}]:{}", host, port),
        (false, false) => format!("{}:{}", host, port),
    }
}

/// The game's network: a server or a client.
pub enum Net {
    Server(Server),
    Client(Client),
}

impl Net {
    pub fn poll(&mut self) -> Vec<Event> {
        match self {
            Net::Server(s) => s.poll(),
            Net::Client(c) => c.poll(),
        }
    }

    /// Send to everybody who joined (the server) / to the server (a client).
    pub fn send(&mut self, m: &Msg) {
        match self {
            Net::Server(s) => s.send(m, None, &[]),
            Net::Client(c) => c.conn.send(m),
        }
    }

    /// Say goodbye (`reason`) and close.
    pub fn shutdown(&mut self, reason: &str) {
        match self {
            Net::Server(s) => s.stop(reason),
            Net::Client(c) => c.conn.close_with(&Msg::Bye { reason: reason.to_string() }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(m: Msg) {
        let f = m.frame();
        assert_eq!(u32::from_be_bytes(f[..4].try_into().unwrap()) as usize, f.len() - 4);
        let back = Msg::decode(&f[4..]).unwrap().unwrap();
        assert_eq!(back, m);
        // and read from a stream
        let back = Msg::decode(&read_frame(&mut &f[..]).unwrap()).unwrap().unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn messages_roundtrip() {
        roundtrip(Msg::Hello { protocol: PROTOCOL, version: "0.9.9".into(), name: "Pingu".into() });
        roundtrip(Msg::Welcome { player_id: 3 });
        roundtrip(Msg::Refused { reason: "full".into() });
        roundtrip(Msg::LobbyPlayer { player_id: 2, name: "Pingu".into(), color: [1, 2, 3], state: 1, ping: 42 });
        roundtrip(Msg::MatchLoad { mapname: "whiteforest".into() });
        roundtrip(Msg::MatchEnd);
        roundtrip(Msg::UnitPosition { unit_id: 7, x: -3, y: 140, dir_x: -1, dir_y: 1, state_id: 9, holding_id: 2 });
        roundtrip(Msg::UnitPosition { unit_id: 7, x: 3, y: 14, dir_x: 1, dir_y: 0, state_id: 4, holding_id: 3 });
        roundtrip(Msg::BuildingStorage { building_id: 3, fish: 2, crystal: -1, snow: 45, ice: 12 });
        roundtrip(Msg::UnitSnapshot { unit_id: 7, x: 3, y: 4, dir_x: 0, dir_y: -1, state_id: 6, holding_id: 1, warmth: 9, igloo: 2, snowballer: true, snowballs: 1 });
        roundtrip(Msg::Snowball { unit_id: 1, start_x: -20, start_y: 30, end_x: 4000, end_y: -5, end_tile_x: 3, end_tile_y: 4, snowballs_left: 1, px: 3, py: 3 });
        roundtrip(Msg::NewPlayer { player_id: 0xffff, name: "Snowballer".into(), color: [0, 0, 0], loading: true });
        roundtrip(Msg::SetJob { pos: (4, 5), run_mode: true, unit_ids: vec![1, 2, 3] });
        roundtrip(Msg::CreateDmo { dmo_id: 2, image_name: "plugins/powerup/powerup_1.png".into(), position: (30, 84), obstruction: false, hidden: true, minimapimage: "m.png".into() });
        roundtrip(Msg::PlayerVictory { player_id: 2, victory: None });
        roundtrip(Msg::BuildingJeopardy { building_id: 3, jeopardy: 1, player_taking_over_id: 2, progress: 12345, rising: true, counts: vec![1, 2, 2, 3, 4, 1] });
        roundtrip(Msg::ChatMessage { msg: "héllo".into(), from_id: 1, to_id: 0xffff });
        roundtrip(Msg::GameStart);
        roundtrip(Msg::Loadout { building_id: 0xffff, snowballers: 12 });
        roundtrip(Msg::Control { text: "#wall 1 2 3".repeat(400) });
    }

    #[test]
    fn unknown_and_broken_messages() {
        // a type from a newer version is skipped
        assert_eq!(Msg::decode(&[250, 1, 2]).unwrap(), None);
        // a cut message is an error, not a crash
        assert!(Msg::decode(&[100, 0]).is_err());
        assert!(Msg::decode(&[225, 0, 9, b'a']).is_err());
        // a silly frame length too
        assert!(read_frame(&mut &[0xff, 0xff, 0xff, 0xff][..]).is_err());
        assert!(read_frame(&mut &[0, 0, 0, 0][..]).is_err());
    }

    #[test]
    fn addresses() {
        let p = |t: &str| parse_address(t, 5555);
        assert_eq!(p("203.0.113.7").unwrap(), ("203.0.113.7".into(), 5555));
        assert_eq!(p(" 203.0.113.7:5556 ").unwrap(), ("203.0.113.7".into(), 5556));
        assert_eq!(p("myhost.example.org").unwrap(), ("myhost.example.org".into(), 5555));
        assert_eq!(p("2001:db8::5").unwrap(), ("2001:db8::5".into(), 5555));
        assert_eq!(p("[2001:db8::5]:6000").unwrap(), ("2001:db8::5".into(), 6000));
        assert_eq!(p("[2001:db8::5]").unwrap(), ("2001:db8::5".into(), 5555));
        assert_eq!(p("http://1.2.3.4:7/").unwrap(), ("1.2.3.4".into(), 7));
        assert!(p("1.2.3.4:abc").is_err());
        assert!(p("1.2.3.4:0").is_err());
        assert!(p("").is_err());
        assert_eq!(format_address("203.0.113.7", 5555, 5555), "203.0.113.7");
        assert_eq!(format_address("203.0.113.7", 5556, 5555), "203.0.113.7:5556");
        assert_eq!(format_address("2001:db8::5", 5556, 5555), "[2001:db8::5]:5556");
    }

    fn free_port() -> u16 {
        TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    /// A host that welcomes (or refuses) whoever says hello, on a thread.
    fn host(port: u16, refuse: Option<&'static str>) -> std::thread::JoinHandle<Server> {
        let mut s = Server::start(port).unwrap();
        std::thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(5);
            while Instant::now() < until {
                s.accept();
                for e in s.poll() {
                    if let Event::Msg(Msg::Hello { name, .. }, c) = e {
                        match refuse {
                            Some(r) => s.get(c).unwrap().close_with(&Msg::Refused { reason: r.into() }),
                            None => {
                                s.join(c);
                                s.send(&Msg::Welcome { player_id: 7 }, Some(&[c]), &[]);
                                s.send(&Msg::ChatMessage { msg: format!("hi {}", name), from_id: 1, to_id: 0xffff }, None, &[]);
                                return s;
                            }
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            s
        })
    }

    #[test]
    fn handshake_welcome_and_ping() {
        let port = free_port();
        let h = host(port, None);
        let mut c = Client::connect(&format!("127.0.0.1:{}", port), 1, "Pingu").unwrap();
        assert_eq!(c.player_id, 7);
        // what goes to everybody reaches a joined player
        let until = Instant::now() + Duration::from_secs(3);
        let mut heard = false;
        while Instant::now() < until && !heard {
            heard = c.poll().iter().any(|e| matches!(e, Event::Msg(Msg::ChatMessage { msg, .. }, _) if msg == "hi Pingu"));
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(heard);
        // the pings measure the round trip (on both sides)
        let s = h.join().unwrap();
        std::thread::sleep(Duration::from_millis(PING_MS + 400));
        assert!(c.conn.ping().is_some());
        assert!(s.connections[0].ping().is_some());
    }

    #[test]
    fn handshake_refused() {
        let port = free_port();
        let _h = host(port, Some("the game is full"));
        let err = Client::connect(&format!("127.0.0.1:{}", port), 1, "Pingu").err().unwrap();
        assert!(err.contains("the game is full"), "{}", err);
    }

    #[test]
    fn server_takes_ipv4_and_ipv6() {
        let port = free_port();
        let mut s = Server::start(port).unwrap();
        let v4 = TcpStream::connect(format!("127.0.0.1:{}", port));
        assert!(v4.is_ok(), "{:?}", v4.err());
        let v6 = (s.has_ipv6() && TcpListener::bind("[::1]:0").is_ok()).then(|| TcpStream::connect(format!("[::1]:{}", port)));
        if let Some(v6) = &v6 {
            assert!(v6.is_ok(), "{:?}", v6.as_ref().err());
        }
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(s.accept().len(), 1 + v6.is_some() as usize);
        // the port is taken now (macOS lets an IPv4 socket share a port
        // with a dual-stack one, so it is not checked there)
        if !cfg!(target_os = "macos") {
            assert!(Server::start(port).is_err());
        }
        drop(s);
        let err = Client::connect(&format!("127.0.0.1:{}", port), 1, "x").err().unwrap();
        assert!(err.contains("nobody is hosting"), "{}", err);
    }
}
