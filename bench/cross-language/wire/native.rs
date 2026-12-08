use std::{env, fs, process, time::Instant};
type R<T> = Result<T, ()>;
struct Reader<'a> { data: &'a [u8], pos: usize }
impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self { Self { data, pos: 0 } }
    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        if n > self.data.len() - self.pos { return Err(()); }
        let start = self.pos; self.pos += n; Ok(&self.data[start..self.pos])
    }
    fn byte(&mut self) -> R<u8> { Ok(self.take(1)?[0]) }
    fn be(&mut self, n: usize) -> R<u64> {
        let mut x = 0u64; for _ in 0..n { x = (x << 8) | u64::from(self.byte()?); } Ok(x)
    }
    fn expect(&mut self, s: &[u8]) -> R<()> { if self.take(s.len())? == s { Ok(()) } else { Err(()) } }
    fn var(&mut self) -> R<u32> {
        let mut value = 0u32;
        for i in 0..5 { let b = self.byte()?; if i == 4 && b > 15 { return Err(()); }
            value |= u32::from(b & 127) << (7*i); if b < 128 { if i > 0 && b == 0 { return Err(()); } return Ok(value); } }
        Err(())
    }
    fn done(&self) -> bool { self.pos == self.data.len() }
}
struct Record<'a> { id: u32, text: &'a [u8], values: [u32;3] }
fn raw_get<'a>(r: &mut Reader<'a>) -> R<Record<'a>> {
    let id = r.be(4)? as u32; let n = r.be(4)? as usize; let text = r.take(n)?;
    std::str::from_utf8(text).map_err(|_| ())?;
    Ok(Record { id, text, values: [r.be(4)? as u32, r.be(4)? as u32, r.be(4)? as u32] })
}
fn be(w: &mut Vec<u8>, x: u64, n: usize) { for i in (0..n).rev() { w.push((x >> (8*i)) as u8); } }
fn raw_put(w: &mut Vec<u8>, v: &Record<'_>) {
    be(w, v.id as u64, 4); be(w, v.text.len() as u64, 4); w.extend_from_slice(v.text);
    for &x in &v.values { be(w, x as u64, 4); }
}
fn var_put(w: &mut Vec<u8>, mut x: u32) { while x >= 128 { w.push((x as u8 & 127) | 128); x >>= 7; } w.push(x as u8); }
fn mp_uint_put(w: &mut Vec<u8>, x: u32) {
    if x < 128 { w.push(x as u8); } else if x < 256 { w.push(0xcc); be(w, x as u64, 1); }
    else if x < 65536 { w.push(0xcd); be(w, x as u64, 2); } else { w.push(0xce); be(w, x as u64, 4); }
}
fn mp_uint_get(r: &mut Reader<'_>) -> R<u32> {
    let tag = r.byte()?; if tag < 128 { return Ok(tag as u32); }
    let (width, min) = match tag { 0xcc => (1,128), 0xcd => (2,256), 0xce => (4,65536), _ => return Err(()) };
    let value = r.be(width)? as u32; if value < min { Err(()) } else { Ok(value) }
}
fn mp_text_put(w: &mut Vec<u8>, n: usize) {
    if n < 32 { w.push(0xa0 | n as u8); } else if n < 256 { w.push(0xd9); be(w,n as u64,1); }
    else if n < 65536 { w.push(0xda); be(w,n as u64,2); } else { w.push(0xdb); be(w,n as u64,4); }
}
fn mp_text_get(r: &mut Reader<'_>) -> R<usize> {
    let tag = r.byte()?; if (0xa0..=0xbf).contains(&tag) { return Ok((tag & 31) as usize); }
    let (width,min) = match tag { 0xd9 => (1,32), 0xda => (2,256), 0xdb => (4,65536), _ => return Err(()) };
    let value = r.be(width)? as usize; if value < min { Err(()) } else { Ok(value) }
}
fn cb_put(w: &mut Vec<u8>, major: u8, x: u32) {
    if x < 24 { w.push(major*32+x as u8); } else if x < 256 { w.push(major*32+24); be(w,x as u64,1); }
    else if x < 65536 { w.push(major*32+25); be(w,x as u64,2); } else { w.push(major*32+26); be(w,x as u64,4); }
}
fn cb_get(r: &mut Reader<'_>, major: u8) -> R<u32> {
    let tag = r.byte()?; if tag >> 5 != major { return Err(()); } let x = tag & 31;
    if x < 24 { return Ok(x as u32); }
    let (width,min) = match x { 24 => (1,24), 25 => (2,256), 26 => (4,65536), _ => return Err(()) };
    let value = r.be(width)? as u32; if value < min { Err(()) } else { Ok(value) }
}
const MASK: [u8;4] = [0x12,0x34,0x56,0x78];
fn encode(fmt: &str, data: &[u8]) -> R<Vec<u8>> {
    let mut r = Reader::new(data); let mut w = Vec::new();
    while !r.done() {
        let start = r.pos; let v = raw_get(&mut r)?;
        match fmt {
            "protobuf" => {
                let mut b=Vec::new(); let mut p=Vec::new(); for &x in &v.values { var_put(&mut p,x); }
                b.push(8); var_put(&mut b,v.id); b.push(18); var_put(&mut b,u32::try_from(v.text.len()).map_err(|_| ())?);
                b.extend_from_slice(v.text); b.push(26); var_put(&mut b,p.len() as u32); b.extend_from_slice(&p);
                var_put(&mut w,u32::try_from(b.len()).map_err(|_| ())?); w.extend_from_slice(&b);
            },
            "msgpack" => { w.extend_from_slice(b"\x83\xa2id"); mp_uint_put(&mut w,v.id); w.extend_from_slice(b"\xa4text");
                mp_text_put(&mut w,v.text.len()); w.extend_from_slice(v.text); w.extend_from_slice(b"\xa6values\x93");
                for &x in &v.values { mp_uint_put(&mut w,x); } },
            "cbor" => { w.extend_from_slice(b"\xa3\x62id"); cb_put(&mut w,0,v.id); w.extend_from_slice(b"\x64text");
                cb_put(&mut w,3,v.text.len() as u32); w.extend_from_slice(v.text); w.extend_from_slice(b"\x66values\x83");
                for &x in &v.values { cb_put(&mut w,0,x); } },
            "websocket" => { let n=r.pos-start; w.push(0x82);
                if n<126 { w.push(0x80|n as u8); } else if n<=65535 { w.push(0xfe); be(&mut w,n as u64,2); }
                else { w.push(0xff); be(&mut w,n as u64,8); } w.extend_from_slice(&MASK);
                for i in 0..n { w.push(data[start+i]^MASK[i&3]); } },
            _ => return Err(())
        }
    } Ok(w)
}
fn decode(fmt: &str, data: &[u8]) -> R<Vec<u8>> {
    let mut r=Reader::new(data); let mut w=Vec::new();
    while !r.done() {
        let record = match fmt {
            "protobuf" => { let len=r.var()? as usize; let mut b=Reader::new(r.take(len)?); b.expect(b"\x08")?;
                let id=b.var()?; b.expect(b"\x12")?; let n=b.var()? as usize; let text=b.take(n)?;
                std::str::from_utf8(text).map_err(|_| ())?; b.expect(b"\x1a")?; let n=b.var()? as usize;
                let mut p=Reader::new(b.take(n)?); let values=[p.var()?,p.var()?,p.var()?];
                if !b.done() || !p.done() { return Err(()); } Record{id,text,values} },
            "msgpack" => { r.expect(b"\x83\xa2id")?; let id=mp_uint_get(&mut r)?; r.expect(b"\xa4text")?;
                let n=mp_text_get(&mut r)?; let text=r.take(n)?; std::str::from_utf8(text).map_err(|_| ())?;
                r.expect(b"\xa6values\x93")?; let values=[mp_uint_get(&mut r)?,mp_uint_get(&mut r)?,mp_uint_get(&mut r)?];
                Record{id,text,values} },
            "cbor" => { r.expect(b"\xa3\x62id")?; let id=cb_get(&mut r,0)?; r.expect(b"\x64text")?;
                let n=cb_get(&mut r,3)? as usize; let text=r.take(n)?; std::str::from_utf8(text).map_err(|_| ())?;
                r.expect(b"\x66values\x83")?; let values=[cb_get(&mut r,0)?,cb_get(&mut r,0)?,cb_get(&mut r,0)?];
                Record{id,text,values} },
            "websocket" => { r.expect(b"\x82")?; let tag=r.byte()?; if tag&128==0 { return Err(()); }
                let mut n=u64::from(tag&127); if n==126 { n=r.be(2)?; if n<126 { return Err(()); } }
                else if n==127 { n=r.be(8)?; if n<65536 || n>>63!=0 { return Err(()); } }
                let mask=r.take(4)?; let len=usize::try_from(n).map_err(|_| ())?; let data=r.take(len)?;
                let raw: Vec<u8>=data.iter().enumerate().map(|(i,b)| *b ^ mask[i&3]).collect();
                let mut b=Reader::new(&raw); let v=raw_get(&mut b)?; if !b.done() { return Err(()); }
                raw_put(&mut w,&v); continue },
            _ => return Err(())
        };
        raw_put(&mut w,&record);
    } Ok(w)
}
fn main() {
    let args: Vec<String>=env::args().collect(); if args.len()!=7 { process::exit(2); }
    let fmt=&args[1]; let mode=&args[2];
    if !["protobuf","msgpack","cbor","websocket"].contains(&fmt.as_str()) || !["encode","decode"].contains(&mode.as_str()) { process::exit(2); }
    let data=fs::read(&args[3]).unwrap_or_else(|_| process::exit(2)); let reject=args[4]=="-";
    let expected=if reject { Vec::new() } else { fs::read(&args[4]).unwrap_or_else(|_| process::exit(2)) };
    let parse=|s: &str| s.parse::<usize>().ok().filter(|x| *x<=10000).unwrap_or_else(|| process::exit(2));
    let samples=parse(&args[5]); let warmup=parse(&args[6]); if samples==0 { process::exit(2); }
    let mut times=Vec::new(); for i in 0..samples+warmup { let start=Instant::now();
        let result=if mode=="encode" { encode(fmt,&data) } else { decode(fmt,&data) }; let elapsed=start.elapsed().as_nanos();
        if reject { if result.is_ok() { process::exit(1); } } else if result.as_ref().map(|v| v.as_slice()) != Ok(expected.as_slice()) { process::exit(1); }
        if i>=warmup { times.push(elapsed.to_string()); }
    }
    if reject { println!("{{\"rejected\":true}}"); } else { println!("{{\"ns_per_step\":[{}]}}",times.join(",")); }
}
