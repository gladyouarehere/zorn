use std::collections::BTreeMap;
use std::io::{self, Write};
use std::time::Instant;

fn whitespace(c: char) -> bool {
    matches!(c as u32, 9..=13 | 32 | 0x85 | 0xa0 | 0x1680 | 0x2000..=0x200a |
        0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000)
}

fn words(data: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(data).ok()?;
    let mut counts = BTreeMap::<&str, u64>::new();
    for word in text.split(whitespace).filter(|word| !word.is_empty()) {
        *counts.entry(word).or_default() += 1;
    }
    let mut out = Vec::new();
    for (word, count) in counts {
        writeln!(out, "{word}\t{count}").unwrap();
    }
    Some(out)
}

fn token(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c)
}

fn line<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
    let at = data.windows(2).position(|bytes| bytes == b"\r\n")?;
    let result = &data[..at];
    *data = &data[at + 2..];
    Some(result)
}

fn request(mut data: &[u8]) -> Option<(&[u8], bool)> {
    let mut parts = line(&mut data)?.split(|&c| c == b' ');
    let method = parts.next()?;
    let target = parts.next()?;
    let version = parts.next()?;
    if method.is_empty()
        || !method.iter().copied().all(token)
        || !target.starts_with(b"/")
        || !target.iter().all(|c| (33..=126).contains(c))
        || !matches!(version, b"HTTP/1.0" | b"HTTP/1.1")
        || parts.next().is_some()
    {
        return None;
    }
    let mut host = false;
    loop {
        let header = line(&mut data)?;
        if header.is_empty() {
            break;
        }
        let colon = header.iter().position(|&c| c == b':')?;
        let name = &header[..colon];
        let value = &header[colon + 1..];
        if name.is_empty()
            || !name.iter().copied().all(token)
            || !value.iter().all(|c| *c == b'\t' || (32..=126).contains(c))
            || name.eq_ignore_ascii_case(b"content-length")
            || name.eq_ignore_ascii_case(b"transfer-encoding")
        {
            return None;
        }
        if name.eq_ignore_ascii_case(b"host") {
            if host || !value.iter().any(|&c| c > 32) {
                return None;
            }
            host = true;
        }
    }
    (data.is_empty() && (version == b"HTTP/1.0" || host)).then_some((target, method == b"GET"))
}

fn http(mut data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let (prefix, rest) = data.split_at_checked(2)?;
        let width = u16::from_le_bytes(prefix.try_into().unwrap()) as usize;
        let (frame, rest) = rest.split_at_checked(width)?;
        if width > 8192 {
            out.extend_from_slice(b"L\n");
        } else if let Some((target, get)) = request(frame) {
            out.extend_from_slice(if get { b"G\t" } else { b"O\t" });
            out.extend_from_slice(target);
            out.push(b'\n');
        } else {
            out.extend_from_slice(b"I\n");
        }
        data = rest;
    }
    Some(out)
}

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let data = std::fs::read(&args[2])?;
    let iterations: usize = args[3].parse().unwrap();
    let work = if args[1] == "words" { words } else { http };
    let mut stdout = io::stdout().lock();
    for _ in 0..iterations {
        let start = Instant::now();
        let Some(out) = work(&data) else {
            std::process::exit(3)
        };
        let elapsed = start.elapsed().as_nanos();
        stdout.write_all(&out)?;
        eprintln!("{elapsed}");
    }
    stdout.flush()
}
