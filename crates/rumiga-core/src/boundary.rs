//! Scripted single-port responder. This fixture has no fixed raster or guest addresses.
use crate::{Error, Tick};
use rumiga_agnus::CCK;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Beat {
    DmaGrant,
    CpuGrant,
    Write(u16),
    Read(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Request,
    Dma(u16),
    Cpu,
    Done,
}

/// Complete cut of an exclusive one-word port, including the reserved FIFO word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Boundary {
    now: Tick,
    edge: Tick,
    line: u8,
    fifo: Option<u16>,
    ram: u16,
    stage: Stage,
}

impl Boundary {
    /// Both requesters become eligible at the first CCK after the initial cut.
    #[must_use]
    pub const fn new(now: Tick, edge: Tick, fifo: Option<u16>) -> Self {
        Self {
            now,
            edge,
            line: (now.0 >= edge.0) as u8,
            fifo,
            ram: 0,
            stage: Stage::Request,
        }
    }

    #[must_use]
    pub const fn line(self) -> u8 {
        self.line
    }

    pub const fn cancel_dma(&mut self) {
        self.fifo = None;
        if matches!(self.stage, Stage::Dma(_)) {
            self.stage = Stage::Request;
        }
    }

    /// Advance up to one CCK, including the end tick, without skipping a response.
    /// # Errors
    /// Backward or overlong intervals leave the port unchanged.
    pub fn advance(&mut self, end: Tick) -> Result<Option<Beat>, Error> {
        let Some(dt) = end.0.checked_sub(self.now.0).filter(|dt| *dt <= CCK) else {
            return Err(Error::Late);
        };
        let previous = self.now;
        self.now = end;
        self.line = u8::from(end >= self.edge);
        if dt == 0 || end.0 / CCK == previous.0 / CCK {
            return Ok(None);
        }
        let reply = match self.stage {
            Stage::Request => {
                if let Some(word) = self.fifo.take() {
                    self.stage = Stage::Dma(word);
                    Beat::DmaGrant
                } else {
                    self.stage = Stage::Cpu;
                    Beat::CpuGrant
                }
            }
            Stage::Dma(word) => {
                self.stage = Stage::Request;
                self.ram = word;
                Beat::Write(word)
            }
            Stage::Cpu => {
                self.stage = Stage::Done;
                Beat::Read(self.ram)
            }
            Stage::Done => return Ok(None),
        };
        Ok(Some(reply))
    }
}
