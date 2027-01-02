use std::io::{BufWriter, Write};

fn main() -> std::io::Result<()> {
    let mut out = BufWriter::new(std::io::stdout().lock());
    for row in rumiga_conformance::rtl::traces() {
        writeln!(
            out,
            "{} {} {} {}",
            row.name,
            u8::from(row.checkpoint),
            row.stimulus,
            row.pins
        )?;
    }
    out.flush()
}
