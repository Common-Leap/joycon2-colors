//! Simulated controllers for `--demo` and the tests.
use crate::joycon::*;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::mpsc::unbounded_channel;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum How {
    Works,
    Refuses,
    Damages,
}

pub struct Pad {
    pub img: Vec<u8>,
    pub how: How,
    pub reads: usize,
    pub writes: usize,
    pub drop_after: usize,
}

pub struct Pads {
    pub pads: [Arc<Mutex<Pad>>; 4],
    pub delay: Duration,
}

pub fn image(kind: Kind) -> Vec<u8> {
    let (serial, pid, form) = match kind {
        Kind::Left => (b"HBL00000001234\0\0", 0x67, 2),
        Kind::Right => (b"HBR00000005678\0\0", 0x66, 2),
        Kind::Pro => (b"HEJ00000004321\0\0", 0x69, 1),
        Kind::GameCube => (b"HGC00000008765\0\0", 0x73, 0),
    };
    let mut d = vec![0xFF; SIZE];
    for (i, b) in d[0x15000..0x35000].iter_mut().enumerate() {
        *b = ((i * 31) ^ (i >> 8)) as u8;
    }
    d[AREA..AREA + 2].copy_from_slice(&[1, 0]);
    d[AREA + 2..AREA + 18].copy_from_slice(serial);
    d[AREA + 18..AREA + 25].copy_from_slice(&[0x7E, 5, pid, 0x20, 1, 8, form]);
    d[COLORS_AT..][..12].copy_from_slice(crate::ui::stock(kind, 4).as_flattened());
    d[0x130A8..0x130B1].copy_from_slice(b"calibrate");
    d
}

impl Pads {
    pub fn new(delay: Duration, how: How, drop_after: usize) -> Self {
        let pad = |s| Arc::new(Mutex::new(Pad { img: image(s), how, reads: 0, writes: 0, drop_after }));
        Self { pads: Kind::ALL.map(pad), delay }
    }

    pub async fn open(&self, kind: Kind, transport: Transport) -> Res<Option<Wire>> {
        tokio::time::sleep(self.delay * 60).await;
        let (pad, delay) = (self.pads[kind as usize].clone(), self.delay);
        let ((out, mut cmds), (tell, notes)) = (unbounded_channel::<Vec<u8>>(), unbounded_channel());
        let tb = transport.byte();
        tokio::spawn(async move {
            let mut lit = false;
            while let Some(c) = cmds.recv().await {
                if !delay.is_zero() && (c[3] == 0xFD || pad.lock().unwrap().reads % 40 == 0) {
                    tokio::time::sleep(delay).await;
                }
                let mut p = pad.lock().unwrap();
                let mut r = vec![c[0], 1, tb, c[3], 16, 0x78, 0, 0];
                if c == LIGHT {
                    assert_eq!(transport, Transport::Ble);
                    lit = true;
                } else if c[..4] == [2, 0x91, tb, 4] {
                    if transport == Transport::Ble {
                        assert!(lit);
                    }
                    p.reads += 1;
                    if p.reads > p.drop_after {
                        return;
                    }
                    let a = u32::from_le_bytes(c[12..16].try_into().unwrap()) as usize;
                    r.extend([64, 0, 0, 0]);
                    r.extend(&c[12..16]);
                    r.extend(&p.img[a..a + STEP]);
                } else {
                    let n = c.len() as u8 - 16;
                    assert_eq!(c[..16], [2, 0x91, tb, 0xFD, 0, n + 8, 0, 0, n, 0x7E, 0, 0, 0x18, 0x30, 1, 0]);
                    p.writes += 1;
                    if p.how == How::Refuses {
                        r[1] = 0x81;
                    } else {
                        p.img[TYPE_AT..][..n as usize].copy_from_slice(&c[16..]);
                    }
                    if p.how == How::Damages {
                        p.img[0x130A8] ^= 1;
                    }
                }
                if tell.send(r).is_err() {
                    return;
                }
            }
        });
        Ok(Some(Wire { out, notes, transport }))
    }
}
