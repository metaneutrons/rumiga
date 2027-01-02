//! A500 wiring. Input latches remain private to their respective chips.
use crate::{Lanes, Reply, Tick};
use rumiga_cia::{Cia, SerialPins};
use rumiga_paula::Paula;
use rumiga_signals::EPhase;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PinsView {
    pub terminal: [u8; 2],
    pub irq: [bool; 2],
    pub intena: u16,
    pub intreq: u16,
    pub ipl: u8,
    pub disk: crate::DiskView,
    pub copper_address: Option<u32>,
    pub copper: Option<rumiga_agnus::CopperBeat>,
    pub blitter: Option<rumiga_agnus::BlitBeat>,
    pub sprites: rumiga_agnus::SpriteBus,
    pub bitplanes: rumiga_agnus::BitplaneBus,
    pub blit_status: u16,
    pub disk_word: Option<u16>,
    pub audio: rumiga_agnus::AudioBus,
    pub levels: [crate::AudioLevel; rumiga_paula::AUDIO_CHANNELS],
}

/// Side-effect-free observation independent of the CPU bus change buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SerialView {
    pub pins: SerialPins,
    pub sdr: u8,
    pub icr: u8,
}

// Four CPU clocks for the 68000 input pipeline. A STOP poll sees the
// sample at the beginning of its preceding four-clock idle interval.
const SETUP: usize = 16;
const STOP: usize = 2 * SETUP;
#[derive(Clone, Copy, Default)]
pub struct Io {
    cia: [Cia; 2],
    pub(crate) ports: crate::ports::Ports,
    pub(crate) keyboard: crate::keyboard::Keyboard,
    held_service: Option<u16>,
    pub(crate) raster: rumiga_agnus::Raster,
    pub(crate) denise: rumiga_denise::Denise,
    pub(crate) sprites: rumiga_agnus::Sprites,
    pub(crate) bitplanes: rumiga_agnus::Bitplanes,
    pub(crate) blitter: rumiga_agnus::Blitter,
    pub(crate) cpu_wait: u8,
    pub(crate) copper: rumiga_agnus::Copper,
    pub(crate) control: rumiga_agnus::DmaControl,
    pub(crate) paula: Paula,
    pub(crate) drive: crate::Drive,
    pub(crate) buffered: Option<crate::buffered::Clock>,
    pub(crate) dma: rumiga_agnus::DiskDma,
    pub(crate) audio: rumiga_agnus::AudioDma,
    // Last levels delivered to the host output.
    pub(crate) heard: [crate::AudioLevel; rumiga_paula::AUDIO_CHANNELS],
    // Last transfer on the shared 16-bit bus. ROM prefetches are local.
    pub(crate) chip_latch: u16,
    history: [u8; STOP],
    next: usize,
}

impl Io {
    pub(crate) fn cia_serial(&self) -> [SerialView; 2] {
        self.cia.each_ref().map(|chip| SerialView {
            pins: chip.serial_pins(),
            sdr: chip.sdr(),
            icr: chip.icr(),
        })
    }

    pub(crate) const fn cpu_slot(&self, now: Tick) -> bool {
        use rumiga_agnus::Pal;
        self.raster.held()
            || Pal::available(
                Pal::from_reset(self.raster.phase(now)),
                self.copper.bus().is_some(),
                self.dma.occupied()
                    || self.audio.view().fetch.is_some()
                    || self.sprites.view().fetch.is_some()
                    || self.bitplanes.view().fetch.is_some(),
            ) && self.blitter.bus().is_none()
    }

    pub(crate) fn pins(&self) -> PinsView {
        PinsView {
            terminal: [self.cia[0].terminal(), self.cia[1].terminal()],
            irq: [self.cia[0].irq(), self.cia[1].irq()],
            intena: self.paula.enabled(),
            intreq: self.paula.requests(),
            ipl: self.paula.level(),
            disk: self.disk_view(),
            copper_address: self.copper.address(),
            copper: self.copper.bus(),
            sprites: self.sprites.view(),
            bitplanes: self.bitplanes.view(),
            blitter: self.blitter.bus(),
            blit_status: self.blitter.status(),
            disk_word: self.paula.front(),
            audio: self.audio.view(),
            levels: self.paula.audio_levels(),
        }
    }
    const fn resolve(&mut self) {
        self.paula.external(self.cia[0].irq(), self.cia[1].irq());
    }

    // WinUAE 877cde8b custom.cpp fakehsync_handler keeps disk and
    // keyboard service running while the beam is stopped. This never
    // generates a hardware sync edge, field wrap or DMA grant.
    const fn service_due(&mut self, phase: Tick) -> bool {
        if !self.raster.held() {
            self.held_service = None;
            return rumiga_agnus::Raster::line_start(phase);
        }
        let period = rumiga_agnus::PAL_LINE_TICKS;
        let Some(left) = self.held_service else {
            self.held_service = Some(period);
            return false;
        };
        let due = left == 1;
        self.held_service = Some(if due { period } else { left - 1 });
        due
    }

    pub(crate) fn tick(&mut self, at: Tick) -> bool {
        self.history[self.next] = self.paula.level();
        self.next = (self.next + 1) % STOP;
        self.paula.tick();
        if at.0.is_multiple_of(rumiga_signals::CCK) {
            self.paula.audio_clock();
        }
        if at.0.is_multiple_of(rumiga_signals::CCK)
            && let Some(signal) = self.raster.clock(at)
        {
            self.paula.strobe(signal);
            self.pot_sample(true);
        }
        let phase = self.raster.phase(at);
        let service = self.service_due(phase);
        if self.keyboard.polled() {
            if service && let Some(data) = self.keyboard.service(self.raster.field_start(phase)) {
                self.cia[0].receive_serial_byte(data);
            }
        } else {
            let pins = self.keyboard.tick(self.cia[0].drives_sp_low());
            self.cia[0].serial_input(pins);
        }
        let edge = EPhase::at(at);
        for chip in &mut self.cia {
            chip.tick(edge);
        }
        if edge == EPhase::Data {
            self.peripheral_lines();
        }
        // Start new transfers after advancing the existing CIA pipelines.
        // A busy receiver ignores the extra edge.
        if let Some(edge) = self.raster.sync_end(at) {
            self.sync(edge == rumiga_agnus::SyncEnd::Vertical, at);
        }
        self.resolve();
        service
    }

    // The A500 board ties CIA-B PA0 to SP and PA1 to CNT. Port writes and
    // the shift register drive both nodes. SP settles before CNT clocks it.
    const fn peripheral_lines(&mut self) {
        let chip = &mut self.cia[1];
        let drive = chip.serial_drive();
        chip.input_a(0xfc | drive.sp as u8 | ((drive.cnt as u8) << 1));
        let lines = chip.drive_a();
        chip.serial_input(SerialPins {
            sp: lines & 1 != 0,
            cnt: lines & 2 != 0,
        });
    }

    pub(crate) const fn level(&self, stopped: bool) -> u8 {
        let index = if stopped {
            self.next
        } else {
            (self.next + SETUP) % STOP
        };
        self.history[index]
    }

    pub(crate) fn sync(&mut self, vertical: bool, now: Tick) -> Reply {
        Self::accepted(self.cia[usize::from(!vertical)].tod_pulse(now))
    }
    pub(crate) fn receive(&mut self, value: u16) -> Reply {
        Self::accepted(self.dma.direction().is_none() && self.paula.offer_word(value))
    }
    const fn accepted(ok: bool) -> Reply {
        if ok { Reply::Applied } else { Reply::Busy }
    }
    pub(crate) fn take_word(&mut self) -> Reply {
        if self.dma.direction().is_some() {
            return Reply::Busy;
        }
        self.paula.take_word().map_or(Reply::Busy, Reply::Data)
    }

    pub(crate) const fn index(&mut self) {
        self.cia[1].flag();
        self.resolve();
    }
    pub(crate) const fn status(&mut self, pins: u8) {
        self.cia[0].input_a(self.ports.pra(pins));
    }
    pub(crate) const fn drive_lines(&self) -> u8 {
        self.cia[1].port_b()
    }
    pub(crate) const fn overlay(&self) -> bool {
        self.cia[0].port_a() & 1 != 0
    }

    pub(crate) fn cia(&mut self, b: bool, reg: u8, lanes: Lanes, write: Option<u16>) -> Reply {
        let lane = if b { Lanes::Upper } else { Lanes::Lower };
        if lanes != Lanes::Both && lanes != lane {
            return Reply::NoSelect;
        }
        if !b && reg == 0 && write.is_none() {
            self.pot_sample(false);
        }
        let chip = &mut self.cia[usize::from(b)];
        let index = usize::from(!b);
        let reply = match write {
            Some(value) => {
                let was_output = chip.serial_output();
                if chip.write(reg, value.to_be_bytes()[index]) {
                    if !b && was_output && !chip.serial_output() {
                        self.keyboard.handshake_end();
                    }
                    Reply::Applied
                } else {
                    Reply::NoSelect
                }
            }
            None => chip.read(reg).map_or(Reply::NoSelect, |v| {
                let mut bytes = [0; 2];
                bytes[index] = v;
                Reply::Data(u16::from_be_bytes(bytes))
            }),
        };
        if b && write.is_some() {
            self.peripheral_lines();
        }
        self.resolve();
        reply
    }

    pub(crate) fn select_driven(&self) -> bool {
        self.cia[1].peek(3).is_some_and(|mask| mask & 8 != 0)
    }

    pub(crate) fn custom(
        &mut self,
        reg: u16,
        lanes: Lanes,
        write: Option<u16>,
        medium: Option<&crate::Medium<'_>>,
    ) -> Reply {
        // OCS custom_wget_1 (WinUAE 877cde8b). A CPU read of a
        // write-only port drives a write with the prior chip bus word.
        // COPJMP has its own read path. Model idle readback here.
        let write_only_read = lanes == Lanes::Both
            && write.is_none()
            && reg >= 0x020
            && !matches!(reg, 0x088 | 0x08a);
        let value = if write_only_read {
            Some(self.chip_latch)
        } else {
            write
        };
        let reply = self.custom_strobe(reg, lanes, value, medium);
        if write_only_read && reply == Reply::Applied {
            Reply::Data(0xffff)
        } else {
            reply
        }
    }

    fn custom_strobe(
        &mut self,
        reg: u16,
        lanes: Lanes,
        write: Option<u16>,
        medium: Option<&crate::Medium<'_>>,
    ) -> Reply {
        if let (Lanes::Both, Some(value)) = (lanes, write) {
            // A single strobe reaches both chips even for shared registers.
            let beam = self.raster.write(reg, value);
            let display = self.denise.write(reg, value);
            let dma = self.bitplanes.write(reg, value);
            let sprite = self.sprites.write(&self.raster, reg, value);
            let audio = self.audio.write(reg, value);
            if beam || display || dma || sprite || audio || self.blitter.write(reg, value) {
                return Reply::Applied;
            }
        }
        match (reg, lanes, write) {
            (0x00a | 0x00c, Lanes::Both, None) => Reply::Data(self.denise.joydat(reg == 0x00c)),
            (0x012 | 0x014, Lanes::Both, None) => Reply::Data(self.paula.potdat(reg == 0x014)),
            (0x016, Lanes::Both, None) => {
                self.pot_sample(false);
                Reply::Data(self.paula.potgor())
            }
            (0x0a4..=0x0da, Lanes::Both, Some(value)) => self.audio_register(reg, value),
            (0x018, Lanes::Both, None) => Reply::Data(Paula::idle_serdatr()),
            (0x032, Lanes::Both, Some(value)) => {
                self.paula.serper(value);
                Reply::Applied
            }
            (0x034, Lanes::Both, Some(value)) => {
                self.paula.potgo(value);
                Reply::Applied
            }
            (0x00e, Lanes::Both, None) => Reply::Data(self.denise.read_collisions()),
            (0x002, Lanes::Both, None) => Reply::Data(self.control.value() | self.blitter.status()),
            (0x096, Lanes::Both, Some(command)) => {
                self.control.write(command);
                self.paula.dmacon(command);
                Reply::Applied
            }
            (0x02e | 0x080..=0x08a, Lanes::Both, Some(value)) => {
                self.copper.write(reg, value);
                Reply::Applied
            }
            (0x088 | 0x08a, Lanes::Both, None) => {
                self.copper.write(reg, self.chip_latch);
                Reply::Data(self.chip_latch)
            }
            (0x01c, Lanes::Both, None) => Reply::Data(self.paula.enabled()),
            (0x01e, Lanes::Both, None) => Reply::Data(self.paula.requests()),
            (0x09a, Lanes::Both, Some(command)) => {
                self.paula.intena(command);
                Reply::Applied
            }
            (0x09c, Lanes::Both, Some(command)) => {
                self.paula.intreq(command);
                Reply::Applied
            }
            (r, Lanes::Both, v) => self.disk_register(r, v, medium),
            _ => Reply::NoSelect,
        }
    }
}
