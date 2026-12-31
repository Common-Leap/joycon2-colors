use crate::{demo::*, dump::Dump, joycon::*, radio::Radio, store::*, ui, worker::*};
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

fn new() -> Colors {
    vec![[0x32; 3], [0xAA; 3], [0xE6; 3], [0x32; 3]]
}

impl Rig {
    async fn new(backed_up: bool, how: How, drop_after: usize) -> Self {
        Self::with(Kind::Left, None, backed_up, how, drop_after, Transport::Ble).await
    }

    async fn with(
        kind: Kind,
        form: Option<u8>,
        backed_up: bool,
        how: How,
        drop_after: usize,
        transport: Transport,
    ) -> Self {
        let mut img = image(kind);
        if let Some(f) = form {
            img[TYPE_AT] = f;
        }
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("ounce-test-{}-{n}", std::process::id()));
        let store = Arc::new(Store::new(dir.clone()));
        if backed_up {
            store.add(&img).unwrap();
        }
        let pads = Pads::new(Duration::ZERO, how, drop_after);
        let pad = pads.pads[kind as usize].clone();
        pad.lock().unwrap().img = img;
        let radio = Arc::new(Radio::Demo(pads));
        let w = spawn(&tokio::runtime::Handle::current(), kind, radio, store.clone(), || {});
        let rig = Self { w, pad, store, dir };
        rig.go(Cmd::Connect(transport)).await;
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
    let before = image(Kind::Left);
    assert_eq!(r.go(Cmd::Write(new())).await.message.unwrap(), "Back up this controller first.");
    let v = r.go(Cmd::Backup).await;
    assert_eq!((v.message, v.backups.len()), (None, 1));
    assert_eq!(load(&v.backups[0].path).unwrap(), before);
    assert!(std::fs::metadata(&v.backups[0].path).unwrap().permissions().readonly());
    assert_eq!(r.counts(), (0, before.clone()));

    let v = r.go(Cmd::Write(new())).await;
    assert_eq!((v.message, v.colors), (None, Some(new())));
    let mut want = before.clone();
    want[0x1301F..0x13022].fill(0xE6);
    assert_eq!(r.counts(), (2, want)); // the same colors first, then the new ones
    r.go(Cmd::Write(v.backups[0].colors.clone())).await;
    assert_eq!(r.counts(), (3, before));
}

#[tokio::test]
async fn refused_write() {
    let r = Rig::new(true, How::Refuses, usize::MAX).await;
    assert!(r.go(Cmd::Write(new())).await.message.unwrap().contains("didn't confirm"));
    assert_eq!(r.counts(), (1, image(Kind::Left)));
}

#[tokio::test]
async fn damage_blocks_more_writes() {
    let r = Rig::new(true, How::Damages, usize::MAX).await;
    let v = r.go(Cmd::Write(new())).await;
    assert!(v.stuck && v.message.is_some());
    r.go(Cmd::Write(new())).await;
    assert_eq!(r.counts().0, 1);
}

#[tokio::test]
async fn needs_a_matching_undamaged_backup() {
    let r = Rig::new(true, How::Works, usize::MAX).await;
    r.pad.lock().unwrap().img[0x130A8] ^= 1;
    assert!(r.go(Cmd::Write(new())).await.message.unwrap().contains("doesn't match"));
    r.pad.lock().unwrap().img[0x130A8] ^= 1;
    let path = r.w.view.lock().unwrap().backups[0].path.clone();
    let mut d = std::fs::read(&path).unwrap();
    d[0x1F0000] ^= 1;
    std::fs::rename(&path, path.with_extension("old")).unwrap();
    std::fs::write(&path, d).unwrap();
    assert!(r.go(Cmd::Write(new())).await.message.unwrap().contains("Back up"));
    assert_eq!(r.counts().0, 0);
}

fn many(n: usize) -> Colors {
    (0..n as u8).map(|i| [i + 1, i + 101, i + 201]).collect()
}

#[tokio::test]
async fn unset_and_fixed_colors_are_left_alone() {
    use Kind::*;
    for (kind, form) in [(Left, 0xFF), (Pro, 0xFF), (GameCube, 0), (GameCube, 2)] {
        let r = Rig::with(kind, Some(form), false, How::Works, usize::MAX, Transport::Ble).await;
        let v = r.go(Cmd::Backup).await;
        assert_eq!((v.colors, v.backups.len()), (Some(vec![]), 1));
        for c in [vec![], new(), many(kind.parts())] {
            assert!(r.go(Cmd::Write(c)).await.message.unwrap().contains("can't be changed"));
        }
        assert_eq!(r.counts().0, 0);
    }
}

// The type byte, and what it becomes for stock, four and all colors.
#[tokio::test]
async fn left_modes() {
    every_mode(Kind::Left, &[(0, [0, 2, 5]), (2, [0, 2, 5]), (5, [0, 2, 5])]).await;
}

#[tokio::test]
async fn right_modes() {
    every_mode(Kind::Right, &[(1, [1, 2, 5]), (4, [0, 4, 5]), (9, [0, 2, 9])]).await;
}

#[tokio::test]
async fn pro_modes() {
    every_mode(Kind::Pro, &[(0, [0, 1, 4]), (1, [0, 1, 4])]).await;
}

#[tokio::test]
async fn special_pro_modes() {
    every_mode(Kind::Pro, &[(2, [0, 1, 2]), (4, [0, 1, 4])]).await;
}

/// Switches from every type to every mode and back.
async fn every_mode(kind: Kind, forms: &[(u8, [u8; 3])]) {
    for &(form, after) in forms {
        let all = kind.parts();
        let r = Rig::with(kind, Some(form), false, How::Works, usize::MAX, Transport::Ble).await;
        if kind.stored(form) == all {
            r.pad.lock().unwrap().img[COLORS_AT..][..all * 3].fill(0x55);
        }
        let before = r.counts().1;
        r.store.add(&before).unwrap();
        assert!(r.go(Cmd::Write(many(all - 2))).await.message.is_some());
        for (n, form) in [0, 4, all].into_iter().zip(after) {
            let v = r.go(Cmd::Write(many(n))).await;
            assert_eq!((v.message, v.colors), (None, Some(many(n))), "{kind:?} {n}");
            let img = r.counts().1;
            assert_eq!(img[TYPE_AT], form);
            assert_eq!(img[COLORS_AT..][..n * 3], *many(n).as_flattened());
            assert!(same_except_look(&img[AREA..AREA_END], &before[AREA..AREA_END], kind));
            // Straight back, then again for the next mode.
            let v = r.go(Cmd::Write(v.backups[0].colors.clone())).await;
            assert_eq!((v.message, r.counts().1), (None, before.clone()));
        }
        // From one mode to the next without going back in between.
        for n in [all, 4, all, 0, all, 0, 4, 0] {
            assert_eq!(r.go(Cmd::Write(many(n))).await.message, None, "{kind:?} {n}");
            assert_eq!(kind.stored(r.counts().1[TYPE_AT]), n);
        }
        let first = identify(&before[AREA..]).unwrap().colors;
        assert_eq!(r.go(Cmd::Write(first)).await.message, None);
        assert_eq!(r.counts().1, before);
    }
}

#[tokio::test]
async fn occupied_space_blocks_more_colors() {
    let r = Rig::with(Kind::Pro, None, false, How::Works, usize::MAX, Transport::Ble).await;
    r.pad.lock().unwrap().img[COLORS_AT + 20] = 7;
    let before = r.counts().1;
    r.store.add(&before).unwrap();
    assert!(r.go(Cmd::Write(many(9))).await.message.unwrap().contains("isn't empty"));
    assert_eq!(r.counts(), (0, before));
}

/// The factory bytes of a Zelda Pro Controller 2.
#[tokio::test]
async fn zelda_edition() {
    let look = [
        0x04, 0x23, 0x23, 0x23, 0xA0, 0xA0, 0xA0, 0xCD, 0xB9, 0x41, 0x3C, 0x64, 0x4B, 0xCD, 0xB9, 0x41, 0xCD, 0xB9,
        0x41, 0x28, 0x28, 0x28, 0x28, 0x6E, 0x4B, 0xCD, 0xB9, 0x41,
    ];
    let mut img = image(Kind::Pro);
    img[TYPE_AT..][..look.len()].copy_from_slice(&look);
    let colors = identify(&img[AREA..]).unwrap().colors;
    assert_eq!(colors.len(), 9);
    // The same colors give an ordinary one the same bytes.
    let r = Rig::with(Kind::Pro, None, true, How::Works, usize::MAX, Transport::Ble).await;
    assert_eq!(r.go(Cmd::Write(colors)).await.message, None);
    assert_eq!(r.counts(), (2, img));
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
    r.go(Cmd::Connect(Transport::Ble)).await;
    let v = r.go(Cmd::Backup).await;
    assert_eq!((v.message, v.backups.len()), (None, 1));
    assert!(r.pad.lock().unwrap().reads < 26000);
    assert_eq!(load(&v.backups[0].path).unwrap(), image(Kind::Left));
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
    r.go(Cmd::Connect(Transport::Ble)).await;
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
fn cmd_transport_byte() {
    assert_eq!(read_cmd(AREA, Transport::Usb)[2], 0);
    assert_eq!(read_cmd(AREA, Transport::Ble)[2], 1);
    assert_eq!(write_cmd(&[2, 1, 2, 3], Transport::Usb)[2], 0);
    assert_eq!(write_cmd(&[2, 1, 2, 3], Transport::Ble)[2], 1);
}

#[tokio::test]
async fn usb_backup_then_ble_write() {
    let r = Rig::with(Kind::Left, None, false, How::Works, usize::MAX, Transport::Usb).await;
    let before = image(Kind::Left);
    let v = r.go(Cmd::Backup).await;
    assert_eq!((v.transport, v.message, v.backups.len()), (Transport::Usb, None, 1));
    assert_eq!(load(&v.backups[0].path).unwrap(), before);
    assert_eq!(r.counts(), (0, before.clone()));

    r.go(Cmd::Disconnect).await;
    let v = r.go(Cmd::Connect(Transport::Ble)).await;
    assert_eq!((v.transport, v.backups.len()), (Transport::Ble, 1));
    let v = r.go(Cmd::Write(new())).await;
    assert_eq!((v.message, v.colors), (None, Some(new())));
    let mut want = before;
    want[0x1301F..0x13022].fill(0xE6);
    assert_eq!(r.counts(), (2, want));
}

#[tokio::test]
async fn usb_write_and_refusal() {
    let r = Rig::with(Kind::Left, None, true, How::Works, usize::MAX, Transport::Usb).await;
    let before = image(Kind::Left);
    let v = r.go(Cmd::Write(new())).await;
    assert_eq!((v.transport, v.message, v.colors), (Transport::Usb, None, Some(new())));
    let mut want = before.clone();
    want[0x1301F..0x13022].fill(0xE6);
    assert_eq!(r.counts(), (2, want));

    let r = Rig::with(Kind::Left, None, true, How::Refuses, usize::MAX, Transport::Usb).await;
    assert!(r.go(Cmd::Write(new())).await.message.unwrap().contains("over USB. Try Bluetooth"));
    assert_eq!(r.counts(), (1, before));
}

#[tokio::test]
async fn usb_mode_switch() {
    let r = Rig::with(Kind::Pro, None, true, How::Works, usize::MAX, Transport::Usb).await;
    let before = image(Kind::Pro);
    let v = r.go(Cmd::Write(many(9))).await;
    assert_eq!((v.message, v.colors), (None, Some(many(9))));
    r.go(Cmd::Write(v.backups[0].colors.clone())).await;
    assert_eq!(r.counts(), (3, before));
}

#[test]
fn hex_colors() {
    assert_eq!(ui::parse_hex(" #E6e6E6 "), Some([0xE6; 3]));
    assert_eq!(ui::parse_hex("010203"), Some([1, 2, 3]));
    for bad in ["", "#fff", "+12345", "#gggggg", "1234567", "ééé"] {
        assert_eq!(ui::parse_hex(bad), None, "{bad}");
    }
}

#[test]
fn dump_files() {
    let dir = std::env::temp_dir().join(format!("ounce-dump-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let store = Store::new(dir.join("store"));
    for kind in Kind::ALL {
        let (from, to) = (dir.join("a.bin"), dir.join(format!("{}.bin", kind.name())));
        let img = image(kind);
        std::fs::write(&from, &img).unwrap();
        let d = Dump::open(&from).unwrap();
        assert_eq!((d.id.kind, d.new_name().as_str()), (kind, "a-edited.bin"));
        for n in [0, 4, kind.parts()] {
            let saved = d.save(&many(n), &to, &store);
            if kind == Kind::GameCube {
                assert!(saved.is_err() && !to.exists());
                continue;
            }
            saved.unwrap();
            let new = Dump::open(&to).unwrap();
            assert_eq!(new.id.colors, many(n));
            // Nothing outside the type and colors changes.
            let look = AREA + kind.look_range().start..AREA + kind.look_range().end;
            let mut b = std::fs::read(&to).unwrap();
            b[look.clone()].copy_from_slice(&img[look]);
            assert!(b == img);
        }
        if kind != Kind::GameCube {
            d.save(&d.id.colors, &to, &store).unwrap();
            assert!(std::fs::read(&to).unwrap() == img);
        }
        assert!(std::fs::read(&from).unwrap() == img);
        // Backups stay as they are, and nothing is added next to them.
        let backup = store.add(&img).unwrap();
        let d = Dump::open(&backup).unwrap();
        for to in [backup.clone(), backup.with_file_name("new.bin")] {
            assert!(d.save(&many(4), &to, &store).is_err());
        }
        assert!(load(&backup).unwrap() == img);
    }
    for bad in [vec![], vec![0; SIZE], vec![0xFF; SIZE], image(Kind::Pro)[1..].to_vec()] {
        std::fs::write(dir.join("bad.bin"), bad).unwrap();
        assert!(Dump::open(&dir.join("bad.bin")).is_err());
    }
    assert!(Dump::open(&dir.join("none.bin")).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn old_backup_folder_is_kept() {
    let base = std::env::temp_dir().join(format!("ounce-folder-{}", std::process::id()));
    assert_eq!(data_folder(&base), base.join("ounce-controller-kit"));
    // The oldest name wins, since that's where the first backups are.
    for old in ["ounce-controllers", "joycon2-colors"] {
        std::fs::create_dir_all(base.join(old)).unwrap();
        assert_eq!(data_folder(&base), base.join(old));
    }
    std::fs::remove_dir_all(&base).unwrap();
}
