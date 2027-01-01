use rumiga_cpu::{Access, Cpu, Edge, Kind, Model, Pins, Width};
use rumiga_signals::Tick;
#[derive(Default)]
struct Fixture {
    time: u64,
    code: Vec<u16>,
    trace: Vec<(Tick, Edge)>,
    wait: u64,
}
impl Pins for Fixture {
    fn now(&self) -> Tick {
        Tick(self.time)
    }
    fn idle(&mut self, dt: u64) {
        self.time += dt;
    }
    fn observe(&mut self, e: Edge) {
        self.trace.push((self.now(), e));
    }
    fn level(&self) -> u8 {
        0
    }
    fn access(&mut self, a: Access) -> u32 {
        if a.kind == Kind::Vector {
            return if a.addr == 0 { 0x4000 } else { 8 };
        }
        if a.kind == Kind::Fetch {
            self.time += if a.width == Width::Word { 16 } else { 6 };
            let i = (a.addr as usize - 8) / 2;
            let word = |i: usize| u32::from(self.code.get(i).copied().unwrap_or(0x4e71));
            if a.width == Width::Long {
                return word(i) << 16 | word(i + 1);
            }
            return word(i);
        }
        self.time += 16 + self.wait;
        0
    }
}
#[test]
fn the_68000_distinguishes_prefetch_and_never_charges_a_wait_twice() {
    for wait in [0, 8] {
        let mut bus = Fixture {
            code: include_str!("../../../tools/conformance/roms/rmw.hex")
                .split_whitespace()
                .map(|x| u16::from_str_radix(x, 16).unwrap())
                .collect(),
            wait,
            ..Fixture::default()
        };
        let mut cpu = Cpu::reset(&mut bus, Model::M68000, 0x100);
        assert_eq!(bus.time, 32);
        bus.trace.clear();
        let step = cpu.step(&mut bus).unwrap();
        assert_eq!(step.nominal, 12);
        assert_eq!(bus.time, 80 + 2 * wait);
        let requests: Vec<_> = bus
            .trace
            .iter()
            .filter_map(|(t, e)| match e {
                Edge::Request(a) => Some((t.0, a.kind, a.addr)),
                _ => None,
            })
            .collect();
        assert_eq!(
            requests,
            [
                (32, Kind::Read, 0x100),
                (48 + wait, Kind::Fetch, 12),
                (64 + wait, Kind::Write, 0x100)
            ]
        );
    }
}
#[test]
fn unobserved_020_progress_cannot_silently_use_a_nominal_total() {
    let mut bus = Fixture {
        code: vec![0x7000],
        ..Fixture::default()
    };
    let mut cpu = Cpu::reset(&mut bus, Model::Ec020 { cache: false }, 0);
    assert!(cpu.step(&mut bus).is_err());
}

#[test]
fn warm_and_disabled_caches_have_different_external_traffic() {
    for cache in [false, true] {
        let mut bus = Fixture::default();
        let mut cpu = Cpu::reset(&mut bus, Model::Ec020 { cache }, 0);
        for _ in 0..8 {
            cpu.step(&mut bus).unwrap();
        }
        bus.trace.clear();
        // Direct the instruction input back to a previously filled region.
        cpu.refill(&mut bus, 14).unwrap();
        let start = bus.time;
        let ready = bus.trace.len() - 1;
        let steps = [0; 4].map(|_| cpu.step(&mut bus).unwrap().end.0 - start);
        let hits: Vec<_> = bus.trace[ready..]
            .iter()
            .filter_map(|(tick, e)| match e {
                Edge::CacheHit(address) => Some((tick.0 - start, *address)),
                _ => None,
            })
            .collect();
        let requests = bus.trace[ready..]
            .iter()
            .filter(|(_, e)| matches!(e, Edge::Request(_)))
            .count();
        if cache {
            assert_eq!(hits, [(4, 24), (12, 28)]);
            let mut observed = vec![String::from("warm")];
            for &(t, e) in &bus.trace[ready..] {
                let (kind, addr) = match e {
                    Edge::Ready(addr) => ("pc", addr),
                    Edge::CacheHit(addr) => ("hit", addr),
                    _ => continue,
                };
                observed.push(format!("{}:{kind}:{:x}", t.0 - start, addr + 0xf8_0000));
            }
            let window = include_str!("../../../tools/conformance/references/windows.txt")
                .lines()
                .find(|line| line.starts_with("warm "))
                .unwrap();
            assert_eq!(observed.join(" "), window);
            assert_eq!(steps, [4, 8, 12, 16]);
            assert_eq!(requests, 0);
        } else {
            assert_eq!(hits, []);
            assert_eq!(requests, 2);
        }
    }
}

#[test]
fn direct_mapped_cache_evicts_only_the_conflicting_line() {
    let mut bus = Fixture::default();
    let mut cpu = Cpu::reset(&mut bus, Model::Ec020 { cache: true }, 0);
    cpu.refill(&mut bus, 8 + 256).unwrap();
    bus.trace.clear();
    cpu.refill(&mut bus, 8).unwrap();
    assert_eq!(
        bus.trace
            .iter()
            .filter(|(_, e)| matches!(e, Edge::Request(_)))
            .count(),
        2
    );
    assert!(cpu.refill(&mut bus, 9).is_err());
}

#[test]
fn reset_and_split_data_on_an_uncontended_port() {
    for (addr, beats) in [(0x100, 1), (0x102, 2)] {
        let mut bus = Fixture {
            code: vec![0x2010],
            ..Fixture::default()
        };
        let mut cpu = Cpu::reset(&mut bus, Model::Ec020 { cache: false }, addr);
        assert_eq!(bus.time, 20);
        let reset: Vec<_> = bus
            .trace
            .iter()
            .filter_map(|(tick, e)| match e {
                Edge::Request(a) => Some((tick.0, a.kind, a.addr, a.width)),
                _ => None,
            })
            .collect();
        assert_eq!(
            reset,
            [
                (0, Kind::Vector, 0, Width::Long),
                (0, Kind::Vector, 4, Width::Long),
                (4, Kind::Fetch, 8, Width::Long),
                (14, Kind::Fetch, 12, Width::Long)
            ]
        );
        bus.trace.clear();
        let step = cpu.step(&mut bus).unwrap();
        assert_eq!(step.end, Tick(20 + 16 * beats + 6), "{:?}", bus.trace);
    }
}
