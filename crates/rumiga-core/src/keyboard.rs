//! External A500 keyboard line source. Hardware Reference Manual, Appendix G,
//! Keyboard Communications, Out-of-Sync Condition and Power-Up Sequence.
//! The wire time is independent of CPU dispatches and horizontal sync.
use rumiga_cia::SerialPins;

const PAL_HZ: u64 = 3_546_895 * rumiga_signals::CCK;
const THIRD: u64 = PAL_HZ / 50_000;
const ACK_MIN: u64 = PAL_HZ.div_ceil(1_000_000);
const TIMEOUT: u64 = (143 * PAL_HZ).div_ceil(1000);
const CAPACITY: usize = 16;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Start,
    Low,
    Rise,
    Release,
    Waiting,
    Idle,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Packet {
    #[default]
    Sync,
    Begin,
    End,
    Key,
    Lost,
}

#[derive(Clone, Copy, Default)]
pub struct Keyboard {
    pins: SerialPins,
    poll: Option<Poll>,
    phase: Phase,
    packet: Packet,
    retry: Option<Packet>,
    wait: u64,
    fraction: u64,
    ack: u64,
    data: u8,
    bits: u8,
    queue: [u8; CAPACITY],
    head: usize,
    used: usize,
}

// WinUAE 877cde8b cia.cpp check_keyboard, CIA_hsync_posthandler,
// keyboard_handshake_write and CIA_vsync_prehandler (PAL short fields).
#[derive(Clone, Copy)]
struct Poll {
    divider: u8,
    fields_left: u8,
}

const RETRY_FIELDS: u8 = 8 * 8;

impl Keyboard {
    pub(crate) const fn enable_polling(&mut self) {
        self.poll = Some(Poll {
            divider: 0,
            fields_left: 0,
        });
    }

    pub(crate) const fn polled(&self) -> bool {
        self.poll.is_some()
    }

    pub(crate) const fn handshake_end(&mut self) {
        if let Some(poll) = &mut self.poll {
            poll.fields_left = 0;
        }
    }

    pub(crate) fn service(&mut self, wrap: bool) -> Option<u8> {
        let poll = self.poll.as_mut()?;
        poll.divider = (poll.divider + 1) & 15;
        if wrap && poll.fields_left != 0 {
            poll.fields_left -= 1;
            if poll.fields_left == 0 {
                poll.fields_left = RETRY_FIELDS;
                return Some(0);
            }
        }
        if poll.divider != 0 || poll.fields_left != 0 || self.phase == Phase::Idle {
            return None;
        }
        poll.fields_left = RETRY_FIELDS;
        let byte = self.encoded();
        self.advance_packet();
        Some(byte)
    }

    pub(crate) const fn full(&self) -> bool {
        self.used == CAPACITY
    }

    pub(crate) fn enqueue(&mut self, code: u8) {
        debug_assert!(!self.full());
        self.queue[(self.head + self.used) % CAPACITY] = code;
        self.used += 1;
        if self.phase == Phase::Idle {
            self.phase = Phase::Start;
        }
    }

    fn advance_packet(&mut self) {
        self.packet = match self.packet {
            Packet::Sync if self.retry.is_some() => Packet::Lost,
            Packet::Sync => Packet::Begin,
            Packet::Begin => Packet::End,
            Packet::End => Packet::Key,
            Packet::Lost => self.retry.take().expect("lost byte"),
            Packet::Key => {
                self.head = (self.head + 1) % CAPACITY;
                self.used -= 1;
                Packet::Key
            }
        };
        self.phase = if self.packet == Packet::Key && self.used == 0 {
            Phase::Idle
        } else {
            Phase::Start
        };
        self.pins = SerialPins::default();
        self.wait = 0;
    }

    // One third of a nominal bit period is 20 microseconds. Carry the
    // sub-tick fraction rather than rounding every pulse independently.
    const fn delay(&mut self) {
        self.fraction += PAL_HZ;
        self.wait = self.fraction / 50_000;
        self.fraction %= 50_000;
    }

    const fn encoded(&self) -> u8 {
        let code = match self.packet {
            Packet::Sync => 0xff,
            Packet::Begin => 0xfd,
            Packet::End => 0xfe,
            Packet::Lost => 0xf9,
            Packet::Key => self.queue[self.head],
        };
        !code.rotate_left(1)
    }

    fn start(&mut self) {
        self.data = self.encoded();
        self.pins.sp = self.data & 0x80 != 0;
        // Power-on and resynchronization clock one logical one per attempt.
        self.bits = if self.packet == Packet::Sync { 1 } else { 8 };
        self.phase = Phase::Low;
        self.delay();
    }

    /// Keyboard contribution to the two pulled-up lines.
    pub(crate) fn tick(&mut self, host_low: bool) -> SerialPins {
        if host_low {
            self.ack = self.ack.saturating_add(1);
            return self.pins;
        }
        if self.ack != 0 {
            if self.ack >= ACK_MIN && self.phase == Phase::Waiting {
                self.advance_packet();
            }
            self.ack = 0;
        }
        if self.wait != 0 {
            self.wait -= 1;
            if self.phase == Phase::Waiting {
                // Release SP after the hold interval. Set up one sync bit
                // before timeout, keeping the rising-to-rising period fixed.
                if self.wait == TIMEOUT - THIRD {
                    self.pins.sp = true;
                } else if self.wait == 2 * THIRD {
                    self.pins.sp = false;
                } else if self.wait == THIRD {
                    self.pins.cnt = false;
                }
            }
            if self.wait != 0 {
                return self.pins;
            }
        }
        match self.phase {
            Phase::Start => self.start(),
            Phase::Idle => {}
            Phase::Low => {
                self.pins.cnt = false;
                self.phase = Phase::Rise;
                self.delay();
            }
            Phase::Rise => {
                self.pins.cnt = true;
                self.bits -= 1;
                if self.bits == 0 {
                    self.phase = Phase::Waiting;
                    self.wait = TIMEOUT;
                } else {
                    self.phase = Phase::Release;
                    self.delay();
                }
            }
            Phase::Release => {
                self.data <<= 1;
                self.pins.sp = self.data & 0x80 != 0;
                self.phase = Phase::Low;
                self.delay();
            }
            Phase::Waiting => {
                if !matches!(self.packet, Packet::Sync | Packet::Lost) {
                    self.retry = Some(self.packet);
                }
                // One sync edge per timeout, measured from the preceding edge.
                self.packet = Packet::Sync;
                self.wait = TIMEOUT;
                self.pins.cnt = true;
            }
        }
        self.pins
    }
}
#[cfg(test)]
mod tests {
    use super::{ACK_MIN, Keyboard, TIMEOUT};

    // PAL 877cde8b, cia_keyreq and CIA_vsync_prehandler. The reset
    // byte repeats at the 64th wrap, not on the next keyboard poll.
    #[test]
    fn polled_timeout_is_counted_in_wraps() {
        let mut k = Keyboard::default();
        k.enable_polling();
        for _ in 1..16 {
            assert_eq!(k.service(false), None);
        }
        assert_eq!(k.service(false), Some(0));
        for _ in 1..64 {
            assert_eq!(k.service(true), None);
        }
        assert_eq!(k.service(true), Some(0));
        for _ in 0..16 {
            assert_eq!(k.service(false), None);
        }
        k.handshake_end();
        for _ in 1..16 {
            assert_eq!(k.service(false), None);
        }
        assert_eq!(k.service(false), Some(4));
    }

    fn rise(k: &mut Keyboard, ack: bool) -> Option<bool> {
        let before = k.pins;
        let pins = k.tick(ack);
        (!before.cnt && pins.cnt).then_some(pins.sp)
    }

    fn next(k: &mut Keyboard) -> bool {
        (0..20_000).find_map(|_| rise(k, false)).expect("CNT edge")
    }

    fn acknowledge(k: &mut Keyboard) {
        for _ in 0..ACK_MIN {
            assert_eq!(rise(k, true), None);
        }
        assert_eq!(rise(k, false), None);
    }

    fn byte(k: &mut Keyboard) -> u8 {
        (0..8).fold(0, |v, _| v << 1 | u8::from(next(k)))
    }

    #[test]
    fn cold_start_requires_eight_slow_edges_before_sdr_interrupt() {
        use rumiga_signals::EPhase::{Data, Sync};
        let mut k = Keyboard::default();
        let mut cia = rumiga_cia::Cia::default();
        // Appendix G. 40 us to the first rising edge. No MCU self-test delay.
        let first = 1 + 2 * super::PAL_HZ / 50_000;
        for tick in 1..=first + 7 * TIMEOUT {
            let before = k.pins;
            let pins = k.tick(false);
            cia.serial_input(pins);
            if !before.cnt && pins.cnt {
                assert!(!pins.sp);
                assert!(tick >= first && (tick - first).is_multiple_of(TIMEOUT));
                if tick < first + 7 * TIMEOUT {
                    assert_eq!(cia.peek(13), Some(0));
                }
            }
        }
        assert_eq!(cia.peek(13), Some(0));
        for phase in [Data, Data, Sync, Data, Data] {
            cia.tick(phase);
        }
        assert_eq!(cia.read(12), Some(0));
        assert_eq!(cia.read(13), Some(8));
    }

    #[test]
    fn slow_start_then_lost_sync_and_retransmit() {
        let mut k = Keyboard::default();
        assert!(!next(&mut k));
        for _ in 1..TIMEOUT {
            assert_eq!(rise(&mut k, false), None);
        }
        assert_eq!(rise(&mut k, false), Some(false));
        // A brief glitch is not a handshake.
        rise(&mut k, true);
        assert!((0..20000).all(|_| rise(&mut k, false).is_none()));
        acknowledge(&mut k);
        assert_eq!(byte(&mut k), 4);
        acknowledge(&mut k);
        assert_eq!(byte(&mut k), 2);
        acknowledge(&mut k);
        k.enqueue(0x20);
        k.enqueue(0xa0);
        assert_eq!(byte(&mut k), 0xbf);
        for _ in 1..TIMEOUT {
            assert_eq!(rise(&mut k, false), None);
        }
        assert_eq!(rise(&mut k, false), Some(false));
        acknowledge(&mut k);
        assert_eq!(byte(&mut k), 0x0c);
        acknowledge(&mut k);
        assert_eq!(byte(&mut k), 0xbf);
        acknowledge(&mut k);
        assert_eq!(byte(&mut k), 0xbe);
        acknowledge(&mut k);
        assert!((0..20000).all(|_| rise(&mut k, false).is_none()));
    }
}
