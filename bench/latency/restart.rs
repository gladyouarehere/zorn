//! State-preserving process restart baseline. The wire format is shared with the Go and Java ports.
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};

const MAGIC: &[u8; 8] = b"ALOWNED1";
const LINES: [&str; 3] = ["alpha", "Grüße", "🌍"];

struct State {
    size: usize,
    raw: Vec<u8>,
    values: Vec<u64>,
    arena: Vec<[u64; 4]>,
    label: String,
    lines: Vec<String>,
    message: String,
    counts: BTreeMap<String, u64>,
}

fn invalid(message: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, message) }
fn read_u32(r: &mut impl Read) -> io::Result<u32> { let mut b = [0; 4]; r.read_exact(&mut b)?; Ok(u32::from_be_bytes(b)) }
fn read_u64(r: &mut impl Read) -> io::Result<u64> { let mut b = [0; 8]; r.read_exact(&mut b)?; Ok(u64::from_be_bytes(b)) }
fn write_string(w: &mut impl Write, s: &str) -> io::Result<()> {
    w.write_all(&(s.len() as u32).to_be_bytes())?; w.write_all(s.as_bytes())
}
fn read_string(r: &mut impl Read) -> io::Result<String> {
    let len = read_u32(r)? as usize;
    if len > 1024 { return Err(invalid("string too long")); }
    let mut b = vec![0; len]; r.read_exact(&mut b)?;
    String::from_utf8(b).map_err(|_| invalid("invalid utf8"))
}

impl State {
    fn new(size: usize) -> io::Result<Self> {
        if !matches!(size, 1024 | 1_048_576 | 16_777_216 | 104_857_600) { return Err(invalid("invalid size")); }
        Ok(Self { size, raw: (0..size / 2).map(|i| i as u8).collect(),
            values: (0..size / 32).map(|i| i as u64).collect(),
            arena: (0..size / 128).map(|i| [i as u64; 4]).collect(),
            label: "owned state ✓".into(), lines: LINES.iter().map(|s| s.to_string()).collect(),
            message: "live payload".into(), counts: [("alpha", 11), ("Grüße", 22), ("🌍", 33)]
                .into_iter().map(|(k, v)| (k.into(), v)).collect() })
    }
    fn validate(&self) -> io::Result<()> {
        if self.raw.len() != self.size / 2 || self.values.len() != self.size / 32 ||
            self.arena.len() != self.size / 128 || self.label != "owned state ✓" ||
            self.lines != LINES || self.message != "live payload" || self.counts.len() != 3 ||
            self.counts.get("alpha") != Some(&11) || self.counts.get("Grüße") != Some(&22) ||
            self.counts.get("🌍") != Some(&33) ||
            self.raw.iter().enumerate().any(|(i, v)| *v != i as u8) ||
            self.values.iter().enumerate().any(|(i, v)| *v != i as u64) ||
            self.arena.iter().enumerate().any(|(i, v)| *v != [i as u64; 4]) {
            return Err(invalid("state contents changed"));
        }
        Ok(())
    }
    fn save(&self, path: &str) -> io::Result<()> {
        let mut w = BufWriter::with_capacity(64 * 1024, File::create(path)?);
        w.write_all(MAGIC)?; w.write_all(&(self.size as u64).to_be_bytes())?; w.write_all(&self.raw)?;
        for value in &self.values { w.write_all(&value.to_be_bytes())?; }
        for node in &self.arena { for value in node { w.write_all(&value.to_be_bytes())?; } }
        write_string(&mut w, &self.label)?;
        w.write_all(&(self.lines.len() as u32).to_be_bytes())?;
        for line in &self.lines { write_string(&mut w, line)?; }
        w.write_all(&[1])?; write_string(&mut w, &self.message)?;
        w.write_all(&(self.counts.len() as u32).to_be_bytes())?;
        for (key, value) in &self.counts { write_string(&mut w, key)?; w.write_all(&value.to_be_bytes())?; }
        w.flush()
    }
    fn load(path: &str) -> io::Result<Self> {
        let mut r = BufReader::with_capacity(64 * 1024, File::open(path)?);
        let mut magic = [0; 8]; r.read_exact(&mut magic)?;
        if &magic != MAGIC { return Err(invalid("bad magic")); }
        let size = usize::try_from(read_u64(&mut r)?).map_err(|_| invalid("invalid size"))?;
        if !matches!(size, 1024 | 1_048_576 | 16_777_216 | 104_857_600) { return Err(invalid("invalid size")); }
        let mut raw = vec![0; size / 2]; r.read_exact(&mut raw)?;
        let mut values = Vec::with_capacity(size / 32);
        for _ in 0..size / 32 { values.push(read_u64(&mut r)?); }
        let mut arena = Vec::with_capacity(size / 128);
        for _ in 0..size / 128 { arena.push([read_u64(&mut r)?, read_u64(&mut r)?, read_u64(&mut r)?, read_u64(&mut r)?]); }
        let label = read_string(&mut r)?;
        if read_u32(&mut r)? != 3 { return Err(invalid("wrong line count")); }
        let mut lines = Vec::new(); for _ in 0..3 { lines.push(read_string(&mut r)?); }
        let mut tag = [0]; r.read_exact(&mut tag)?;
        if tag[0] != 1 { return Err(invalid("wrong message tag")); }
        let message = read_string(&mut r)?;
        if read_u32(&mut r)? != 3 { return Err(invalid("wrong map count")); }
        let mut counts = BTreeMap::new();
        for _ in 0..3 { counts.insert(read_string(&mut r)?, read_u64(&mut r)?); }
        let mut tail = [0]; if r.read(&mut tail)? != 0 { return Err(invalid("trailing bytes")); }
        let state = Self { size, raw, values, arena, label, lines, message, counts };
        state.validate()?; Ok(state)
    }
}

fn run() -> io::Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 3 { return Err(invalid("usage: restart-rust init SIZE | restore PATH")); }
    let state = match args[1].as_str() {
        "init" => State::new(args[2].parse().map_err(|_| invalid("size"))?)?,
        "restore" => State::load(&args[2])?,
        _ => return Err(invalid("unknown mode")),
    };
    state.validate()?;
    println!("READY {}", state.size); io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    let path = line.trim_end().strip_prefix("save ").ok_or_else(|| invalid("expected save PATH"))?;
    state.save(path)?;
    println!("SAVED {}", state.size); io::stdout().flush()
}
fn main() { if let Err(e) = run() { eprintln!("restart-rust: {e}"); std::process::exit(1); } }
