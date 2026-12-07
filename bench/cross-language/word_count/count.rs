use std::{collections::HashMap, env, fs, io::{self, Write}};

fn whitespace(c: char) -> bool {
    matches!(c as u32, 9..=13 | 32 | 0x85 | 0xa0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000)
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = env::args_os().nth(1).ok_or("expected input path")?;
    let data = fs::read(path)?;
    let text = std::str::from_utf8(&data)?;
    let mut counts = HashMap::<&str, u64>::new();
    for word in text.split(whitespace).filter(|w| !w.is_empty()) { *counts.entry(word).or_default() += 1; }
    let mut keys: Vec<_> = counts.keys().copied().collect();
    keys.sort_unstable_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    let mut output = io::BufWriter::new(io::stdout().lock());
    for word in keys { writeln!(output, "{}\t{}", word, counts[word])?; }
    output.flush()?;
    Ok(())
}
