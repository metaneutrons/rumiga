use crate::{Error, MachineConfig, ValidatedBoard, fabric::Fabric};

/// A fresh board, distinct from a saved continuation.
pub struct Prepared<'a>(pub(crate) MachineState<'a>);

impl<'a> Prepared<'a> {
    /// Bind immutable content and clear only the required part of the caller's RAM.
    ///
    /// # Errors
    /// Invalid geometry or insufficient storage leaves all buffers untouched.
    pub fn new(config: MachineConfig, rom: &'a [u8], ram: &'a mut [u8]) -> Result<Self, Error> {
        let board = config.resolve()?;
        if rom.len() != board.rom_bytes() {
            return Err(Error::RomGeometry);
        }
        ram.get_mut(..board.ram_bytes())
            .ok_or(Error::RamCapacity)?
            .fill(0);
        Ok(Self(MachineState {
            board,
            rom,
            ram,
            fabric: Fabric::default(),
            dirty: None,
            engine: None,
        }))
    }

    /// Bind a previously modified image for lifecycle tests. No drive is simulated.
    #[must_use]
    pub const fn with_dirty_medium(mut self, image: &'a [u8]) -> Self {
        self.0.dirty = Some(image);
        self
    }
}

/// All state of this bench at a settled tick. No host paths, codec or handles.
#[must_use = "retain any dirty medium before discarding a stopped machine"]
pub struct MachineState<'a> {
    pub(crate) board: ValidatedBoard,
    pub(crate) rom: &'a [u8],
    pub(crate) ram: &'a mut [u8],
    pub(crate) fabric: Fabric,
    pub(crate) engine: Option<crate::probe::Engine>,
    pub(crate) dirty: Option<&'a [u8]>,
}

impl<'a> MachineState<'a> {
    #[must_use]
    pub const fn board(&self) -> ValidatedBoard {
        self.board
    }

    #[must_use]
    pub const fn dirty_medium(&self) -> Option<&'a [u8]> {
        self.dirty
    }

    /// Duplicate the continuation into independent RAM. Immutable media can be shared.
    ///
    /// # Errors
    /// ROM bytes must match exactly and the destination must fit the board.
    pub fn copy_into<'b>(&self, rom: &'b [u8], ram: &'b mut [u8]) -> Result<MachineState<'b>, Error>
    where
        'a: 'b,
    {
        if self.rom != rom {
            return Err(Error::WrongRom);
        }
        let required = self.board.ram_bytes();
        ram.get_mut(..required)
            .ok_or(Error::RamCapacity)?
            .copy_from_slice(&self.ram[..required]);
        Ok(MachineState {
            board: self.board,
            rom,
            ram,
            fabric: self.fabric,
            dirty: self.dirty,
            engine: self.engine.clone(),
        })
    }
}
