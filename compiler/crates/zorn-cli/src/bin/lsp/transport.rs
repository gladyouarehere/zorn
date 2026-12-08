use std::io::{self, BufRead, Write};
use serde_json::Value;

// A protocol boundary, not a limit on compiler inputs on disk.
const MAX_MESSAGE: usize = 32 * 1024 * 1024;
const MAX_HEADER: usize = 8 * 1024;

pub fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut length = None;
    let mut total = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return if total == 0 { Ok(None) } else { Err(io::Error::new(io::ErrorKind::UnexpectedEof, "incomplete LSP header")) };
        }
        total += line.len();
        if total > MAX_HEADER { return Err(io::Error::new(io::ErrorKind::InvalidData, "LSP header too large")); }
        if line == "\r\n" { break; }
        let Some((name, value)) = line.trim_end_matches("\r\n").split_once(':') else {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid LSP header"));
        };
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() { return Err(io::Error::new(io::ErrorKind::InvalidData, "duplicate Content-Length")); }
            let n: usize = value.trim().parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid Content-Length"))?;
            if n > MAX_MESSAGE { return Err(io::Error::new(io::ErrorKind::InvalidData, "LSP message too large")); }
            length = Some(n);
        }
    }
    let mut body = vec![0; length.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length"))?];
    reader.read_exact(&mut body)?;
    Ok(Some(body))
}

pub fn write_message(writer: &mut impl Write, value: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    write!(writer, "Content-Length: {}\r\n\r\n", bytes.len())?;
    writer.write_all(&bytes)?;
    writer.flush()
}
