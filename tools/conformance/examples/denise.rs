use rumiga_conformance::denise::{field, programs};
use std::io::{BufWriter, Write};

fn main() -> std::io::Result<()> {
    let mut out = BufWriter::new(std::io::stdout().lock());
    let cases: Vec<_> = match std::env::args().nth(1).as_deref() {
        Some("sprites") => rumiga_conformance::sprites::programs().collect(),
        Some("denise") | None => programs().collect(),
        _ => panic!("Unknown video suite"),
    };
    for (name, program) in cases {
        writeln!(out, "{name}")?;
        for pixel in field(program) {
            out.write_all(&pixel.to_le_bytes())?;
        }
    }
    out.flush()
}
