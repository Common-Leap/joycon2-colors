//! Linux only: a minimal ATT client on the LE fixed channel.
//!
//! BlueZ's own GATT client asks for secondary services, which a Joy-Con 2 never
//! answers, so its discovery hangs. This uses known handles instead, after
//! checking that they carry the expected UUIDs.
use crate::joycon::*;
use std::{
    io::Error,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    time::Duration,
};
use tokio::{io::unix::AsyncFd, sync::mpsc::unbounded_channel, time::timeout};

pub const CMD_H: u16 = 0x14;
pub const RSP_H: u16 = 0x1A;
const CCC_H: u16 = 0x1B;

pub struct Sock(AsyncFd<OwnedFd>);

fn check(r: impl TryInto<usize>) -> std::io::Result<usize> {
    r.try_into().map_err(|_| Error::last_os_error())
}

impl Sock {
    pub fn new(fd: OwnedFd) -> std::io::Result<Self> {
        // SAFETY: an OwnedFd keeps the same descriptor open until it is dropped.
        Ok(Self(unsafe { AsyncFd::register(fd) }?))
    }

    pub async fn send(&self, p: &[u8]) -> std::io::Result<()> {
        let f = |fd: &AsyncFd<OwnedFd>| {
            check(unsafe { libc::send(fd.as_raw_fd(), p.as_ptr().cast(), p.len(), libc::MSG_NOSIGNAL) })
        };
        loop {
            let mut g = self.0.writable().await?;
            if let Ok(r) = g.try_io(f) {
                return r.map(|_| ());
            }
        }
    }

    pub async fn recv(&self) -> std::io::Result<Vec<u8>> {
        let mut b = vec![0; 1024];
        loop {
            let mut g = self.0.readable().await?;
            let r = g.try_io(|fd| check(unsafe { libc::recv(fd.as_raw_fd(), b.as_mut_ptr().cast(), b.len(), 0) }));
            match r {
                Ok(Ok(0)) => return Err(Error::other("closed")),
                Ok(r) => {
                    b.truncate(r?);
                    return Ok(b);
                }
                Err(_) => {}
            }
        }
    }

    /// Answers the controller's own requests. True if `p` was one.
    async fn answer(&self, p: &[u8]) -> std::io::Result<bool> {
        match p[0] {
            0x02 => self.send(&[3, 0, 2]).await?,
            0x1D => self.send(&[0x1E]).await?,
            op if op % 2 == 0 && op & 0x40 == 0 => self.send(&[1, op, 0, 0, 6]).await?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    async fn request(&self, p: &[u8]) -> Res<Vec<u8>> {
        let reply = async {
            self.send(p).await?;
            loop {
                let r = self.recv().await?;
                if !self.answer(&r).await? && r[0] != 0x1B {
                    return Ok::<_, Error>(r);
                }
            }
        };
        let r = timeout(Duration::from_secs(5), reply).await.map_err(lost)?.map_err(lost)?;
        if r[0] == p[0] + 1 { Ok(r) } else { Err(lost(format!("ATT reply {:02x?}", &r[..r.len().min(5)]))) }
    }
}

/// `address` is in the usual written order.
pub async fn connect(address: [u8; 6]) -> Res<Wire> {
    let sock = timeout(Duration::from_secs(15), open(address)).await.map_err(lost)?.map_err(lost)?;
    start(sock).await
}

async fn open(address: [u8; 6]) -> std::io::Result<Sock> {
    // struct sockaddr_l2: family, psm, bdaddr, cid (4 = ATT), type (1 = LE public)
    let addr = |mut mac: [u8; 6]| {
        mac.reverse();
        let mut a = [0u8; 14];
        a[..2].copy_from_slice(&(libc::AF_BLUETOOTH as u16).to_ne_bytes());
        a[4..10].copy_from_slice(&mac);
        a[10] = 4;
        a[12] = 1;
        a
    };
    let kind = libc::SOCK_SEQPACKET | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC;
    let (from, to) = (addr([0; 6]), addr(address));
    let fd = check(unsafe { libc::socket(libc::AF_BLUETOOTH, kind, 0) })? as i32;
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    check(unsafe { libc::bind(fd.as_raw_fd(), from.as_ptr().cast(), 14) })?;
    if let Err(e) = check(unsafe { libc::connect(fd.as_raw_fd(), to.as_ptr().cast(), 14) })
        && e.raw_os_error() != Some(libc::EINPROGRESS)
    {
        return Err(e);
    }
    let s = Sock::new(fd)?;
    let _ = s.0.writable().await?;
    let (mut err, mut len) = (0i32, 4);
    check(unsafe {
        libc::getsockopt(s.0.as_raw_fd(), libc::SOL_SOCKET, libc::SO_ERROR, (&raw mut err).cast(), &mut len)
    })?;
    if err == 0 { Ok(s) } else { Err(Error::from_raw_os_error(err)) }
}

pub async fn start(s: Sock) -> Res<Wire> {
    let unexpected = Fail::Problem("This controller's Bluetooth layout isn't the one the app expects.");
    let r = s.request(&[2, 0, 2]).await?;
    if r.len() < 3 || (le16(&r, 1) as usize) < 16 + STEP + 3 {
        return Err(lost("MTU too small"));
    }
    // Find Information: format, handle, UUID
    let info = |h: u16| [4, h as u8, 0, h as u8, 0];
    for (h, u) in crate::radio::uuids() {
        let mut want = vec![5, 2, h as u8, 0];
        want.extend(u.as_u128().to_le_bytes());
        if s.request(&info(h)).await? != want {
            return Err(unexpected);
        }
    }
    if s.request(&info(CCC_H)).await? != [5, 1, CCC_H as u8, 0, 2, 0x29] {
        return Err(unexpected);
    }
    s.request(&[0x12, CCC_H as u8, 0, 1, 0]).await?;

    let ((out, mut cmds), (tell, notes)) = (unbounded_channel::<Vec<u8>>(), unbounded_channel());
    tokio::spawn(async move {
        loop {
            tokio::select! {
                c = cmds.recv() => {
                    let Some(c) = c else { break };
                    let mut p = vec![0x52, CMD_H as u8, 0];
                    p.extend(c);
                    if s.send(&p).await.is_err() { break }
                }
                p = s.recv() => {
                    let Ok(p) = p else { break };
                    if p.len() > 3 && p[0] == 0x1B && le16(&p, 1) == RSP_H {
                        let _ = tell.send(p[3..].to_vec());
                    } else if s.answer(&p).await.is_err() { break }
                }
            }
        }
    });
    Ok(Wire { out, notes, transport: Transport::Ble })
}

/// A shorter connection interval triples the speed but needs root, so this runs
/// itself through sudo, and only where that needs no password.
pub async fn ask_for_speed(address: &str) {
    let Ok(exe) = std::env::current_exe() else { return };
    let mut c = std::process::Command::new("sudo");
    c.arg("-n").arg(exe).args([SPEED_ARG, address]);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let _ = tokio::task::spawn_blocking(move || c.status()).await;
}

pub const SPEED_ARG: &str = "--faster-link";

/// The part that runs as root: changes the interval of one open connection.
pub fn faster_link(address: &str) -> std::io::Result<()> {
    const HCIGETCONNLIST: libc::c_ulong = 0x8004_48D4;
    let mut mac: Vec<u8> = address.split(':').filter_map(|b| u8::from_str_radix(b, 16).ok()).collect();
    mac.reverse();
    let kind = libc::SOCK_RAW | libc::SOCK_CLOEXEC;
    let fd = check(unsafe { libc::socket(libc::AF_BLUETOOTH, kind, 1) })? as i32;
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    for dev in 0..4u16 {
        // struct hci_conn_list_req: dev_id, conn_num, then 16 bytes per connection
        let mut list = [0u8; 4 + 16 * 16];
        list[..2].copy_from_slice(&dev.to_ne_bytes());
        list[2] = 16;
        if unsafe { libc::ioctl(fd.as_raw_fd(), HCIGETCONNLIST as _, list.as_mut_ptr()) } < 0 {
            continue;
        }
        let n = le16(&list, 2) as usize;
        let Some(c) = list[4..].chunks(16).take(n).find(|c| c[2..8] == mac[..]) else { continue };
        let mut addr = [0u8; 6];
        addr[..2].copy_from_slice(&(libc::AF_BLUETOOTH as u16).to_ne_bytes());
        addr[2..4].copy_from_slice(&dev.to_ne_bytes());
        check(unsafe { libc::bind(fd.as_raw_fd(), addr.as_ptr().cast(), 6) })?;
        // LE Connection Update: 15 ms, no latency, 2 s supervision timeout
        let mut p = vec![1, 0x13, 0x20, 14, c[0], c[1]];
        for v in [12u16, 12, 0, 200, 0, 0] {
            p.extend(v.to_le_bytes());
        }
        check(unsafe { libc::write(fd.as_raw_fd(), p.as_ptr().cast(), p.len()) })?;
        std::thread::sleep(Duration::from_millis(500));
        return Ok(());
    }
    Err(Error::other("not connected"))
}

#[cfg(test)]
#[tokio::test]
async fn talks_att() {
    use std::os::unix::net::UnixDatagram;
    let (a, b) = UnixDatagram::pair().unwrap();
    for s in [&a, &b] {
        s.set_nonblocking(true).unwrap();
    }
    let pad = Sock::new(b.into()).unwrap();
    let peer = tokio::spawn(async move {
        pad.send(&[2, 0, 2]).await.unwrap(); // the controller asks for an MTU too
        let mut seen = vec![];
        loop {
            let p = pad.recv().await.unwrap();
            let r = match p[0] {
                2 => vec![3, 0, 2],
                3 => continue,
                4 if p[1] == 0x1B => vec![5, 1, 0x1B, 0, 2, 0x29],
                4 => {
                    let u = crate::radio::uuids().into_iter().find(|u| u.0 == p[1] as u16).unwrap().1;
                    [&[5, 2, p[1], 0][..], &u.as_u128().to_le_bytes()].concat()
                }
                0x12 => {
                    seen = p[1..].to_vec();
                    vec![0x13]
                }
                0x52 => {
                    pad.send(&[&[0x1B, 0x1A, 0][..], &p[3..]].concat()).await.unwrap();
                    return (seen, p);
                }
                op => panic!("{op:#x}"),
            };
            pad.send(&r).await.unwrap();
        }
    });
    let mut w = start(Sock::new(a.into()).unwrap()).await.unwrap();
    w.out.send(LIGHT.to_vec()).unwrap();
    assert_eq!(w.notes.recv().await.unwrap(), LIGHT);
    let (ccc, sent) = peer.await.unwrap();
    assert_eq!(ccc, [0x1B, 0, 1, 0]);
    assert_eq!(sent[..3], [0x52, 0x14, 0]);
}
