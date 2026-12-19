use super::*;
pub(super) fn hex(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(data.len() * 3);
    for b in data {
        if !s.is_empty() {
            s.push(' ')
        }
        write!(s, "{b:02X}").unwrap()
    }
    s
}
pub(super) fn export(path: PathBuf, events: VecDeque<Event>) -> io::Result<()> {
    let mut w = io::BufWriter::new(std::fs::File::create(path)?);
    writeln!(w, "sequence,elapsed_us,direction,length,hex")?;
    for e in events {
        writeln!(
            w,
            "{},{},{:?},{},{}",
            e.seq,
            e.elapsed.as_micros(),
            e.dir,
            e.bytes.len(),
            hex(&e.bytes)
        )?;
    }
    w.flush()
}
