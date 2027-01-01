#[test]
fn allocator_counter_detects_a_host_allocation() {
    let count = rumiga_conformance::allocations(|| {
        core::hint::black_box(alloc_probe());
    });
    assert!(count > 0);
}

#[inline(never)]
fn alloc_probe() -> Vec<u8> {
    vec![0; 128]
}

use rumiga_core::{A500, Error, Input, KIB, Lanes, MachineController, Prepared, Reply, Tick};

#[test]
fn preparation_checks_capacity_before_clearing_exactly_one_population() {
    let rom = vec![0; 256 * KIB];
    for config in A500 {
        let bytes = config.resolve().unwrap().ram_bytes();
        let mut ram = vec![0xa5; bytes + 1];
        assert!(matches!(
            Prepared::new(config, &rom, &mut ram[..bytes - 1]),
            Err(Error::RamCapacity)
        ));
        assert!(ram.iter().all(|&b| b == 0xa5));
        Prepared::new(config, &rom, &mut ram).unwrap();
        assert_eq!(ram[bytes], 0xa5);
        assert!(ram[..bytes].iter().all(|&b| b == 0));
    }
}

#[test]
fn no_allocations_in_steady_execution_or_state_transfer() {
    let rom = vec![0; 256 * KIB];
    for config in A500 {
        let bytes = config.resolve().unwrap().ram_bytes();
        let mut ram = vec![0; bytes];
        let mut scratch = vec![0; bytes];
        let mut board = MachineController::default();
        let id = board
            .start(Prepared::new(config, &rom, &mut ram).unwrap())
            .unwrap();
        let count = rumiga_conformance::allocations(|| {
            board.schedule(id, Tick(1), Input::Overlay(false)).unwrap();
            board.run_for(1).unwrap();
            for i in 1..=4096_u16 {
                let t = 2 * u64::from(i);
                let addr = 2 * u32::from(i);
                board
                    .schedule(id, Tick(t), Input::Write(addr, Lanes::Both, i))
                    .unwrap();
                board.run_for(1).unwrap();
                board.schedule(id, Tick(t + 1), Input::Read(addr)).unwrap();
                assert_eq!(
                    board.run_for(1).unwrap().observation,
                    Some((Tick(t + 1), Reply::Data(i)))
                );
            }
            board.suspend().unwrap();
            let saved = board
                .capture()
                .unwrap()
                .copy_into(&rom, &mut scratch)
                .unwrap();
            let _activation = board.change(id).unwrap().restore(saved);
            board.resume().unwrap();
            assert_eq!(board.run_for(40).unwrap().e_edges, 1);
        });
        assert_eq!(count, 0);
    }
}

#[test]
fn two_buffers_support_repeated_cold_reconfiguration() {
    let rom = vec![0; 256 * KIB];
    let mut first = vec![0; 1024 * KIB];
    let mut second = vec![0; 1024 * KIB];
    let mut c = MachineController::default();
    let mut id = c
        .start(Prepared::new(A500[0], &rom, &mut first).unwrap())
        .unwrap();
    let mut spare = second.as_mut_slice();
    for index in 1..=16 {
        let board = Prepared::new(A500[index % 2], &rom, spare).unwrap();
        let change = c.change(id).unwrap().activate(board);
        id = change.generation;
        spare = change.retired_ram.unwrap();
        assert_eq!(spare.len(), 1024 * KIB);
        c.schedule(id, Tick(1), Input::Read(0xc0_0000)).unwrap();
        let expected = if index % 2 == 1 {
            Reply::Data(0)
        } else {
            Reply::NoSelect
        };
        assert_eq!(c.run_for(1).unwrap().observation, Some((Tick(1), expected)));
    }
}

#[test]
fn interpreter_steps_and_trace_drain_do_not_allocate() {
    use rumiga_core::probe::{Model, Probe, Trace};
    let image = rumiga_conformance::rom(0xfc_0008, &"4e71 ".repeat(1028));
    for model in [Model::M68000, Model::Ec020 { cache: true }] {
        let mut ram = vec![0; 512 * KIB];
        let mut c = MachineController::default();
        let id = c
            .start(Prepared::new(A500[0], &image, &mut ram).unwrap())
            .unwrap();
        let mut trace = Trace::default();
        c.connect(id, Probe::new(model, 0), &mut trace).unwrap();
        let count = rumiga_conformance::allocations(|| {
            for _ in 0..1024 {
                c.step_cpu(&mut trace).unwrap();
                trace.clear();
            }
        });
        assert_eq!(count, 0);
    }
}
