use crate::{Error, MachineConfig, Medium, ValidatedBoard, fabric::Fabric};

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
            disk: None,
            engine: None,
        }))
    }

    /// Compare against a line-polled keyboard (`WinUAE` mode 0).
    /// The default keyboard clocks independent CNT and SP signals.
    #[must_use]
    pub const fn with_polled_keyboard(mut self) -> Self {
        self.0.fabric.io.keyboard.enable_polling();
        self
    }

    /// Opt in to the buffered DD reader used by the `WinUAE` PAL bench.
    /// The seed is a cold input, independent of the disk insertion angle.
    /// The default reader clocks physical cells from the motor edge.
    #[must_use]
    pub const fn with_buffered_dd(mut self, seed: u32) -> Self {
        self.0.fabric.io.buffered = Some(crate::buffered::Clock::new(seed));
        self
    }

    /// Optional cold insertion angle, in raw cells after the index.
    /// No running-machine or restore path can reposition the drive.
    ///
    /// # Errors
    /// An empty drive or a position beyond the track leaves the board intact.
    pub fn set_disk_cell(&mut self, cell: usize) -> Result<(), Error> {
        if self.0.disk.is_none() {
            return Err(Error::DriveEmpty);
        }
        self.0.fabric.io.drive = crate::Drive::at_cell(cell).ok_or(Error::DiskPosition)?;
        Ok(())
    }

    #[must_use]
    pub const fn with_disk(mut self, disk: Medium<'a>) -> Self {
        self.0.disk = Some(disk);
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
    pub(crate) disk: Option<Medium<'a>>,
}

impl<'a> MachineState<'a> {
    #[must_use]
    pub const fn board(&self) -> ValidatedBoard {
        self.board
    }

    #[must_use]
    pub const fn medium(&self) -> Option<&Medium<'a>> {
        if self.fabric.removed {
            None
        } else {
            self.disk.as_ref()
        }
    }
    #[must_use]
    pub const fn ejected(&self) -> Option<&Medium<'a>> {
        if self.fabric.removed {
            self.disk.as_ref()
        } else {
            None
        }
    }
    #[must_use]
    pub fn dirty_medium(&self) -> Option<&[u16]> {
        self.disk.as_ref().filter(|d| d.dirty()).map(Medium::words)
    }
    #[must_use]
    pub fn chip_word(&self, address: usize) -> Option<u16> {
        rumiga_memory::sample(&self.ram[..self.board.chip_bytes()], address)
    }

    /// Duplicate the continuation into independent RAM. Immutable media can be shared.
    ///
    /// # Errors
    /// ROM bytes must match exactly and the destination must fit the board.
    pub fn copy_into<'b>(&self, rom: &'b [u8], ram: &'b mut [u8]) -> Result<MachineState<'b>, Error>
    where
        'a: 'b,
    {
        self.copy_with_disk(rom, ram, None)
    }
    /// Copy the writable surface into independent caller-provided storage.
    /// # Errors
    /// All capacity and ROM checks precede either copy.
    pub fn copy_with_disk<'b>(
        &self,
        rom: &'b [u8],
        ram: &'b mut [u8],
        storage: Option<&'b mut [u16]>,
    ) -> Result<MachineState<'b>, Error>
    where
        'a: 'b,
    {
        if self.rom != rom {
            return Err(Error::WrongRom);
        }
        let required = self.board.ram_bytes();
        ram.get_mut(..required).ok_or(Error::RamCapacity)?;
        let disk = self
            .disk
            .as_ref()
            .map(|d| d.duplicate(storage).ok_or(Error::DiskCapacity))
            .transpose()?;
        ram[..required].copy_from_slice(&self.ram[..required]);
        Ok(MachineState {
            board: self.board,
            rom,
            ram,
            fabric: self.fabric,
            disk,
            engine: self.engine.clone(),
        })
    }
}
