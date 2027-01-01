use rumiga_conformance::bitplanes::{observe, programs};

fn main() {
    for (name, program) in programs() {
        let (cpu, bus) = observe(program);
        for row in cpu.iter().chain(&bus) {
            println!("{name} {row}");
        }
    }
}
