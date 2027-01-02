use super::*;

fn row(pc: u32, tick: u64, opcode: u32) -> CpuRow {
    let mut row = [0; 29];
    row[2] = pc;
    row[3] = opcode;
    row[4] = 0x2700;
    row[5] = u32::try_from(tick / 4).unwrap();
    row[28] = 0x4000;
    row
}

#[test]
fn windows_keep_cold_fetches_and_select_the_warm_entry() {
    let log =
        "M2 4 miss 8 0\nM2 16 pc 8 0\nM2 20 pc 8 64\nM2 40 pc 8 0\nM2 44 hit 10 64\nM2 48 pc a 0";
    assert_eq!(
        window(log, "cold", 8, 1).unwrap(),
        "cold 4:miss:8 16:pc:8 21:pc:8"
    );
    assert_eq!(
        window(log, "warm", 8, 1).unwrap(),
        "warm 0:pc:8 5:hit:10 8:pc:a"
    );
    assert_eq!(
        window("M2 4 pc 8 1", "cold", 8, 1).unwrap_err(),
        "Sub-tick observation"
    );
    assert!(window("M2 4 pc 8 0", "cold", 8, 1).is_err());
    assert!(window("M2 malformed", "cold", 8, 1).is_err());
}

#[test]
fn native_program_builders_cover_all_reference_cases() {
    let windows = window_cases().unwrap();
    assert_eq!(windows.len(), 12);
    assert_eq!(windows.first().unwrap().name, "rmw92");
    assert_eq!(windows.last().unwrap().name, "warm");
    assert_eq!(interrupt_programs().unwrap().len(), 6);
    let entries = entry_programs().unwrap();
    assert_eq!(entries.len(), 12);
    assert_eq!(intreq_cases().unwrap().len(), 4);
    let acknowledgements = ack_cases().unwrap();
    assert_eq!(acknowledgements.len(), 4);
    assert_eq!(acknowledgements[0].expected.len(), 2);
    assert_eq!(acknowledgements[1].expected.len(), 3);
    assert_eq!(acknowledgements[2].expected.len(), 2);
    assert_eq!(acknowledgements[3].expected.len(), 3);
}

#[test]
fn generated_rom_has_reset_vectors_program_and_autovectors() {
    let machine = super::super::native::Machine::a500();
    let bytes = image(&machine, &[0x4e71, 0x60fe], &AUTOVECTORS).unwrap();
    assert_eq!(u32::from_be_bytes(bytes[..4].try_into().unwrap()), 0x4000);
    assert_eq!(
        u32::from_be_bytes(bytes[4..8].try_into().unwrap()),
        0x00fc_0008
    );
    assert_eq!(&bytes[8..14], &[0x4e, 0x71, 0x60, 0xfe, 0x60, 0xfe]);
    assert_eq!(&bytes[bytes.len() - AUTOVECTORS.len()..], &AUTOVECTORS);
    let machine = super::super::native::Machine::a1200();
    let bytes = image(&machine, &[], &[]).unwrap();
    assert_eq!(
        u32::from_be_bytes(bytes[4..8].try_into().unwrap()),
        0x00f8_0008
    );
}

#[test]
fn stop_entry_checks_polls_endpoints_and_pin_events() {
    let case = EntryCase {
        name: "a3-12-masked".to_owned(),
        program: Vec::new(),
        pc: 0x00fc_0106,
        start: 10504,
        waits: 1,
        stack: 10776,
        handler: 10920,
    };
    let cpu = [
        row(case.pc - 6, 10504, 0x4e72),
        row(case.pc - 6, 10520, 0),
        row(case.pc, case.handler, 0x2200),
    ];
    let log = "POLL 0 0\nPOLL 1 1\nPOLL 2 0\nM3 10704 irq 8\nM3 10712 ext 8\nM3 10776 bus 3ffe";
    assert!(!check_entry(&case, &cpu, log).unwrap());
    let mut changed = cpu;
    changed[1][5] += 1;
    assert!(check_entry(&case, &changed, log).unwrap());
    assert!(check_entry(&case, &cpu, &log.replace("10712 ext 8", "10716 ext 8")).unwrap());
    assert!(check_entry(&case, &cpu, &log.replace("POLL 2 0", "POLL 3 0")).unwrap());
    assert!(check_entry(&case, &cpu, "M3 10704 irq 8").is_err());
}

#[test]
fn fs_entry_compares_only_observed_stop_and_handler_endpoints() {
    let case = EntryCase {
        name: "a3-12-open".to_owned(),
        program: Vec::new(),
        pc: 0x00fc_0106,
        start: 10504,
        waits: 1,
        stack: 10776,
        handler: 10920,
    };
    let cpu = [
        row(case.pc - 6, case.start, 0x4e72),
        row(case.pc, case.handler, 0x2200),
    ];
    assert!(!fs_entry(&case, &cpu));
    assert!(fs_entry(
        &case,
        &[row(case.pc - 6, case.start + 16, 0x4e72)]
    ));
}

#[test]
fn intreq_edges_and_readback_are_independent_checks() {
    let mut first = row(0x00fc_0008, 11008, 0x3039);
    let mut second = row(0x00fc_000e, 11024, 0x1239);
    let mut third = row(0x00fc_0014, 11384, 0x3039);
    let mut end = row(0x00fc_001a, 11400, 0x60fe);
    first[13] = 0;
    second[13] = 0x2008;
    third[13] = 0;
    end[13] = 0x2008;
    let cpu = [first, second, third, end];
    let log = "M3 10424 irq 8\nM3 10432 ext 8\nM3 10784 irq 2000\nM3 10792 ext 2000\nM3 11008 bus dff01e\nM3 11384 bus dff01e";
    assert!(!check_intreq(&cpu, log, 11384, 0x2008).unwrap());
    assert!(check_intreq(&cpu, &log.replace("10432", "10428"), 11384, 0x2008).unwrap());
    assert!(check_intreq(&cpu, log, 11384, 0).unwrap());
    assert!(check_intreq(&cpu, &log.replace("11384 bus", "11380 bus"), 11384, 0x2008).unwrap());
    assert!(check_intreq(&cpu, "M3 104 bus 0\n".to_owned().as_str(), 11384, 0x2008).is_err());
}

#[test]
fn handler_extraction_preserves_the_full_dispatch_and_event_stream() {
    let mut cpu: Vec<_> = (0..600)
        .map(|index| row(0x00fc_0008 + 2 * index, 32 + 16 * u64::from(index), 0x4e71))
        .collect();
    let mut terminal = row(0x00fc_0520, 10_000, 0x60fe);
    terminal[4] = 0x2204;
    cpu.push(terminal);
    let expected = vec![dispatch(&terminal), "10704 irq 8".to_owned()];
    let (observed, different) = extract(&cpu, "M3 10704 irq 8").unwrap();
    assert!(!different);
    assert_eq!(observed, expected);
    cpu[17][4] = 0x2708;
    let (_, different) = extract(&cpu, "").unwrap();
    assert!(different);
    assert!(extract(&cpu[..599], "").is_err());
}

#[test]
fn fs_case_checks_every_instruction_and_reports_an_ordinary_difference() {
    let mut cpu: Vec<_> = (0..600)
        .map(|index| row(0x00fc_0008 + 2 * index, 32 + 16 * u64::from(index), 0x4e71))
        .collect();
    cpu.push(row(0x00fc_0520, 10_000, 0x60fe));
    let fixture = "10000 pc fc0520 2700 0 0 0 0 4000\n10704 irq 8";
    assert!(!fs_case("a3", &cpu, fixture));
    cpu[1][4] = 0x2708;
    assert!(fs_case("a3", &cpu, fixture));
}

#[test]
fn tod_entries_stop_at_the_first_terminal_return_and_reject_field_markers() {
    let cpu = [
        row(0x00fc_033a, 8240, 0x4e71),
        row(0x00fc_033a, 8680, 0x4e71),
        row(0x00fc_0338, 8960, 0x4e71),
        row(0x00fc_0338, 9000, 0x4e71),
    ];
    let got = entries(&cpu).unwrap();
    assert_eq!(got.len(), 3);
    assert!(got[0].contains("pc fc033a"));
    assert!(got[2].contains("pc fc0338"));
    let mut marker = row(0x00fc_0338, 8960, 0x4e71);
    marker[0] = 1;
    assert!(
        entries(&[cpu[0], marker, cpu[2]])
            .unwrap_err()
            .contains("terminal")
    );
    assert!(entries(&cpu[..2]).unwrap_err().contains("terminal"));
}

#[test]
fn tod_ack_order_variants_keep_their_expected_entry_lists() {
    let cases = ack_cases().unwrap();
    assert_eq!(cases[0].name, "prior=CIA handler=CIA");
    assert_eq!(cases[1].name, "prior=CIA handler=Paula");
    assert_eq!(cases[2].name, "prior=Paula handler=CIA");
    assert_eq!(cases[3].name, "prior=Paula handler=Paula");
    assert!(cases[1].expected.len() > cases[0].expected.len());
    assert_eq!(
        cases[1].expected,
        include_str!("../../../cases/interrupts/tod-ack.txt")
            .trim()
            .split("\n\n")
            .nth(1)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    );
}
