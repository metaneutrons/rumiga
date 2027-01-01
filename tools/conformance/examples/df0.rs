use rumiga_conformance::df0::{CASES, observe};
fn main() {
    let cell = match std::env::args().nth(1).as_deref() {
        Some("--index") => 0,
        None => rumiga_conformance::df0::insertion_cell(),
        _ => panic!("expected df0 [--index]"),
    };
    println!("cell {cell}");
    for (name, _) in CASES {
        let (cpu, bus, requests) = observe(name, cell);
        for row in cpu.iter().chain(&bus).chain(&requests) {
            println!("{name} {row}");
        }
    }
}
