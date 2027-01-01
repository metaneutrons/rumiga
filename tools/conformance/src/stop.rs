//! Lossless PAL 68000 STOP polling runs for the host recorder.
use rumiga_core::probe::Step;
use std::io::{self, Write};

#[derive(PartialEq, Eq)]
struct Sample {
    pc: u32,
    sr: u16,
    ie: u16,
    ir: u16,
    d0: u32,
    d1: u32,
    sp: u32,
}

struct Run {
    first: u64,
    count: u64,
    sample: Sample,
}

/// Only adjacent identical samples at four-clock intervals share a row.
#[derive(Default)]
pub struct Polls {
    run: Option<Run>,
    pub total: u64,
}

impl Polls {
    /// Keep the address of the dispatched STOP. The CPU's internal PC
    /// already points past the immediate while the clock is idle.
    /// # Errors
    /// Propagates trace write failures.
    pub fn record(
        &mut self,
        out: &mut impl Write,
        pc: u32,
        step: &Step,
        (ie, ir): (u16, u16),
    ) -> io::Result<()> {
        let sample = Sample {
            pc,
            sr: step.sr,
            ie,
            ir,
            d0: step.d0,
            d1: step.d1,
            sp: step.sp,
        };
        self.total += 1;
        if let Some(run) = &mut self.run
            && run.sample == sample
            && step.end.0 - run.first == run.count * 16
        {
            run.count += 1;
            return Ok(());
        }
        self.flush(out)?;
        self.run = Some(Run {
            first: step.end.0,
            count: 1,
            sample,
        });
        Ok(())
    }

    /// # Errors
    /// Propagates trace write failures.
    pub fn flush(&mut self, out: &mut impl Write) -> io::Result<()> {
        if let Some(run) = self.run.take() {
            let s = run.sample;
            writeln!(
                out,
                "{} poll {} {:x} {:x} {:x} {:x} {:x} {:x} {:x}",
                run.first, run.count, s.pc, s.sr, s.ie, s.ir, s.d0, s.d1, s.sp
            )?;
        }
        Ok(())
    }
}
