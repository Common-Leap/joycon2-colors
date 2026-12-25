//! Switch 2 controller commands. Only three are ever sent:
//!   09/07  player light, which tells the controller that it is connected
//!   02/04  flash read
//!   02/FD  factory write, always at 0x13018: a type byte and the RGB colors. Switch 2
//!          firmware 23.0.1 builds the same message for any number of colors.
use std::time::Duration;
use tokio::{
    sync::mpsc::{UnboundedReceiver, UnboundedSender},
    time::{Instant, timeout_at},
};

pub const SIZE: usize = 0x20_0000;
pub const STEP: usize = 0x40;
pub const AREA: usize = 0x1_3000;
pub const AREA_END: usize = 0x1_5000;
pub const TYPE_AT: usize = 0x1_3018;
pub const COLORS_AT: usize = 0x1_3019;
pub const LIGHT: [u8; 16] = [9, 0x91, 1, 7, 0, 8, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0];
const LIGHT_EVERY: Duration = Duration::from_secs(10);

/// As many as the controller stores. Empty if the console doesn't use them.
pub type Colors = Vec<[u8; 3]>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Left,
    Right,
    Pro,
    GameCube,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::Left, Self::Right, Self::Pro, Self::GameCube];

    pub fn from_pid(pid: u16) -> Option<Self> {
        match pid {
            0x2067 => Some(Self::Left),
            0x2066 => Some(Self::Right),
            0x2069 => Some(Self::Pro),
            0x2073 => Some(Self::GameCube),
            _ => None,
        }
    }
    pub fn pid(self) -> u16 {
        match self {
            Self::Left => 0x2067,
            Self::Right => 0x2066,
            Self::Pro => 0x2069,
            Self::GameCube => 0x2073,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Pro => "pro",
            Self::GameCube => "gamecube",
        }
    }

    /// How many stored colors the console uses, by the type byte before them. This is
    /// what firmware 23.0.1 does. For types that count 0 here it shows stock colors.
    /// It shows the GameCube controller as a fixed picture.
    pub fn stored(self, form: u8) -> usize {
        match (self, form) {
            (Self::GameCube, _) | (_, 0 | 0xFF) => 0,
            (Self::Pro, 1) => 4,
            (Self::Pro, _) => 9,
            (_, 1) => 0,
            (_, 2..=4) => 4,
            _ => 5,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Transport {
    #[default]
    Ble,
    Usb,
}

impl Transport {
    pub fn byte(self) -> u8 {
        match self {
            Self::Usb => 0,
            Self::Ble => 1,
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Fail {
    /// The connection is gone or silent.
    Lost(String),
    /// Text for the user.
    Problem(&'static str),
    /// The memory isn't what it should be after a write.
    Damaged,
}
pub type Res<T> = Result<T, Fail>;

pub fn lost(e: impl std::fmt::Display) -> Fail {
    Fail::Lost(e.to_string())
}

/// A connection. Dropping it disconnects; `notes` ends when the other side does.
pub struct Wire {
    pub out: UnboundedSender<Vec<u8>>,
    pub notes: UnboundedReceiver<Vec<u8>>,
    pub transport: Transport,
}

pub fn le16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

pub fn read_cmd(addr: usize, transport: Transport) -> Vec<u8> {
    assert!(addr + STEP <= SIZE);
    let mut c = vec![2, 0x91, transport.byte(), 4, 0, 8, 0, 0, STEP as u8, 0x7E, 0, 0];
    c.extend((addr as u32).to_le_bytes());
    c
}

pub fn write_cmd(type_and_colors: &[u8], transport: Transport) -> Vec<u8> {
    let mut c = vec![
        2,
        0x91,
        transport.byte(),
        0xFD,
        0,
        8 + type_and_colors.len() as u8,
        0,
        0,
        type_and_colors.len() as u8,
        0x7E,
        0,
        0,
    ];
    c.extend((TYPE_AT as u32).to_le_bytes());
    c.extend(type_and_colors);
    c
}

fn parse_read(p: &[u8], addr: usize) -> Option<[u8; STEP]> {
    (p.len() >= 16 + STEP
        && p[..2] == [2, 1]
        && p[3] == 4
        && p[8] as usize == STEP
        && p[12..16] == (addr as u32).to_le_bytes())
    .then(|| p[16..16 + STEP].try_into().unwrap())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Id {
    pub kind: Kind,
    pub serial: String,
    pub colors: Colors,
}

/// Reads the factory block that starts at 0x13000.
pub fn identify(head: &[u8]) -> Res<Id> {
    let unknown = Fail::Problem("This isn't a controller that the app recognizes.");
    let raw = &head[2..0x12];
    let end = raw.iter().rposition(|b| ![0, 0xFF].contains(b)).map_or(0, |i| i + 1);
    let serial = String::from_utf8_lossy(&raw[..end]).into_owned();
    let kind = Kind::from_pid(le16(head, 0x14)).filter(|_| le16(head, 0x12) == 0x057E);
    let (Some(kind), true) = (kind, good_serial(&serial)) else { return Err(unknown) };
    let n = kind.stored(head[TYPE_AT - AREA]);
    let colors = head[COLORS_AT - AREA..][..n * 3].chunks(3).map(|c| [c[0], c[1], c[2]]).collect();
    Ok(Id { kind, serial, colors })
}

pub fn good_serial(s: &str) -> bool {
    (8..=16).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// Compares two reads of the area that starts at 0x13000, apart from `n` colors.
pub fn same_except_colors(a: &[u8], b: &[u8], n: usize) -> bool {
    let (from, to) = (COLORS_AT - AREA, COLORS_AT - AREA + n * 3);
    a.len() == b.len() && a[..from] == b[..from] && a[to..] == b[to..]
}

/// Sends one command at a time: a controller drops overlapping ones.
pub struct Link {
    wire: Wire,
    lit: Option<Instant>,
}

impl Link {
    pub fn new(wire: Wire) -> Self {
        Self { wire, lit: None }
    }

    fn send(&mut self, cmd: Vec<u8>) -> Res<()> {
        while self.wire.notes.try_recv().is_ok() {}
        self.wire.out.send(cmd).map_err(|_| lost("link closed"))
    }

    /// The first message that `pick` accepts, or None after `wait`.
    async fn wait<T>(&mut self, wait: Duration, pick: impl Fn(&[u8]) -> Option<T>) -> Res<Option<T>> {
        let end = Instant::now() + wait;
        loop {
            match timeout_at(end, self.wire.notes.recv()).await {
                Err(_) => return Ok(None),
                Ok(None) => return Err(lost("link closed")),
                Ok(Some(p)) => {
                    if let Some(t) = pick(&p) {
                        return Ok(Some(t));
                    }
                }
            }
        }
    }

    /// Without this a controller stays in sync mode and drops the link.
    async fn light(&mut self) -> Res<()> {
        if self.wire.transport == Transport::Usb {
            return Ok(());
        }
        self.send(LIGHT.to_vec())?;
        self.wait(Duration::from_millis(1500), |p| p.starts_with(&[9]).then_some(())).await?;
        self.lit = Some(Instant::now());
        Ok(())
    }

    async fn stay_lit(&mut self) -> Res<()> {
        if self.wire.transport == Transport::Usb {
            return Ok(());
        }
        if self.lit.is_none_or(|t| t.elapsed() > LIGHT_EVERY) { self.light().await } else { Ok(()) }
    }

    /// Keeps an unused connection alive. Only returns when it is lost.
    /// Safe to cancel.
    pub async fn idle(&mut self) -> Fail {
        loop {
            if let Err(e) = self.stay_lit().await {
                return e;
            }
            if let Err(e) = self.wait(Duration::from_secs(1), |_| None::<()>).await {
                return e;
            }
        }
    }

    pub async fn read(&mut self, addr: usize) -> Res<[u8; STEP]> {
        self.stay_lit().await?;
        for _ in 0..5 {
            self.send(read_cmd(addr, self.wire.transport))?;
            if let Some(d) = self.wait(Duration::from_millis(1500), |p| parse_read(p, addr)).await? {
                return Ok(d);
            }
        }
        Err(lost(format!("no reply for {addr:#x}")))
    }

    pub async fn area(&mut self) -> Res<Vec<u8>> {
        let mut v = Vec::with_capacity(AREA_END - AREA);
        for a in (AREA..AREA_END).step_by(STEP) {
            v.extend(self.read(a).await?);
        }
        Ok(v)
    }

    /// Writes once, then reads the area back. `now` is the area as it is.
    pub async fn write_colors(&mut self, now: &[u8], colors: &Colors) -> Res<Vec<u8>> {
        let o = TYPE_AT - AREA;
        let n = colors.len();
        assert!((1..=9).contains(&n) && n == identify(now)?.colors.len());
        let mut want = now.to_vec();
        want[o + 1..o + 1 + n * 3].copy_from_slice(colors.as_flattened());
        assert!(same_except_colors(&want, now, n));
        self.light().await?;
        self.send(write_cmd(&want[o..o + 1 + n * 3], self.wire.transport))?;
        let ok = self
            .wait(Duration::from_secs(5), |p| (p.len() >= 4 && p[0] == 2 && p[3] == 0xFD).then(|| p[1] == 1))
            .await?;
        let after = self.area().await?;
        if after != want {
            return Err(if after == now {
                Fail::Problem("The controller refused the change. Nothing was written.")
            } else {
                Fail::Damaged
            });
        }
        if ok != Some(true) {
            return Err(Fail::Problem("The controller didn't confirm the write."));
        }
        Ok(after)
    }
}
