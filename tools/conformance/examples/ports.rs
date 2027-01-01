use rumiga_conformance::ports::{observe, programs, sync_programs};
use std::io::{BufWriter, Write};
fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1).peekable();
    let polled = args.next_if(|s| s == "--polled-keyboard").is_some();
    let arg = args.next();
    let floating = match arg.as_deref() {
        None | Some("--sync") => false,
        Some("--floating") => true,
        _ => panic!("expected --sync, --floating or no arguments"),
    };
    assert!(args.next().is_none());
    let mut out = BufWriter::new(std::io::stdout().lock());
    let mut emit = |name: &str, program: &str| -> std::io::Result<()> {
        for row in observe(program, floating, polled) {
            writeln!(out, "{name} {row}")?;
        }
        Ok(())
    };
    if arg.as_deref() == Some("--sync") {
        for (name, program) in sync_programs() {
            emit(name, program)?;
        }
    } else {
        for (name, program) in programs() {
            emit(name, program)?;
        }
    }
    out.flush()
}
