use crate::Error;
use rumiga_gary::{BANK_BYTES, ROM_BYTES};

pub const KIB: usize = 1024;

/// Select one of the demonstrated A500 configurations. No CPU is advertised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MachineConfig {
    pub slow_kib: usize,
}

pub const A500: [MachineConfig; 2] = [
    MachineConfig { slow_kib: 0 },
    MachineConfig {
        slow_kib: BANK_BYTES / KIB,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidatedBoard {
    expanded: bool,
}

impl MachineConfig {
    /// # Errors
    /// Rejects unlisted expansion sizes rather than rounding to a preset.
    pub fn resolve(self) -> Result<ValidatedBoard, Error> {
        if !A500.contains(&self) {
            return Err(Error::UnsupportedExpansion);
        }
        Ok(ValidatedBoard {
            expanded: self.slow_kib != 0,
        })
    }
}

impl ValidatedBoard {
    #[must_use]
    pub const fn chip_bytes(self) -> usize {
        BANK_BYTES
    }
    #[must_use]
    pub const fn rom_bytes(self) -> usize {
        ROM_BYTES
    }
    #[must_use]
    pub const fn ram_bytes(self) -> usize {
        if self.expanded {
            2 * BANK_BYTES
        } else {
            BANK_BYTES
        }
    }
    #[must_use]
    pub const fn expanded(self) -> bool {
        self.expanded
    }
}
