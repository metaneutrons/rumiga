use rumiga_conformance::ports::{observe, programs};
use std::io::{BufWriter, Write};
fn main() -> std::io::Result<()> {
    let floating = match std::env::args().nth(1).as_deref() {
        None => false,
        Some("--floating") => true,
        _ => panic!("expected --floating or no arguments"),
    };
    let mut out = BufWriter::new(std::io::stdout().lock());
    for (name, program) in programs() {
        for row in observe(program, floating) {
            writeln!(out, "{name} {row}")?;
        }
    }
    out.flush()
}
