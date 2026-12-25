//! Simulated Joy-Cons for `--demo` and the tests.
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
    pub pads: [Arc<Mutex<Pad>>; 2],
    pub delay: Duration,
}

pub fn image(side: Side) -> Vec<u8> {
    let left = side == Side::Left;
    let mut d = vec![0xFF; SIZE];
    for (i, b) in d[0x15000..0x35000].iter_mut().enumerate() {
        *b = ((i * 31) ^ (i >> 8)) as u8;
    }
    d[AREA..AREA + 2].copy_from_slice(&[1, 0]);
    d[AREA + 2..AREA + 18].copy_from_slice(if left { b"HBL00000001234\0\0" } else { b"HBR00000005678\0\0" });
    d[AREA + 18..AREA + 25].copy_from_slice(&[0x7E, 5, if left { 0x67 } else { 0x66 }, 0x20, 1, 8, 2]);
    d[COLORS_AT..][..12].copy_from_slice(crate::ui::stock(side).as_flattened());
    d[0x130A8..0x130B1].copy_from_slice(b"calibrate");
    d
}

impl Pads {
    pub fn new(delay: Duration, how: How, drop_after: usize) -> Self {
        let pad = |s| Arc::new(Mutex::new(Pad { img: image(s), how, reads: 0, writes: 0, drop_after }));
        Self { pads: [pad(Side::Left), pad(Side::Right)], delay }
    }

    pub async fn open(&self, side: Side) -> Res<Option<Wire>> {
        tokio::time::sleep(self.delay * 60).await;
        let (pad, delay) = (self.pads[side as usize].clone(), self.delay);
        let ((out, mut cmds), (tell, notes)) = (unbounded_channel::<Vec<u8>>(), unbounded_channel());
        tokio::spawn(async move {
            let mut lit = false;
            while let Some(c) = cmds.recv().await {
                if !delay.is_zero() && (c[3] == 0xFD || pad.lock().unwrap().reads % 40 == 0) {
                    tokio::time::sleep(delay).await;
                }
                let mut p = pad.lock().unwrap();
                let mut r = vec![c[0], 1, 1, c[3], 16, 0x78, 0, 0];
                if c == LIGHT {
                    lit = true;
                } else if c[..4] == [2, 0x91, 1, 4] {
                    assert!(lit);
                    p.reads += 1;
                    if p.reads > p.drop_after {
                        return;
                    }
                    let a = u32::from_le_bytes(c[12..16].try_into().unwrap()) as usize;
                    r.extend([64, 0, 0, 0]);
                    r.extend(&c[12..16]);
                    r.extend(&p.img[a..a + STEP]);
                } else {
                    assert_eq!(c[..16], [2, 0x91, 1, 0xFD, 0, 21, 0, 0, 13, 0x7E, 0, 0, 0x18, 0x30, 1, 0]);
                    assert_eq!(c.len(), 29);
                    p.writes += 1;
                    if p.how == How::Refuses {
                        r[1] = 0x81;
                    } else {
                        p.img[TYPE_AT..TYPE_AT + 13].copy_from_slice(&c[16..]);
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
        Ok(Some(Wire { out, notes }))
    }
}
