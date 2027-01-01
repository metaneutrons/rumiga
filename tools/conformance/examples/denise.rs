use rumiga_conformance::denise::{field, programs};
use std::io::{BufWriter, Write};

fn main() -> std::io::Result<()> {
    let mut out = BufWriter::new(std::io::stdout().lock());
    for (name, program) in programs() {
        writeln!(out, "{name}")?;
        for pixel in field(program) {
            out.write_all(&pixel.to_le_bytes())?;
        }
    }
    out.flush()
}
