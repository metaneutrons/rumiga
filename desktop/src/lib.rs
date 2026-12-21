// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Local file adapter for machine images. Stop host input and network pumps
//! before taking ownership of the machine. Reconnect them after resume.
//!
//! ```no_run
//! # use rumiga_core::{MachineController, emulator::Emulator};
//! # use std::path::Path;
//! # fn example(machine: Emulator, path: &Path) -> std::io::Result<()> {
//! let mut controller = MachineController::from(machine);
//! rumiga_desktop::save_state(path, controller.suspend().unwrap())?;
//! let mut restored = MachineController::from(rumiga_desktop::load_state(path)?);
//! restored.resume().unwrap().run_frame();
//! # Ok(())
//! # }
//! ```

mod state;
use rumiga_core::emulator::SuspendedMachine;
pub use state::{MAX_STATE_BYTES, StateError, decode_state, encode_state};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

/// Save a private image including all ROM, memory and disk contents.
///
/// # Errors
/// Returns an error on encoding or I/O failure. The caller retains the
/// suspended machine. An existing image is replaced only after file sync.
pub fn save_state(path: &Path, machine: &SuspendedMachine) -> io::Result<()> {
    let image = encode_state(machine.state()).map_err(io::Error::other)?;
    atomic_write_file(path, &image)
}

/// Save without replacing an existing host file, even if another writer races.
///
/// # Errors
/// Returns an encoding or I/O error, including `AlreadyExists` for a taken name.
pub fn save_new_state(path: &Path, machine: &SuspendedMachine) -> io::Result<()> {
    let image = encode_state(machine.state()).map_err(io::Error::other)?;
    persist_file(path, &image, false)
}

/// Load a trusted local image without modifying a running emulator.
///
/// # Errors
/// Returns an I/O error for unreadable files and `InvalidData` for malformed,
/// incompatible or oversized images.
pub fn load_state(path: &Path) -> io::Result<SuspendedMachine> {
    let file = File::open(path)?;
    if file.metadata()?.len() > MAX_STATE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "oversized machine state",
        ));
    }
    let mut image = Vec::new();
    file.take(MAX_STATE_BYTES + 1).read_to_end(&mut image)?;
    decode_state(&image).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Stage the complete file on the same filesystem as its destination.
///
/// # Errors
/// Returns any create, write, sync or replacement error. A directory sync
/// failure on Unix can occur after the new file has become visible.
pub fn atomic_write_file(path: &Path, data: &[u8]) -> io::Result<()> {
    persist_file(path, data, true)
}

fn persist_file(path: &Path, data: &[u8], overwrite: bool) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(data)?;
    staged.as_file().sync_all()?;
    if overwrite {
        staged.persist(path)
    } else {
        staged.persist_noclobber(path)
    }
    .map_err(|error| error.error)?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rumiga_core::{MachineController, MachineStatus, emulator::Emulator, memory::MemoryConfig};

    #[test]
    fn disk_round_trip_and_failed_replacement_preserve_the_last_good_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.rumiga-state");
        let mut machine = Emulator::new(MemoryConfig::a500());
        machine.memory.chip_ram[7] = 42;
        let mut controller = MachineController::from(machine);
        let frozen = controller.suspend().unwrap();
        save_new_state(&path, frozen).unwrap();
        assert_eq!(
            save_new_state(&path, frozen).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let mut loaded = MachineController::from(load_state(&path).unwrap());
        assert_eq!(loaded.status(), MachineStatus::Suspended);
        let restored = loaded.resume().unwrap();
        assert_eq!(restored.memory.chip_ram[7], 42);
        restored.memory.chip_ram[7] = 99;
        save_state(&path, &loaded.stop().unwrap()).unwrap();
        assert_eq!(loaded.status(), MachineStatus::Stopped);
        assert!(save_state(dir.path(), controller.suspended().unwrap()).is_err());
        assert_eq!(controller.resume().unwrap().memory.chip_ram[7], 42);
        let mut invalid = Emulator::new(MemoryConfig::a500());
        invalid.framebuffer.clear();
        let paused = invalid.suspend();
        assert!(save_state(&path, &paused).is_err());
        assert_eq!(load_state(&path).unwrap().resume().memory.chip_ram[7], 99);
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
}
