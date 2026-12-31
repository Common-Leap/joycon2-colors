//! Backups on disk: ROOT/SERIAL/SIDE-DATE.bin, each with a .sha256.
//! Finished files are never replaced.
use crate::joycon::*;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

const BLOCKS: usize = SIZE / STEP;
/// Read first, and read twice: factory data, pairing and user calibration.
const KEY: [std::ops::Range<usize>; 3] = [AREA..AREA_END, 0x1F_A000..SIZE, 0x1_1000..AREA];

#[derive(Clone, Debug)]
pub struct Backup {
    pub path: PathBuf,
    pub time: String,
    pub colors: Colors,
}

pub fn default_root() -> PathBuf {
    let var = |k| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let home = var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default();
    let base = if cfg!(windows) {
        var("LOCALAPPDATA").unwrap_or(home)
    } else if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        var("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"))
    };
    data_folder(&base)
}

/// Backups stay in a folder with one of the app's old names if there is one.
pub fn data_folder(base: &Path) -> PathBuf {
    let old = ["joycon2-colors", "ounce-controllers"].map(|n| base.join(n));
    old.into_iter().find(|p| p.is_dir()).unwrap_or_else(|| base.join("ounce-controller-kit"))
}

fn private_dir(p: &Path) -> std::io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(p)
}

/// Writes a file beside `path`, then moves it into place.
pub fn put(path: &Path, parts: &[&[u8]], read_only: bool) -> std::io::Result<()> {
    let tmp = path.with_added_extension("tmp");
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp)?;
    for p in parts {
        f.write_all(p)?;
    }
    f.sync_all()?;
    if read_only {
        let mut m = f.metadata()?.permissions();
        m.set_readonly(true);
        f.set_permissions(m)?;
    }
    drop(f);
    fs::rename(tmp, path)
}

pub fn sum_path(p: &Path) -> PathBuf {
    p.with_added_extension("sha256")
}

fn hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// The bytes of a backup, if it is whole and matches its checksum.
pub fn load(path: &Path) -> Option<Vec<u8>> {
    let sum = fs::read_to_string(sum_path(path)).ok()?;
    let d = fs::read(path).ok()?;
    (d.len() == SIZE && sum.split_whitespace().next() == Some(&hex(&d))).then_some(d)
}

pub struct Store {
    pub root: PathBuf,
}

fn disk(e: std::io::Error) -> Fail {
    eprintln!("disk: {e}");
    Fail::Problem("The backup folder can't be written to.")
}

impl Store {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Whether a file is, or would be, in the backup folder.
    pub fn holds(&self, file: &Path) -> bool {
        let (Ok(root), Some(dir)) = (self.root.canonicalize(), file.parent()) else { return false };
        dir.canonicalize().is_ok_and(|d| d.starts_with(root))
    }

    pub fn folder(&self, serial: &str) -> Res<PathBuf> {
        assert!(good_serial(serial));
        let d = self.root.join(serial);
        private_dir(&d).map_err(disk)?;
        Ok(d)
    }

    /// Verified backups of this controller, oldest first.
    pub fn list(&self, serial: &str) -> Vec<(Backup, Vec<u8>)> {
        let Ok(dir) = fs::read_dir(self.root.join(serial)) else { return vec![] };
        let mut files: Vec<_> = dir.flatten().map(|f| f.path()).collect();
        files.retain(|p| p.extension().is_some_and(|e| e == "bin"));
        files.sort();
        let read = |path: PathBuf| {
            let data = load(&path)?;
            let id = identify(&data[AREA..]).ok().filter(|id| id.serial == serial)?;
            let t = fs::metadata(&path).ok()?.modified().ok()?;
            let time = chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d %H:%M").to_string();
            Some((Backup { path, time, colors: id.colors }, data))
        };
        files.into_iter().filter_map(read).collect()
    }

    pub fn add(&self, data: &[u8]) -> Res<PathBuf> {
        let id = identify(&data[AREA..])?;
        assert_eq!(data.len(), SIZE);
        let now = chrono::DateTime::<chrono::Local>::from(SystemTime::now());
        let name = format!("{}-{}.bin", id.kind.name(), now.format("%Y-%m-%d-%H%M%S"));
        let path = self.folder(&id.serial)?.join(name);
        if path.exists() {
            return Err(Fail::Problem("A backup with this date already exists."));
        }
        put(&sum_path(&path), &[hex(data).as_bytes(), b"\n"], true).map_err(disk)?;
        put(&path, &[data], true).map_err(disk)?;
        match load(&path) {
            Some(d) if d == data => Ok(path),
            _ => Err(Fail::Problem("The backup didn't save correctly.")),
        }
    }
}

/// An unfinished backup, so that a dropped connection can resume.
struct Partial {
    path: PathBuf,
    data: Vec<u8>,
    done: Vec<u8>,
}

impl Partial {
    fn open(dir: &Path) -> Self {
        let path = dir.join("unfinished.part");
        let mut data = fs::read(&path).unwrap_or_default();
        if data.len() != SIZE + BLOCKS {
            data = vec![0; SIZE + BLOCKS];
        }
        let done = data.split_off(SIZE);
        Self { path, data, done }
    }
    fn get(&self, i: usize) -> &[u8] {
        &self.data[i * STEP..][..STEP]
    }
    fn set(&mut self, i: usize, d: &[u8; STEP]) {
        self.data[i * STEP..][..STEP].copy_from_slice(d);
        self.done[i] = 1;
    }
    fn save(&self) -> Res<()> {
        put(&self.path, &[&self.data, &self.done], false).map_err(disk)
    }
    fn clear(&mut self) {
        self.data.fill(0);
        self.done.fill(0);
        let _ = fs::remove_file(&self.path);
    }
}

/// `tick(fraction, time left)` returns false to stop. Returns whether it finished.
pub async fn back_up(
    link: &mut Link,
    store: &Store,
    serial: &str,
    tick: &mut (dyn FnMut(f32, Option<Duration>) -> bool + Send),
) -> Res<bool> {
    let mut part = Partial::open(&store.folder(serial)?);
    let r = copy(link, &mut part, serial, tick).await;
    match r {
        Ok(true) => {
            store.add(&part.data)?;
            part.clear();
        }
        // An empty file is of no use, and a different controller's isn't either.
        _ if part.done.contains(&1) => part.save()?,
        _ => {}
    }
    r
}

async fn copy(
    link: &mut Link,
    part: &mut Partial,
    serial: &str,
    tick: &mut (dyn FnMut(f32, Option<Duration>) -> bool + Send),
) -> Res<bool> {
    let blocks = |r: &std::ops::Range<usize>| r.start / STEP..r.end / STEP;
    // What was read earlier must still be true, colors included.
    for i in blocks(&KEY[0]) {
        if part.done[i] == 1 && link.read(i * STEP).await? != part.get(i) {
            part.clear();
            break;
        }
    }
    let keys: Vec<usize> = KEY.iter().flat_map(blocks).collect();
    let rest = (0..BLOCKS).filter(|i| !KEY.iter().any(|r| blocks(r).contains(i)));
    let todo: Vec<usize> = keys.iter().copied().chain(rest).filter(|i| part.done[*i] == 0).collect();
    let start = Instant::now();
    let mut saved = start;
    for (n, i) in todo.iter().enumerate() {
        let left = (n > 50).then(|| start.elapsed().div_f64(n as f64).mul_f64((todo.len() - n) as f64));
        if !tick((BLOCKS - todo.len() + n) as f32 / BLOCKS as f32, left) {
            return Ok(false);
        }
        part.set(*i, &link.read(i * STEP).await?);
        if saved.elapsed() > Duration::from_secs(15) {
            saved = Instant::now();
            part.save()?;
        }
    }
    for i in keys {
        if !tick(1.0, None) {
            return Ok(false);
        }
        if link.read(i * STEP).await? != part.get(i) {
            part.done[i] = 0;
            return Err(Fail::Problem("Part of the memory read differently the second time. Start the backup again."));
        }
    }
    if identify(&part.data[AREA..])?.serial != serial {
        part.clear();
        return Err(Fail::Problem("The backup belongs to another controller."));
    }
    Ok(true)
}
