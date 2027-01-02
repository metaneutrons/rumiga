//! Native host-side reference tooling shared by the conformance harness.
//!
//! This module owns only host orchestration. It never enters the hardware
//! crates and never modifies a guest image or a captured reference.

mod audio;
mod fsuae;
mod trace;
mod util;
mod winuae;
mod winuae_build;

pub use util::sha256;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const REVISION: &str = "877cde8bb3df2c141b5c0847f40da7ca04b30189";
pub const FSUAE_VERSION: &str = "3.2.35";
pub const FSUAE_SHA256: &str = "f3d3cb8d3df34b0b0125c45a5a3e187ff71050be5dc8455cc4505c0380269117";

#[derive(Clone, Debug)]
pub struct BuildPaths {
    pub root: PathBuf,
    pub winuae_out: PathBuf,
    pub fsuae_out: PathBuf,
    pub common_probe: PathBuf,
    pub winuae_probe: PathBuf,
    pub fsuae_audio_probe: PathBuf,
    pub winuae_audio_probe: PathBuf,
}

impl BuildPaths {
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            winuae_out: root.join("target/winuae"),
            fsuae_out: root.join("target/fsuae"),
            common_probe: root.join("scripts/uae/probe.inc"),
            winuae_probe: root.join("scripts/winuae/probe.inc"),
            fsuae_audio_probe: root.join("scripts/uae/audio.inc"),
            winuae_audio_probe: root.join("scripts/uae/audio.inc"),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Machine {
    pub model: String,
    pub cpu: u32,
    pub chipset: String,
    pub chip_kib: u32,
    pub rom: PathBuf,
    pub rom_size: u64,
    pub slow_kib: u32,
    pub ntsc: bool,
}

impl Machine {
    #[must_use]
    pub fn a500() -> Self {
        let root = project_root();
        Self {
            model: "A500/512K".into(),
            cpu: 68000,
            chipset: "ocs".into(),
            chip_kib: 512,
            rom: env_path(
                "RUMIGA_A500_KICK13_ROM",
                &root.join("assets/kick.a500.34.005.rom"),
            ),
            rom_size: 262_144,
            slow_kib: 0,
            ntsc: false,
        }
    }

    #[must_use]
    pub fn a600() -> Self {
        let root = project_root();
        Self {
            model: "A600".into(),
            cpu: 68000,
            chipset: "ecs".into(),
            chip_kib: 1024,
            rom: env_path("RUMIGA_A600_ROM", &root.join("assets/kick.a600.40.063.rom")),
            rom_size: 524_288,
            slow_kib: 0,
            ntsc: false,
        }
    }

    #[must_use]
    pub fn a1200() -> Self {
        let root = project_root();
        Self {
            model: "A1200".into(),
            cpu: 68020,
            chipset: "aga".into(),
            chip_kib: 2048,
            rom: env_path(
                "RUMIGA_A1200_ROM",
                &root.join("assets/kick.a1200.40.068.rom"),
            ),
            rom_size: 524_288,
            slow_kib: 0,
            ntsc: false,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Swap {
    Eject,
    Boot,
    Insert(PathBuf),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Replay {
    pub path: Option<PathBuf>,
    pub fields: u32,
    pub swaps: Vec<(u32, Swap)>,
}

impl Replay {
    #[must_use]
    pub const fn new(fields: u32) -> Self {
        Self {
            path: None,
            fields,
            swaps: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Extra {
    pub settings: Vec<String>,
    pub env: BTreeMap<OsString, OsString>,
    pub synchronous_denise: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Controls {
    pub fetch: bool,
    pub blitter: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioEmulator {
    FsUae,
    WinUae,
}

pub use fsuae::{
    build as build_fsuae, compile_reference as compile_fsuae_reference,
    executable as fsuae_executable, rebuild_reference as rebuild_fsuae_reference,
    record as record_fsuae,
};
pub use winuae::capture as capture_winuae;
pub use winuae_build::{build as build_winuae, verify_build as verify_winuae};

fn project_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
}

pub type SourceInstrument = dyn Fn(&Path) -> Result<(), String>;

fn env_path(name: &str, fallback: &Path) -> PathBuf {
    let path = std::env::var_os(name).map_or_else(|| fallback.to_path_buf(), PathBuf::from);
    path.canonicalize().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_defaults_match_the_machine_profiles() {
        let root = Path::new("/repo");
        let paths = BuildPaths::new(root);
        assert_eq!(paths.winuae_out, root.join("target/winuae"));
        assert_eq!(paths.fsuae_out, root.join("target/fsuae"));
        assert_eq!(Machine::a500().rom_size, 262_144);
        assert_eq!(Machine::a600().model, "A600");
        assert_eq!(Machine::a1200().cpu, 68020);
        assert_eq!(Replay::new(1200).fields, 1200);
        assert_eq!(
            Controls::default(),
            Controls {
                fetch: false,
                blitter: false
            }
        );
        assert!(!Extra::default().synchronous_denise);
    }
}
