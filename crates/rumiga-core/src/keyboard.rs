//! External A500 keyboard line source. Hardware Reference Manual, Appendix G,
//! Keyboard Communications, Out-of-Sync Condition and Power-Up Sequence.
//! The wire time is independent of CPU dispatches and horizontal sync.
const PAL_HZ: u64 = 3_546_895 * rumiga_signals::CCK;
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

impl Keyboard {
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

    fn acknowledged(&mut self) {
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
        self.wait = 0;
    }

    // One third of a nominal bit period is 20 microseconds. Carry the
    // sub-tick fraction rather than rounding every pulse independently.
    const fn delay(&mut self) {
        self.fraction += PAL_HZ;
        self.wait = self.fraction / 50_000;
        self.fraction %= 50_000;
    }

    fn start(&mut self) {
        let code = match self.packet {
            Packet::Sync => 0xff,
            Packet::Begin => 0xfd,
            Packet::End => 0xfe,
            Packet::Lost => 0xf9,
            Packet::Key => self.queue[self.head],
        };
        self.data = !code.rotate_left(1);
        // Power-on and resynchronization clock one logical one per attempt.
        self.bits = if self.packet == Packet::Sync { 1 } else { 8 };
        self.phase = Phase::Low;
        self.delay();
    }

    /// Return the SP level only at a rising CNT edge.
    pub(crate) fn tick(&mut self, host_low: bool) -> Option<bool> {
        if host_low {
            self.ack = self.ack.saturating_add(1);
            return None;
        }
        if self.ack != 0 {
            if self.ack >= ACK_MIN && self.phase == Phase::Waiting {
                self.acknowledged();
            }
            self.ack = 0;
        }
        if self.wait != 0 {
            self.wait -= 1;
            if self.wait != 0 {
                return None;
            }
        }
        match self.phase {
            Phase::Start => self.start(),
            Phase::Idle => {}
            Phase::Low => {
                self.phase = Phase::Rise;
                self.delay();
            }
            Phase::Rise => {
                self.bits -= 1;
                if self.bits == 0 {
                    self.phase = Phase::Waiting;
                    self.wait = TIMEOUT;
                } else {
                    self.phase = Phase::Release;
                    self.delay();
                }
                return Some(self.data & 0x80 != 0);
            }
            Phase::Release => {
                self.data <<= 1;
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
                return Some(false);
            }
        }
        None
    }
}
#[cfg(test)]
mod tests {
    use super::{ACK_MIN, Keyboard, TIMEOUT};

    fn next(k: &mut Keyboard) -> bool {
        (0..20_000).find_map(|_| k.tick(false)).expect("CNT edge")
    }

    fn acknowledge(k: &mut Keyboard) {
        for _ in 0..ACK_MIN {
            assert_eq!(k.tick(true), None);
        }
        assert_eq!(k.tick(false), None);
    }

    fn byte(k: &mut Keyboard) -> u8 {
        (0..8).fold(0, |v, _| v << 1 | u8::from(next(k)))
    }

    #[test]
    fn cold_start_requires_eight_slow_edges_before_sdr_interrupt() {
        let mut k = Keyboard::default();
        let mut cia = rumiga_cia::Cia::default();
        // Appendix G. 40 us to the first rising edge. No MCU self-test delay.
        let first = 1 + 2 * super::PAL_HZ / 50_000;
        for tick in 1..=first + 7 * TIMEOUT {
            if let Some(level) = k.tick(false) {
                assert!(!level);
                assert!(tick >= first && (tick - first).is_multiple_of(TIMEOUT));
                cia.cnt_rise(level);
                if tick < first + 7 * TIMEOUT {
                    assert_eq!(cia.peek(13), Some(0));
                }
            }
        }
        assert_eq!(cia.read(12), Some(0));
        assert_eq!(cia.read(13), Some(8));
    }

    #[test]
    fn slow_start_then_lost_sync_and_retransmit() {
        let mut k = Keyboard::default();
        assert!(!next(&mut k));
        for _ in 1..TIMEOUT {
            assert_eq!(k.tick(false), None);
        }
        assert_eq!(k.tick(false), Some(false));
        // A brief glitch is not a handshake.
        k.tick(true);
        assert!((0..20000).all(|_| k.tick(false).is_none()));
        acknowledge(&mut k);
        assert_eq!(byte(&mut k), 4);
        acknowledge(&mut k);
        assert_eq!(byte(&mut k), 2);
        acknowledge(&mut k);
        k.enqueue(0x20);
        k.enqueue(0xa0);
        assert_eq!(byte(&mut k), 0xbf);
        for _ in 1..TIMEOUT {
            assert_eq!(k.tick(false), None);
        }
        assert_eq!(k.tick(false), Some(false));
        acknowledge(&mut k);
        assert_eq!(byte(&mut k), 0x0c);
        acknowledge(&mut k);
        assert_eq!(byte(&mut k), 0xbf);
        acknowledge(&mut k);
        assert_eq!(byte(&mut k), 0xbe);
        acknowledge(&mut k);
        assert!((0..20000).all(|_| k.tick(false).is_none()));
    }
}
