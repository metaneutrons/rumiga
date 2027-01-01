use rumiga_conformance::df0::{CASES, observe};
fn main() {
    for (name, _) in CASES {
        let (cpu, bus) = observe(name);
        for row in cpu.iter().chain(&bus) {
            println!("{name} {row}");
        }
    }
}
