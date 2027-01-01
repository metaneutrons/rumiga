use rumiga_conformance::df0::{CASES, Reader, insertion_cell, observe};
fn main() {
    let mut cell = insertion_cell();
    let mut reader = Reader::Spindle;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--index" => cell = 0,
            "--buffered" => reader = Reader::Buffered,
            _ => panic!("expected df0 [--index] [--buffered]"),
        }
    }
    println!("cell {cell}");
    for (name, _) in CASES {
        let (cpu, bus, requests) = observe(name, cell, reader);
        for row in cpu.iter().chain(&bus).chain(&requests) {
            println!("{name} {row}");
        }
    }
}
