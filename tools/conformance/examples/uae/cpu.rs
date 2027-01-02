//! Native synthetic CPU, interrupt, and interrupt-acknowledgement probes.
//!
//! The fixtures remain the pinned observation set. Each reference run starts
//! from a generated ROM and is repeated through `Lab` before a window is
//! projected from its complete CPU trace.

use super::lab::{self, Engine, Lab, Probe};
use super::{CpuRow, boot, dispatch, rows};
use rumiga_conformance::compare::{Verdict, compare as strict_compare};
use std::fmt::Write as _;
use std::path::Path;

const RMW: &str = include_str!("../../roms/rmw.hex");
const MOVEM: &str = include_str!("../../roms/movem.hex");
const IRQ_MOVEM: &str = include_str!("../../roms/irq-movem.hex");
const STREAM: &str = include_str!("../../roms/stream.hex");
const LOAD: &str = include_str!("../../roms/load.hex");
const WARM: &str = include_str!("../../roms/warm.hex");
const IRQ_A: &str = include_str!("../../roms/irq-a.hex");
const IRQ_B: &str = include_str!("../../roms/irq-b.hex");
const IRQ_INTREQ: &str = include_str!("../../roms/irq-intreq.hex");
const IRQ_TOD: &str = include_str!("../../roms/irq-tod.hex");
const WINDOWS: &str = include_str!("../../references/windows.txt");
const STOP_ENTRY: &str = include_str!("../../cases/interrupts/stop-entry.txt");
const INTREQ_CASES: &str = include_str!("../../cases/interrupts/intreq.txt");
const AUTOVECTORS: [u8; 16] = [
    0, 0x18, 0, 0x19, 0, 0x1a, 0, 0x1b, 0, 0x1c, 0, 0x1d, 0, 0x1e, 0, 0x1f,
];

#[derive(Clone, Debug)]
struct WindowCase {
    name: &'static str,
    machine: super::native::Machine,
    program: Vec<u16>,
    start: u32,
    count: usize,
}

#[derive(Clone, Debug)]
struct InterruptProgram {
    name: String,
    program: Vec<u16>,
}

#[derive(Clone, Debug)]
struct EntryCase {
    name: String,
    program: Vec<u16>,
    pc: u32,
    start: u64,
    waits: usize,
    stack: u64,
    handler: u64,
}

#[derive(Clone, Debug)]
struct AckCase {
    name: String,
    program: Vec<u16>,
    expected: Vec<String>,
}

fn parse_words(source: &str) -> Result<Vec<u16>, String> {
    source
        .split_whitespace()
        .map(|word| {
            u16::from_str_radix(word, 16)
                .map_err(|error| format!("invalid ROM word {word:?}: {error}"))
        })
        .collect()
}

fn append_words(words: &mut Vec<u16>, source: &str) -> Result<(), String> {
    words.extend(parse_words(source)?);
    Ok(())
}

fn repeated_nops(count: usize) -> Vec<u16> {
    vec![0x4e71; count]
}

fn image(
    machine: &super::native::Machine,
    program: &[u16],
    tail: &[u8],
) -> Result<Vec<u8>, String> {
    let size = usize::try_from(machine.rom_size).map_err(|error| error.to_string())?;
    if size < 8 || tail.len() > size - 8 {
        return Err("Probe ROM does not fit the selected machine".to_owned());
    }
    let reset_pc = 0x0100_0000u64
        .checked_sub(machine.rom_size)
        .and_then(|address| address.checked_add(8))
        .and_then(|address| u32::try_from(address).ok())
        .ok_or("invalid machine ROM size")?;
    let code_end = 8usize
        .checked_add(program.len().saturating_add(1).saturating_mul(2))
        .ok_or("Probe program size overflow")?;
    let data_end = size - tail.len();
    if code_end > data_end {
        return Err("Probe program exceeds the selected ROM".to_owned());
    }
    let mut bytes = vec![0; size];
    bytes[..4].copy_from_slice(&0x4000u32.to_be_bytes());
    bytes[4..8].copy_from_slice(&reset_pc.to_be_bytes());
    let mut offset = 8;
    for word in program.iter().copied().chain([0x60fe]) {
        bytes[offset..offset + 2].copy_from_slice(&word.to_be_bytes());
        offset += 2;
    }
    bytes[data_end..].copy_from_slice(tail);
    Ok(bytes)
}

fn rows_from(path: &Path) -> Result<Vec<CpuRow>, String> {
    rows(path)?.collect::<Result<Vec<_>, _>>()
}

fn paired_rows(
    lab: &Lab,
    engine: Engine,
    rom: &[u8],
    machine: super::native::Machine,
) -> Result<(Vec<CpuRow>, String), String> {
    let mut probe = Probe::new(rom, 1);
    probe.machine = machine;
    let capture = lab.paired(engine, &probe)?;
    let cpu = rows_from(&capture.trace)?;
    Ok((cpu, capture.log))
}

fn repeated_rows(
    lab: &Lab,
    engine: Engine,
    tapped: bool,
    rom: &[u8],
    machine: super::native::Machine,
) -> Result<(Vec<CpuRow>, String), String> {
    let mut probe = Probe::new(rom, 1);
    probe.machine = machine;
    let first = lab.capture(engine, tapped, &probe)?;
    let repeat = lab.capture(engine, tapped, &probe)?;
    lab::same(
        &first.trace,
        &repeat.trace,
        &format!("{}: unstable repeated CPU recording", engine.label()),
    )?;
    let cpu = rows_from(&repeat.trace)?;
    Ok((cpu, repeat.log))
}

fn window(log: &str, name: &str, start: u32, count: usize) -> Result<String, String> {
    let mut events = Vec::new();
    for line in log.lines().filter_map(|line| line.strip_prefix("M2 ")) {
        let fields: Vec<_> = line.split_whitespace().collect();
        let [coarse, kind, address, remainder] = fields.as_slice() else {
            return Err(format!("Malformed M2 event {line}"));
        };
        let coarse = coarse.parse::<i64>().map_err(|error| error.to_string())?;
        let remainder = remainder
            .parse::<i64>()
            .map_err(|error| error.to_string())?;
        if remainder % 64 != 0 {
            return Err("Sub-tick observation".to_owned());
        }
        let tick = coarse + remainder / 64;
        let address = u64::from_str_radix(address, 16).map_err(|error| error.to_string())?;
        events.push((tick, *kind, address));
    }
    let warm = name == "warm";
    let begin = events
        .iter()
        .enumerate()
        .filter(|(_, (_, kind, address))| *kind == "pc" && *address == u64::from(start))
        .nth(if warm { 2 } else { 0 })
        .map(|(index, _)| index)
        .ok_or("Missing window entry")?;
    let end = events
        .iter()
        .enumerate()
        .skip(begin)
        .filter(|(_, (_, kind, _))| *kind == "pc")
        .nth(count)
        .map(|(index, _)| index)
        .ok_or("Truncated CPU window")?;
    let origin = if warm { events[begin].0 } else { 0 };
    let first = if name == "cold" { 0 } else { begin };
    let mut output = name.to_owned();
    for &(tick, kind, address) in &events[first..=end] {
        if matches!(kind, "pc" | "strobe") || matches!(name, "cold" | "warm") {
            write!(output, " {}:{kind}:{address:x}", tick - origin).unwrap();
        }
    }
    Ok(output)
}

fn window_cases() -> Result<Vec<WindowCase>, String> {
    use super::native::Machine;
    let mut prefix = parse_words("13fc 0003 00bf e201 13fc 0002 00bf e001 207c 0004")?;
    let mut base = prefix.clone();
    base.push(0x0000);
    let rmw = parse_words(RMW)?;
    let mut cases = Vec::new();
    for pad in 92..=96 {
        let mut program = base.clone();
        program.extend(repeated_nops(pad));
        program.extend_from_slice(&rmw);
        cases.push(WindowCase {
            name: match pad {
                92 => "rmw92",
                93 => "rmw93",
                94 => "rmw94",
                95 => "rmw95",
                _ => "rmw96",
            },
            machine: Machine::a500(),
            program,
            start: 0xfc_001e + 2 * u32::try_from(pad).unwrap(),
            count: 1,
        });
    }
    for (name, mask) in [("copper", 0x8280), ("idle", 0x8200)] {
        let mut program = base.clone();
        append_words(&mut program, "227c 0000 2000")?;
        for _ in 0..8 {
            append_words(&mut program, "22fc 0180 0111")?;
        }
        append_words(
            &mut program,
            &format!("23fc 0000 2000 00df f080 33fc {mask:04x} 00df f096 33fc 0000 00df f088"),
        )?;
        program.extend_from_slice(&rmw);
        cases.push(WindowCase {
            name,
            machine: Machine::a500(),
            program,
            start: 0xfc_006e,
            count: 3,
        });
    }
    let mut movem = base.clone();
    append_words(&mut movem, MOVEM)?;
    cases.push(WindowCase {
        name: "movem",
        machine: Machine::a500(),
        program: movem,
        start: 0xfc_001e,
        count: 5,
    });
    cases.push(WindowCase {
        name: "cold",
        machine: Machine::a1200(),
        program: parse_words(STREAM)?,
        start: 0x00f8_0008,
        count: 8,
    });
    for (name, offset) in [("aligned", 0x0000), ("split", 0x0002)] {
        prefix.push(offset);
        let mut program = prefix.clone();
        program.extend(parse_words(LOAD)?);
        prefix.pop();
        cases.push(WindowCase {
            name,
            machine: Machine::a1200(),
            program,
            start: 0x00f8_001e,
            count: 3,
        });
    }
    cases.push(WindowCase {
        name: "warm",
        machine: Machine::a1200(),
        program: parse_words(WARM)?,
        start: 0x00f8_000e,
        count: 4,
    });
    Ok(cases)
}

fn compare_lines(name: &str, expected: &[String], actual: &[String]) -> bool {
    let verdict = strict_compare(expected, actual);
    if verdict == Verdict::Exact {
        println!("{name} EXACT {}", actual.len());
        false
    } else {
        if let Verdict::Different {
            index,
            last_equal,
            expected: want,
            actual: got,
        } = verdict
        {
            println!(
                "{name} DIFFERENT at {index}, previous {}, reference {}, candidate {}",
                last_equal.map_or_else(|| "None".to_owned(), String::clone),
                want.map_or_else(|| "None".to_owned(), String::clone),
                got.map_or_else(|| "None".to_owned(), String::clone),
            );
        }
        true
    }
}

fn check_windows(lab: &Lab) -> Result<bool, String> {
    let mut observed = Vec::new();
    for case in window_cases()? {
        let rom = image(&case.machine, &case.program, &[])?;
        let (_, log) = paired_rows(lab, Engine::Win, &rom, case.machine)?;
        observed.push(window(&log, case.name, case.start, case.count)?);
    }
    let expected: Vec<String> = WINDOWS.lines().map(str::to_owned).collect();
    Ok(compare_lines("CPU windows", &expected, &observed))
}

fn prelude() -> impl Iterator<Item = String> {
    (0..600).map(|index| {
        format!(
            "{} pc {:x} 2700 0 0 0 0 4000",
            32 + 16 * index,
            0x00fc_0008 + 2 * index
        )
    })
}

fn extract(cpu: &[CpuRow], log: &str) -> Result<(Vec<String>, bool), String> {
    let mut different = false;
    let mut iterator = cpu.iter();
    for (index, expected) in prelude().enumerate() {
        let row = iterator.next().ok_or("Truncated reset prelude")?;
        if row[3] != 0x4e71 || dispatch(row) != expected {
            different = true;
            println!("Reset NOP divergence at {index}");
        }
    }
    let mut result = Vec::new();
    loop {
        let row = iterator.next().ok_or("Handler did not complete")?;
        result.push(dispatch(row));
        if row[3] == 0x60fe {
            if row[2] != 0x00fc_0520 {
                different = true;
            }
            break;
        }
    }
    for line in log.lines().filter_map(|line| line.strip_prefix("M3 ")) {
        if line.ends_with(" bus 0") {
            return Err("CIA access without cycle-accurate mode".to_owned());
        }
        result.push(line.to_owned());
    }
    Ok((result, different))
}

fn interrupt_programs() -> Result<Vec<InterruptProgram>, String> {
    let mut cases = Vec::new();
    for (name, source) in [("movem-post", IRQ_MOVEM), ("movem-indirect", IRQ_MOVEM)] {
        let mut program = repeated_nops(600);
        let mut words = parse_words(source)?;
        if name == "movem-indirect" {
            let opcode = words
                .iter_mut()
                .find(|word| **word == 0x4cdf)
                .ok_or("Missing MOVEM opcode")?;
            *opcode = 0x4cd7;
        }
        program.extend(words);
        cases.push(InterruptProgram {
            name: name.to_owned(),
            program,
        });
    }
    for (chip, source) in [("a", IRQ_A), ("b", IRQ_B)] {
        for count in [3u16, 4] {
            let mut words = parse_words(source)?;
            let count_word = words.get_mut(21).ok_or("Missing CIA timer count word")?;
            *count_word = count;
            let mut program = repeated_nops(600);
            program.extend(words);
            cases.push(InterruptProgram {
                name: format!("{chip}{count}"),
                program,
            });
        }
    }
    Ok(cases)
}

fn entry_programs() -> Result<Vec<EntryCase>, String> {
    let programs = interrupt_programs()?;
    let mut cases = Vec::new();
    for source in programs
        .iter()
        .filter(|case| case.name == "a3" || case.name == "b3")
    {
        for line in STOP_ENTRY.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let [pad, mask, waits, stack, handler] = fields.as_slice() else {
                return Err(format!("Malformed STOP entry fixture {line}"));
            };
            let pad = pad.parse::<usize>().map_err(|error| error.to_string())?;
            let waits = waits.parse::<usize>().map_err(|error| error.to_string())?;
            let stack = stack.parse::<u64>().map_err(|error| error.to_string())?;
            let handler = handler.parse::<u64>().map_err(|error| error.to_string())?;
            let delay = match *mask {
                "masked" => repeated_nops(pad),
                "open" => {
                    if pad < 4 {
                        return Err(format!("Invalid open-mask STOP pad {pad}"));
                    }
                    let mut words = parse_words("46fc 2000")?;
                    words.extend(repeated_nops(pad - 4));
                    words
                }
                _ => return Err(format!("Unknown entry mask {mask}")),
            };
            let vector = 0x04feu32 + 2 * u32::try_from(delay.len()).map_err(|e| e.to_string())?;
            let mut program = source.program.clone();
            let vector_word = program
                .iter_mut()
                .find(|word| **word == 0x04fe)
                .ok_or("Missing STOP handler vector")?;
            *vector_word = u16::try_from(vector).map_err(|error| error.to_string())?;
            let stop = program
                .iter()
                .position(|word| *word == 0x4e72)
                .ok_or("Missing STOP instruction")?;
            program.splice(stop..=stop, delay.iter().copied().chain([0x4e72]));
            cases.push(EntryCase {
                name: format!("{}-{pad}-{mask}", source.name),
                program,
                pc: 0x00fc_0000 + vector,
                start: 10504 + 16 * pad as u64,
                waits,
                stack,
                handler,
            });
        }
    }
    Ok(cases)
}

fn check_entry(case: &EntryCase, cpu: &[CpuRow], log: &str) -> Result<bool, String> {
    let stop_pc = case.pc.checked_sub(6).ok_or("invalid handler PC")?;
    let stop_index = cpu
        .iter()
        .position(|row| row[3] == 0x4e72)
        .ok_or("No STOP dispatch")?;
    let expected_edges = if case.waits == 0 {
        vec![0]
    } else {
        vec![
            0,
            stop_index as u64 + 1,
            stop_index as u64 + 1 + case.waits as u64,
        ]
    };
    let actual_edges = boot::transitions(log)?;
    let request = if case.name.starts_with('a') {
        "8"
    } else {
        "2000"
    };
    let expected_events = [
        format!("M3 10704 irq {request}"),
        format!("M3 10712 ext {request}"),
        format!("M3 {} bus 3ffe", case.stack),
    ];
    let actual: Vec<(u32, u64)> = cpu[stop_index..]
        .iter()
        .take(case.waits + 2)
        .map(|row| (row[2], u64::from(row[5]) * 4))
        .collect();
    let mut expected: Vec<(u32, u64)> = (0..=case.waits)
        .map(|index| (stop_pc, case.start + 16 * index as u64))
        .collect();
    expected.push((case.pc, case.handler));
    let events_match = expected_events
        .iter()
        .all(|event| log.lines().any(|line| line == event));
    let different = actual_edges != expected_edges || actual != expected || !events_match;
    if different {
        println!("{} DIFFERENT STOP entry window", case.name);
    } else {
        println!("{} EXACT STOP entry", case.name);
    }
    Ok(different)
}

fn fs_entry(case: &EntryCase, cpu: &[CpuRow]) -> bool {
    let stop_pc = case.pc.saturating_sub(6);
    let mut different = false;
    let mut iterator = cpu.iter();
    for (address, expected) in [(stop_pc, case.start), (case.pc, case.handler)] {
        let actual = iterator
            .find(|row| row[0] == 0 && row[2] == address)
            .map(|row| u64::from(row[5]) * 4);
        if actual != Some(expected) {
            println!(
                "{} DIFFERENT at {address:x}, WinUAE {expected}, FS-UAE {}",
                case.name,
                actual.map_or_else(|| "None".to_owned(), |tick| tick.to_string())
            );
            different = true;
        }
    }
    different
}

fn fixture(name: &str) -> Result<&'static str, String> {
    match name {
        "a3" => Ok(include_str!("../../cases/interrupts/a3.txt")),
        "a4" => Ok(include_str!("../../cases/interrupts/a4.txt")),
        "b3" => Ok(include_str!("../../cases/interrupts/b3.txt")),
        "b4" => Ok(include_str!("../../cases/interrupts/b4.txt")),
        "movem-post" => Ok(include_str!("../../cases/interrupts/movem-post.txt")),
        "movem-indirect" => Ok(include_str!("../../cases/interrupts/movem-indirect.txt")),
        _ => Err(format!("Unknown interrupt fixture {name}")),
    }
}

fn fs_case(name: &str, cpu: &[CpuRow], fixture: &str) -> bool {
    let expected: Vec<String> = prelude()
        .chain(
            fixture
                .lines()
                .filter(|line| line.contains(" pc "))
                .map(str::to_owned),
        )
        .collect();
    let mut rows = Vec::new();
    for row in cpu.iter().take_while(|row| row[0] == 0) {
        rows.push(row);
        if row[2] == 0x00fc_0520 {
            break;
        }
    }
    let observed: Vec<String> = rows.iter().map(|row| dispatch(*row)).collect();
    let verdict = strict_compare(&expected, &observed);
    let different = verdict != Verdict::Exact;
    if let Verdict::Different {
        index,
        last_equal,
        expected,
        actual,
    } = &verdict
    {
        let show = |line: Option<&String>| line.cloned().unwrap_or_else(|| "None".to_owned());
        println!(
            "{name} DIFFERENT at dispatch {index}, previous {}, WinUAE {}, FS-UAE {}",
            show(*last_equal),
            show(*expected),
            show(*actual)
        );
    } else {
        println!("{name} exact CPU dispatch stream");
    }
    for pc in [0x00fc_04c0, 0x00fc_04fe, 0x00fc_0504] {
        let sample = rows
            .iter()
            .find(|row| row[2] == pc)
            .map_or_else(|| format!("unobserved {pc:x}"), |row| dispatch(*row));
        println!("{name} {sample}");
    }
    different
}

fn check_interrupt_engine(lab: &Lab, engine: Engine) -> Result<bool, String> {
    use super::native::Machine;
    let mut different = false;
    let entries = entry_programs()?;
    for case in &entries {
        let machine = Machine::a500();
        let rom = image(&machine, &case.program, &AUTOVECTORS)?;
        let (cpu, log) = paired_rows(lab, engine, &rom, machine)?;
        different |= if engine == Engine::Win {
            check_entry(case, &cpu, &log)?
        } else {
            fs_entry(case, &cpu)
        };
    }
    if engine == Engine::Win {
        for (order, tick, value) in intreq_cases()? {
            let mut words = repeated_nops(600);
            words.extend_from_slice(&order);
            let machine = Machine::a500();
            let rom = image(&machine, &words, &[])?;
            let (cpu, log) = paired_rows(lab, engine, &rom, machine)?;
            let case_differs = check_intreq(&cpu, &log, tick, value)?;
            println!(
                "INTREQR {order:?}: {}",
                if case_differs { "DIFFERENT" } else { "EXACT" }
            );
            different |= case_differs;
        }
    }
    for case in interrupt_programs()? {
        let machine = Machine::a500();
        let rom = image(&machine, &case.program, &AUTOVECTORS)?;
        let (cpu, log) = paired_rows(lab, engine, &rom, machine)?;
        let expected = fixture(&case.name)?;
        if engine == Engine::Win {
            let actual_edges = boot::transitions(&log)?;
            let expected_edges = if case.name.starts_with("movem") {
                vec![0]
            } else {
                vec![0, 609, if case.name.ends_with('3') { 623 } else { 626 }]
            };
            if actual_edges != expected_edges {
                println!(
                    "{} DIFFERENT STOP transitions {actual_edges:?}, expected {expected_edges:?}",
                    case.name
                );
                different = true;
            }
            let (actual, prelude_differs) = extract(&cpu, &log)?;
            different |= prelude_differs;
            let expected: Vec<String> = expected.lines().map(str::to_owned).collect();
            different |= compare_lines(&case.name, &expected, &actual);
        } else {
            different |= fs_case(&case.name, &cpu, expected);
        }
    }
    Ok(different)
}

fn intreq_cases() -> Result<Vec<(Vec<u16>, u64, u32)>, String> {
    let parts: Vec<_> = IRQ_INTREQ.trim().split("\n\n").collect();
    let [setup, read, paula, cias] = parts.as_slice() else {
        return Err("Malformed INTREQR probe ROM".to_owned());
    };
    let steps = [("paula", *paula), ("cias", *cias)];
    let mut cases = Vec::new();
    for line in INTREQ_CASES.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let [order, tick, value] = fields.as_slice() else {
            return Err(format!("Malformed INTREQR fixture {line}"));
        };
        let mut words = parse_words(setup)?;
        append_words(&mut words, read)?;
        for device in order.split('-') {
            let source = steps
                .iter()
                .find(|(name, _)| *name == device)
                .map(|(_, source)| *source)
                .ok_or_else(|| format!("Unknown INTREQR acknowledgement {device}"))?;
            append_words(&mut words, source)?;
        }
        append_words(&mut words, read)?;
        cases.push((
            words,
            tick.parse::<u64>().map_err(|error| error.to_string())?,
            u32::from_str_radix(value, 16).map_err(|error| error.to_string())?,
        ));
    }
    Ok(cases)
}

fn check_intreq(cpu: &[CpuRow], log: &str, tick: u64, value: u32) -> Result<bool, String> {
    let mut changes = Vec::new();
    let mut strobes = Vec::new();
    for line in log.lines().filter_map(|line| line.strip_prefix("M3 ")) {
        let fields: Vec<_> = line.split_whitespace().collect();
        let [tick, kind, value] = fields.as_slice() else {
            return Err("Malformed M3 event".to_owned());
        };
        let tick = tick.parse::<u64>().map_err(|error| error.to_string())?;
        match (*kind, *value) {
            ("bus", "0") => return Err("CIA access without cycle-accurate mode".to_owned()),
            ("bus", "dff01e") => strobes.push(tick),
            ("irq" | "ext", value) if strobes.is_empty() => changes.push((
                tick,
                *kind,
                u32::from_str_radix(value, 16).map_err(|error| error.to_string())?,
            )),
            _ => {}
        }
    }
    let expected_changes = [
        (10424, "irq", 8),
        (10432, "ext", 8),
        (10784, "irq", 0x2000),
        (10792, "ext", 0x2000),
    ];
    let terminal = cpu
        .iter()
        .position(|row| row[3] == 0x60fe)
        .ok_or("INTREQR program did not reach the terminal branch")?;
    let reads: Vec<u32> = cpu[..=terminal]
        .windows(2)
        .filter(|pair| pair[0][3] == 0x3039)
        .map(|pair| pair[1][13])
        .collect();
    let expected_strobes = [11008, tick];
    let expected_reads = [0x2008, value];
    let different =
        changes != expected_changes || strobes != expected_strobes || reads != expected_reads;
    if different {
        println!("INTREQR DIFFERENT strobes {strobes:?}, data {reads:?}");
    }
    Ok(different)
}

fn ack_cases() -> Result<Vec<AckCase>, String> {
    let blocks: Vec<_> = IRQ_TOD.trim().split("\n\n").collect();
    let [setup, warm, arm, handler, rte] = blocks.as_slice() else {
        return Err("Malformed TOD acknowledgement ROM".to_owned());
    };
    let windows = include_str!("../../cases/interrupts/tod-ack.txt");
    let window_blocks = windows.trim().split("\n\n").collect::<Vec<_>>();
    let [released, held] = window_blocks.as_slice() else {
        return Err("Malformed TOD acknowledgement fixture".to_owned());
    };
    let mut cases = Vec::new();
    for previous in [false, true] {
        for clear_first in [false, true] {
            let mut program = repeated_nops(345);
            append_words(&mut program, setup)?;
            append_words(&mut program, &reordered_lines(warm, previous))?;
            append_words(&mut program, arm)?;
            append_words(&mut program, &reordered_lines(handler, clear_first))?;
            append_words(&mut program, rte)?;
            let name = format!(
                "prior={} handler={}",
                if previous { "Paula" } else { "CIA" },
                if clear_first { "Paula" } else { "CIA" },
            );
            let expected = if clear_first { held } else { released };
            cases.push(AckCase {
                name,
                program,
                expected: expected.lines().map(str::to_owned).collect(),
            });
        }
    }
    Ok(cases)
}

fn reordered_lines(source: &str, reverse: bool) -> String {
    if reverse {
        source.lines().rev().collect::<Vec<_>>().join(" ")
    } else {
        source.to_owned()
    }
}

fn entries(cpu: &[CpuRow]) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    for row in cpu {
        if row[0] != 0 {
            return Err("Missing terminal branch after TOD handler".to_owned());
        }
        if matches!(row[2], 0x00fc_033a | 0x00fc_0338) {
            result.push(dispatch(row));
        }
        if row[2] == 0x00fc_0338 {
            return Ok(result);
        }
    }
    Err("Missing terminal branch after TOD handler".to_owned())
}

fn ack_difference(
    name: &str,
    label: &str,
    expected: &[String],
    cpu: &[CpuRow],
) -> Result<bool, String> {
    let observed = entries(cpu)?;
    let different = compare_lines(&format!("{name} | {label}"), expected, &observed);
    println!(
        "{name} | {label} | {} | {}",
        if different { "DIFFERENT" } else { "EXACT" },
        observed.join(" | ")
    );
    Ok(different)
}

fn check_tod_ack(lab: &Lab) -> Result<bool, String> {
    use super::native::Machine;
    let mut different = false;
    for case in ack_cases()? {
        let machine = Machine::a500();
        let rom = image(&machine, &case.program, &AUTOVECTORS)?;
        for engine in &lab.engines {
            match (*engine, lab.control) {
                (Engine::Win, true) => {
                    let (baseline, _) = repeated_rows(lab, *engine, false, &rom, machine.clone())?;
                    let (controlled, _) = repeated_rows(lab, *engine, true, &rom, machine.clone())?;
                    different |= ack_difference(&case.name, "WinUAE", &case.expected, &baseline)?;
                    different |=
                        ack_difference(&case.name, "modified WinUAE", &case.expected, &controlled)?;
                }
                (engine, _) => {
                    let (cpu, _) = paired_rows(lab, engine, &rom, machine.clone())?;
                    different |= ack_difference(&case.name, engine.label(), &case.expected, &cpu)?;
                }
            }
        }
    }
    Ok(different)
}

pub fn compare(lab: &Lab) -> Result<bool, String> {
    match lab.suite.as_str() {
        "windows" => check_windows(lab),
        "interrupts" => {
            let mut different = false;
            for engine in &lab.engines {
                different |= check_interrupt_engine(lab, *engine)?;
            }
            Ok(different)
        }
        "tod-ack" => check_tod_ack(lab),
        suite => Err(format!("Unknown CPU suite {suite}")),
    }
}

#[cfg(test)]
mod tests;
