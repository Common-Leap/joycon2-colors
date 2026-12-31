//! A memory dump opened from a file, to look at its colors and save a copy with others.
use crate::{joycon::*, store::*};
use std::path::{Path, PathBuf};

pub struct Dump {
    pub path: PathBuf,
    pub id: Id,
    /// As it was opened.
    data: Vec<u8>,
}

impl Dump {
    pub fn open(path: &Path) -> Res<Self> {
        let unreadable = |_| Fail::Problem("The file can't be read.");
        // Looks at the size first, so that a huge file isn't loaded.
        if std::fs::metadata(path).map_err(unreadable)?.len() != SIZE as u64 {
            return Err(Fail::Problem("This isn't a whole 2 MB controller dump."));
        }
        let data = std::fs::read(path).map_err(unreadable)?;
        if data.len() != SIZE {
            return Err(Fail::Problem("This isn't a whole 2 MB controller dump."));
        }
        let id = identify(&data[AREA..]).map_err(|_| Fail::Problem("This isn't a dump of a Switch 2 controller."))?;
        Ok(Self { path: path.into(), id, data })
    }

    /// The whole dump with other colors. Nothing else in it changes.
    pub fn with(&self, colors: &Colors) -> Res<Vec<u8>> {
        let r = self.id.kind.look_range();
        let look = AREA + r.start..AREA + r.end;
        let new = new_look(self.id.kind, &self.data[look.clone()], &self.data[look.clone()], colors)?;
        let mut data = self.data.clone();
        data[look].copy_from_slice(&new);
        Ok(data)
    }

    /// Backups made by the app are never replaced.
    pub fn save(&self, colors: &Colors, to: &Path, store: &Store) -> Res<()> {
        let data = self.with(colors)?;
        if sum_path(to).exists() || store.holds(to) {
            return Err(Fail::Problem("Edited dumps can't go in the backup folder or replace a backup."));
        }
        put(to, &[&data], false).map_err(|_| Fail::Problem("The file can't be saved there."))?;
        match std::fs::read(to) {
            Ok(d) if d == data => Ok(()),
            _ => Err(Fail::Problem("The file didn't save correctly.")),
        }
    }

    pub fn file_name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    pub fn new_name(&self) -> String {
        format!("{}-edited.bin", self.path.file_stem().unwrap_or_default().to_string_lossy())
    }
}
