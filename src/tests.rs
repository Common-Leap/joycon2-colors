use crate::{demo::*, joycon::*, radio::Radio, store::*, ui, worker::*};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, atomic::AtomicU32},
    time::Duration,
};

struct Rig {
    w: Worker,
    pad: Arc<Mutex<Pad>>,
    store: Arc<Store>,
    dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const NEW: Colors = [[0x32; 3], [0xAA; 3], [0xE6; 3], [0x32; 3]];

impl Rig {
    async fn new(backed_up: bool, how: How, drop_after: usize) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("joycon2-test-{}-{n}", std::process::id()));
        let store = Arc::new(Store::new(dir.clone()));
        if backed_up {
            store.add(&image(Side::Left)).unwrap();
        }
        let pads = Pads::new(Duration::ZERO, how, drop_after);
        let pad = pads.pads[0].clone();
        let radio = Arc::new(Radio::Demo(pads));
        let w = spawn(&tokio::runtime::Handle::current(), Side::Left, radio, store.clone(), || {});
        let rig = Self { w, pad, store, dir };
        rig.go(Cmd::Connect).await;
        rig
    }

    /// Sends a command and waits until the worker rests again.
    async fn go(&self, c: Cmd) -> View {
        assert!(self.w.tx.send(c).is_ok());
        for _ in 0..6000 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            let v = self.w.view.lock().unwrap().clone();
            if matches!(v.phase, Phase::Ready | Phase::Off) {
                return v;
            }
        }
        panic!("too slow");
    }
    fn counts(&self) -> (usize, Vec<u8>) {
        let p = self.pad.lock().unwrap();
        (p.writes, p.img.clone())
    }
}

#[tokio::test]
async fn backup_then_write_then_original() {
    let r = Rig::new(false, How::Works, usize::MAX).await;
    let before = image(Side::Left);
    assert_eq!(r.go(Cmd::Write(NEW)).await.message.unwrap(), "Back up this Joy-Con first.");
    let v = r.go(Cmd::Backup).await;
    assert_eq!((v.message, v.backups.len()), (None, 1));
    assert_eq!(load(&v.backups[0].path).unwrap(), before);
    assert!(std::fs::metadata(&v.backups[0].path).unwrap().permissions().readonly());
    assert_eq!(r.counts(), (0, before.clone()));

    let v = r.go(Cmd::Write(NEW)).await;
    assert_eq!((v.message, v.colors), (None, Some(NEW)));
    let mut want = before.clone();
    want[0x1301F..0x13022].fill(0xE6);
    assert_eq!(r.counts(), (2, want)); // the same colors first, then the new ones
    r.go(Cmd::Write(v.backups[0].colors)).await;
    assert_eq!(r.counts(), (3, before));
}

#[tokio::test]
async fn refused_write() {
    let r = Rig::new(true, How::Refuses, usize::MAX).await;
    assert!(r.go(Cmd::Write(NEW)).await.message.unwrap().contains("didn't confirm"));
    assert_eq!(r.counts(), (1, image(Side::Left)));
}

#[tokio::test]
async fn damage_blocks_more_writes() {
    let r = Rig::new(true, How::Damages, usize::MAX).await;
    let v = r.go(Cmd::Write(NEW)).await;
    assert!(v.stuck && v.message.is_some());
    r.go(Cmd::Write(NEW)).await;
    assert_eq!(r.counts().0, 1);
}

#[tokio::test]
async fn needs_a_matching_undamaged_backup() {
    let r = Rig::new(true, How::Works, usize::MAX).await;
    r.pad.lock().unwrap().img[0x130A8] ^= 1;
    assert!(r.go(Cmd::Write(NEW)).await.message.unwrap().contains("doesn't match"));
    r.pad.lock().unwrap().img[0x130A8] ^= 1;
    let path = r.w.view.lock().unwrap().backups[0].path.clone();
    let mut d = std::fs::read(&path).unwrap();
    d[0x1F0000] ^= 1;
    std::fs::rename(&path, path.with_extension("old")).unwrap();
    std::fs::write(&path, d).unwrap();
    assert!(r.go(Cmd::Write(NEW)).await.message.unwrap().contains("Back up"));
    assert_eq!(r.counts().0, 0);
}

#[tokio::test]
async fn other_color_formats_are_left_alone() {
    for kind in [0, 1, 5, 0xFF] {
        let r = Rig::new(false, How::Works, usize::MAX).await;
        r.pad.lock().unwrap().img[TYPE_AT] = kind;
        assert_eq!(r.go(Cmd::Backup).await.backups.len(), 1);
        assert!(r.go(Cmd::Write(NEW)).await.message.unwrap().contains("format"));
        assert_eq!(r.counts().0, 0);
    }
}

#[tokio::test]
async fn dropped_backup_resumes() {
    let r = Rig::new(false, How::Works, 9000).await;
    let v = r.go(Cmd::Backup).await;
    assert!(v.phase == Phase::Off && v.message.unwrap().contains("resume"));
    {
        let mut p = r.pad.lock().unwrap();
        (p.drop_after, p.reads) = (usize::MAX, 0);
    }
    r.go(Cmd::Connect).await;
    let v = r.go(Cmd::Backup).await;
    assert_eq!((v.message, v.backups.len()), (None, 1));
    assert!(r.pad.lock().unwrap().reads < 26000);
    assert_eq!(load(&v.backups[0].path).unwrap(), image(Side::Left));
}

#[tokio::test]
async fn changed_controller_restarts_the_backup() {
    let r = Rig::new(false, How::Works, 9000).await;
    r.go(Cmd::Backup).await;
    let want = {
        let mut p = r.pad.lock().unwrap();
        (p.drop_after, p.reads) = (usize::MAX, 0);
        p.img[COLORS_AT] = 0x77;
        p.img.clone()
    };
    r.go(Cmd::Connect).await;
    let v = r.go(Cmd::Backup).await;
    assert_eq!(load(&v.backups[0].path).unwrap(), want);
}

#[tokio::test]
async fn quitting_mid_backup_keeps_progress() {
    let mut r = Rig::new(false, How::Works, usize::MAX).await;
    r.w.tx.send(Cmd::Backup).ok().unwrap();
    while r.pad.lock().unwrap().reads < 2000 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    r.w.tx.send(Cmd::Quit).ok().unwrap();
    (&mut r.w.task).await.unwrap();
    assert!(r.store.folder("HBL00000001234").unwrap().join("unfinished.part").exists());
}

#[test]
fn hex_colors() {
    assert_eq!(ui::parse_hex(" #E6e6E6 "), Some([0xE6; 3]));
    assert_eq!(ui::parse_hex("010203"), Some([1, 2, 3]));
    for bad in ["", "#fff", "+12345", "#gggggg", "1234567", "ééé"] {
        assert_eq!(ui::parse_hex(bad), None, "{bad}");
    }
}
