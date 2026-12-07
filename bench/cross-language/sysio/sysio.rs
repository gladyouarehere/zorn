//! Rust reference for the sysio benchmark; protocol in README.md.
//!
//! Standard library only. The servers use one thread with poll(2), declared
//! below through a minimal libc FFI, as are the listen(2) calls that raise the
//! listener backlogs.
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString, c_int, c_short, c_ulong};
use std::fmt::Display;
use std::io::{self, BufRead, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::{self, Child, Command, Stdio};
use std::time::Instant;

const CHUNK: usize = 65536;
const PERIOD: usize = 251;
const MAX_CONNS: usize = 1024;
const LINE_LIMIT: usize = 1 << 20;
const CONTROL_LIMIT: usize = 256;
const BACKLOG: c_int = 1024;

fn die(msg: impl Display) -> ! {
    eprintln!("sysio-rust: {msg}");
    process::exit(1);
}

fn parse_u64(s: &OsStr) -> u64 {
    s.to_str()
        .and_then(|t| t.parse().ok())
        .unwrap_or_else(|| die(format_args!("invalid number: {}", s.to_string_lossy())))
}

// ---- control channel ----------------------------------------------------------

fn say(line: &str) {
    let mut out = io::stdout().lock();
    if let Err(e) = writeln!(out, "{line}").and_then(|()| out.flush()) {
        die(format_args!("write stdout: {e}"));
    }
}

/// Reads one control line without its newline; `None` at EOF.
fn read_command() -> Option<String> {
    let mut line = String::new();
    match io::stdin().lock().read_line(&mut line) {
        Ok(0) => None,
        Ok(_) => Some(line.trim_end_matches('\n').to_owned()),
        Err(e) => die(format_args!("read stdin: {e}")),
    }
}

fn await_go() {
    say("READY");
    if read_command().as_deref() != Some("go") {
        die("expected go");
    }
}

fn await_exit() {
    while let Some(line) = read_command() {
        if line == "exit" {
            return;
        }
    }
}

// ---- children -------------------------------------------------------------------

/// Starts CHILD with argv[0] = CHILD (no PATH lookup for an absolute path), an
/// empty environment and three new pipes. std opens every descriptor close-on-exec,
/// so the child inherits nothing else.
fn start_child(path: &OsStr, args: &[&str]) -> Child {
    Command::new(path)
        .args(args)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| die(format_args!("spawn: {e}")))
}

/// Waits for the child, closes its pipes and returns its exit status.
fn reap(mut child: Child) -> i32 {
    let status = child.wait().unwrap_or_else(|e| die(format_args!("wait: {e}")));
    drop(child); // closes the stdout and stderr read ends (wait already closed stdin)
    status.code().unwrap_or_else(|| die("child terminated by a signal"))
}

fn report_rounds(rounds: &[String]) {
    say(&format!("{{\"rounds\":[{}]}}", rounds.join(",")));
}

fn spawn_mode(path: &OsStr, count: u64, inflight: u64, rounds: u64) {
    if !(1..=64).contains(&inflight) {
        die("INFLIGHT must be 1..64");
    }
    let inflight = inflight as usize;
    let mut queue: VecDeque<(Child, i32)> = VecDeque::with_capacity(inflight);
    let mut results = Vec::new();
    await_go();
    for _ in 0..rounds {
        let mut exit_sum = 0u64;
        let mut next = 0u64;
        let start = Instant::now();
        while next < count || !queue.is_empty() {
            if next < count && queue.len() < inflight {
                let code = (next % PERIOD as u64) as i32;
                let mut child = start_child(path, &["exit", &code.to_string()]);
                drop(child.stdin.take());
                queue.push_back((child, code));
                next += 1;
                continue;
            }
            let (child, expected) = queue.pop_front().expect("a child is in flight");
            let code = reap(child);
            if code != expected {
                die(format_args!("child exited {code}, expected {expected}"));
            }
            exit_sum += code as u64;
        }
        let elapsed = start.elapsed().as_nanos();
        results.push(format!("{{\"count\":{count},\"exit_sum\":{exit_sum},\"elapsed_ns\":{elapsed}}}"));
    }
    report_rounds(&results);
    await_exit();
}

/// Checksum state of a pipe stream: `s1 += byte; s2 += s1`.
#[derive(Default)]
struct Sums {
    count: u64,
    s1: u64,
    s2: u64,
}

fn pipe_read_round(path: &OsStr, bytes: u64, buf: &mut [u8]) -> Sums {
    let mut child = start_child(path, &["source", &bytes.to_string()]);
    drop(child.stdin.take());
    let mut sums = Sums::default();
    let stdout = child.stdout.as_mut().expect("stdout is piped");
    loop {
        let n = match stdout.read(buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => die(format_args!("read: {e}")),
        };
        for &b in &buf[..n] {
            sums.s1 += u64::from(b);
            sums.s2 += sums.s1;
        }
        sums.count += n as u64;
    }
    if reap(child) != 0 {
        die("source failed");
    }
    sums
}

fn pipe_write_round(path: &OsStr, bytes: u64, pattern: &[u8]) -> Sums {
    let mut child = start_child(path, &["sink"]);
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let mut sent = 0u64;
    while sent < bytes {
        let n = (bytes - sent).min(CHUNK as u64) as usize;
        let offset = (sent % PERIOD as u64) as usize;
        match stdin.write(&pattern[offset..offset + n]) {
            Ok(0) => die("write: wrote nothing"),
            Ok(w) => sent += w as u64,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => die(format_args!("write: {e}")),
        }
    }
    drop(stdin);
    let mut reply = Vec::new();
    let stdout = child.stdout.as_mut().expect("stdout is piped");
    if let Err(e) = stdout.take(128).read_to_end(&mut reply) {
        die(format_args!("read: {e}"));
    }
    if reply.len() >= 128 {
        die("sink reply too long");
    }
    let fields: Option<Vec<u64>> = std::str::from_utf8(&reply)
        .ok()
        .and_then(|s| s.strip_suffix('\n'))
        .and_then(|s| s.split(' ').map(|f| f.parse().ok()).collect());
    let Some(&[count, s1, s2]) = fields.as_deref() else {
        die("bad sink reply");
    };
    if reap(child) != 0 {
        die("sink failed");
    }
    Sums { count, s1, s2 }
}

fn pipe_mode(path: &OsStr, write_side: bool, bytes: u64, rounds: u64) {
    let mut buf = vec![0u8; CHUNK + PERIOD];
    if write_side {
        for (i, b) in buf.iter_mut().enumerate() {
            *b = ((i * 167 + 13) % PERIOD) as u8;
        }
    }
    let mut results = Vec::new();
    await_go();
    for _ in 0..rounds {
        let start = Instant::now();
        let sums = if write_side {
            pipe_write_round(path, bytes, &buf)
        } else {
            pipe_read_round(path, bytes, &mut buf[..CHUNK])
        };
        let elapsed = start.elapsed().as_nanos();
        results.push(format!(
            "{{\"bytes\":{},\"s1\":{},\"s2\":{},\"elapsed_ns\":{elapsed}}}",
            sums.count, sums.s1, sums.s2
        ));
    }
    report_rounds(&results);
    await_exit();
}

// ---- poll(2) and listen(2) FFI ------------------------------------------------------

const POLLIN: c_short = 0x001;
const POLLOUT: c_short = 0x004;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: c_short,
    revents: c_short,
}

impl PollFd {
    fn new(fd: RawFd, events: c_short) -> Self {
        PollFd { fd, events, revents: 0 }
    }
}

unsafe extern "C" {
    // nfds_t is unsigned long on Linux.
    fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
    fn listen(fd: c_int, backlog: c_int) -> c_int;
}

/// Waits without a timeout until at least one descriptor is ready.
fn poll_wait(fds: &mut [PollFd]) {
    loop {
        // SAFETY: `fds` is an exclusively borrowed array of `fds.len()` pollfd structs.
        if unsafe { poll(fds.as_mut_ptr(), fds.len() as c_ulong, -1) } >= 0 {
            return;
        }
        let e = io::Error::last_os_error();
        if e.kind() != ErrorKind::Interrupted {
            die(format_args!("poll: {e}"));
        }
    }
}

/// std listens with a backlog of 128 (TCP) or SOMAXCONN (Unix). Calling listen(2)
/// again on the listening socket sets the backlog on Linux; this sets it to 1,024.
fn set_backlog(listener: &impl AsRawFd) {
    // SAFETY: the descriptor belongs to a live listener borrowed for the call.
    if unsafe { listen(listener.as_raw_fd(), BACKLOG) } < 0 {
        die(format_args!("listen: {}", io::Error::last_os_error()));
    }
}

// ---- servers ---------------------------------------------------------------------

trait Listener: AsRawFd {
    type Stream: Read + Write + AsRawFd;
    /// Accepts one pending connection as a nonblocking stream.
    fn accept_stream(&self) -> io::Result<Self::Stream>;
}

impl Listener for TcpListener {
    type Stream = TcpStream;
    fn accept_stream(&self) -> io::Result<TcpStream> {
        let (stream, _) = self.accept()?;
        stream.set_nonblocking(true)?;
        Ok(stream)
    }
}

impl Listener for UnixListener {
    type Stream = UnixStream;
    fn accept_stream(&self) -> io::Result<UnixStream> {
        let (stream, _) = self.accept()?;
        stream.set_nonblocking(true)?;
        Ok(stream)
    }
}

struct Conn<S> {
    stream: S,
    input: Vec<u8>,
    out: Vec<u8>,
    out_off: usize,
}

impl<S: Write> Conn<S> {
    fn new(stream: S) -> Self {
        Conn { stream, input: Vec::new(), out: Vec::new(), out_off: 0 }
    }

    fn pending(&self) -> bool {
        self.out_off < self.out.len()
    }

    /// Writes pending output until done or the socket is full. Returns false
    /// when the connection must be dropped.
    fn flush(&mut self) -> bool {
        while self.pending() {
            match self.stream.write(&self.out[self.out_off..]) {
                Ok(0) => return false,
                Ok(n) => self.out_off += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => return true,
                Err(_) => return false,
            }
        }
        self.out.clear();
        self.out_off = 0;
        true
    }
}

trait Service {
    /// Handles a readable connection that has no pending output. Returns false
    /// when the connection must be dropped.
    fn readable<S: Read + Write>(&mut self, conn: &mut Conn<S>) -> bool;
    /// The reply to the `stats` command.
    fn stats(&self, accepted: u64) -> String;
}

/// Buffered control input from stdin, read only when poll reports it readable.
#[derive(Default)]
struct Control {
    buf: Vec<u8>,
}

impl Control {
    /// Reads the available input. Returns false at EOF.
    fn fill(&mut self) -> bool {
        let mut stdin = io::stdin().lock();
        // The internal buffer is always drained, so fill_buf reads exactly once
        // and nothing stays hidden from poll.
        let n = match stdin.fill_buf() {
            Ok(data) => {
                self.buf.extend_from_slice(data);
                data.len()
            }
            Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => return true,
            Err(e) => die(format_args!("read stdin: {e}")),
        };
        stdin.consume(n);
        n > 0
    }

    fn next_line(&mut self) -> Option<Vec<u8>> {
        let nl = self.buf.iter().position(|&b| b == b'\n');
        match nl {
            Some(nl) => {
                let mut line: Vec<u8> = self.buf.drain(..=nl).collect();
                line.pop();
                Some(line)
            }
            None if self.buf.len() >= CONTROL_LIMIT => die("control line too long"),
            None => None,
        }
    }
}

fn accept_all<L: Listener>(listener: &L, conns: &mut Vec<Conn<L::Stream>>) -> u64 {
    let mut accepted = 0;
    loop {
        match listener.accept_stream() {
            Ok(stream) => {
                if conns.len() == MAX_CONNS {
                    die("too many connections");
                }
                conns.push(Conn::new(stream));
                accepted += 1;
            }
            Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::ConnectionAborted) => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => return accepted,
            Err(e) => die(format_args!("accept: {e}")),
        }
    }
}

/// Serves `listener` and stdin from one poll loop until `exit` or EOF on stdin,
/// then closes every socket.
fn serve<L: Listener>(listener: L, service: &mut impl Service) {
    let mut conns: Vec<Conn<L::Stream>> = Vec::new();
    let mut fds: Vec<PollFd> = Vec::with_capacity(2 + MAX_CONNS);
    let mut control = Control::default();
    let mut accepted = 0u64;
    loop {
        fds.clear();
        fds.push(PollFd::new(0, POLLIN));
        fds.push(PollFd::new(listener.as_raw_fd(), POLLIN));
        fds.extend(conns.iter().map(|c| {
            PollFd::new(c.stream.as_raw_fd(), if c.pending() { POLLOUT } else { POLLIN })
        }));
        poll_wait(&mut fds);
        // Backwards, so that swap_remove only moves an already handled connection.
        for i in (0..conns.len()).rev() {
            if fds[2 + i].revents == 0 {
                continue;
            }
            let conn = &mut conns[i];
            let keep = if conn.pending() { conn.flush() } else { service.readable(conn) };
            if !keep {
                conns.swap_remove(i);
            }
        }
        if fds[1].revents != 0 {
            accepted += accept_all(&listener, &mut conns);
        }
        if fds[0].revents != 0 {
            let mut open = control.fill();
            while let Some(line) = control.next_line() {
                match line.as_slice() {
                    b"stats" => say(&service.stats(accepted)),
                    b"exit" => open = false,
                    other => die(format_args!("unknown command: {}", String::from_utf8_lossy(other))),
                }
            }
            if !open {
                break;
            }
        }
    }
    drop(conns);
    drop(listener);
}

// ---- fan-in echo ---------------------------------------------------------------------

struct Echo {
    echoed: u64,
    buf: Vec<u8>,
}

impl Service for Echo {
    fn readable<S: Read + Write>(&mut self, conn: &mut Conn<S>) -> bool {
        loop {
            match conn.stream.read(&mut self.buf) {
                Ok(0) => return false,
                Ok(n) => {
                    self.echoed += n as u64;
                    conn.out.extend_from_slice(&self.buf[..n]);
                    return conn.flush();
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => return true,
                Err(_) => return false,
            }
        }
    }

    fn stats(&self, accepted: u64) -> String {
        format!("{{\"connections\":{accepted},\"bytes\":{}}}", self.echoed)
    }
}

fn fanin_mode() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| die(format_args!("listen: {e}")));
    set_backlog(&listener);
    let port = match listener.set_nonblocking(true).and_then(|()| listener.local_addr()) {
        Ok(addr) => addr.port(),
        Err(e) => die(format_args!("listen: {e}")),
    };
    say(&format!("READY {port}"));
    serve(listener, &mut Echo { echoed: 0, buf: vec![0; CHUNK] });
}

// ---- minimal JSON request parsing ------------------------------------------------------

struct Json<'a> {
    s: &'a [u8],
    p: usize,
}

type Member<'m, 'a> = &'m mut dyn FnMut(&mut Json<'a>, &'a [u8]) -> bool;

impl<'a> Json<'a> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.p).copied()
    }

    fn eat(&mut self, b: u8) -> bool {
        let hit = self.peek() == Some(b);
        if hit {
            self.p += 1;
        }
        hit
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.p += 1;
        }
    }

    /// Parses a string and returns its raw source text, quotes included.
    fn string(&mut self) -> Option<&'a [u8]> {
        self.ws();
        let start = self.p;
        if !self.eat(b'"') {
            return None;
        }
        loop {
            match self.peek()? {
                b'"' => {
                    self.p += 1;
                    return Some(&self.s[start..self.p]);
                }
                c if c < 0x20 => return None,
                b'\\' => {
                    self.p += 1;
                    match self.peek()? {
                        b'u' => {
                            for _ in 0..4 {
                                self.p += 1;
                                if !self.peek()?.is_ascii_hexdigit() {
                                    return None;
                                }
                            }
                        }
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {}
                        _ => return None,
                    }
                    self.p += 1;
                }
                _ => self.p += 1,
            }
        }
    }

    /// Parses an object, handing each member's value to `member` with the raw key.
    fn object(&mut self, depth: u32, member: Member<'_, 'a>) -> bool {
        self.ws();
        if depth > 32 || !self.eat(b'{') {
            return false;
        }
        self.ws();
        if self.eat(b'}') {
            return true;
        }
        loop {
            let Some(key) = self.string() else { return false };
            self.ws();
            if !self.eat(b':') || !member(self, key) {
                return false;
            }
            self.ws();
            if !self.eat(b',') {
                return self.eat(b'}');
            }
        }
    }

    fn literal(&mut self, word: &[u8]) -> bool {
        let hit = self.s[self.p..].starts_with(word);
        if hit {
            self.p += word.len();
        }
        hit
    }

    fn value(&mut self, depth: u32) -> bool {
        self.ws();
        if depth > 32 {
            return false;
        }
        match self.peek() {
            None => false,
            Some(b'{') => self.object(depth, &mut |j, _| j.value(depth + 1)),
            Some(b'"') => self.string().is_some(),
            Some(b'[') => {
                self.p += 1;
                self.ws();
                if self.eat(b']') {
                    return true;
                }
                loop {
                    if !self.value(depth + 1) {
                        return false;
                    }
                    self.ws();
                    if !self.eat(b',') {
                        return self.eat(b']');
                    }
                }
            }
            Some(b't') => self.literal(b"true"),
            Some(b'f') => self.literal(b"false"),
            Some(b'n') => self.literal(b"null"),
            Some(_) => {
                self.eat(b'-');
                if !matches!(self.peek(), Some(b'0'..=b'9')) {
                    return false;
                }
                while matches!(self.peek(), Some(b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')) {
                    self.p += 1;
                }
                true
            }
        }
    }
}

/// A valid request; strings are raw JSON source text, quotes included.
struct Request<'a> {
    id: &'a [u8],
    method: &'a [u8],
    path: Option<&'a [u8]>,
}

/// Parses one request line: a single object with `"v":1`, string `id` and
/// `method`, and an object `params` that may hold a string `path`.
fn parse_request(line: &[u8]) -> Option<Request<'_>> {
    let mut j = Json { s: line, p: 0 };
    let (mut id, mut method, mut path) = (None, None, None);
    let (mut v, mut has_params) = (false, false);
    let ok = j.object(0, &mut |j, key| match key {
        b"\"id\"" => j.string().map(|s| id = Some(s)).is_some(),
        b"\"method\"" => j.string().map(|s| method = Some(s)).is_some(),
        b"\"params\"" => {
            has_params = true;
            j.object(1, &mut |j, key| match key {
                b"\"path\"" => j.string().map(|s| path = Some(s)).is_some(),
                _ => j.value(2),
            })
        }
        b"\"v\"" => {
            j.ws();
            let start = j.p;
            if !j.value(1) {
                return false;
            }
            v = &j.s[start..j.p] == b"1";
            true
        }
        _ => j.value(1),
    });
    j.ws();
    if !ok || j.p != line.len() || !v || !has_params {
        return None;
    }
    Some(Request { id: id?, method: method?, path })
}

// ---- Unix RPC --------------------------------------------------------------------------

// type_hash of u8, identical in every agentlang program (DESIGN.md §8.7).
const STATE_RESULT: &[u8] = b"{\"type\":\"u8\",\"type_hash\":\
\"72f1b3ffb15d9f65887dc400266e5d186b402d393038ad59b1a2004253c247fe\",\"value\":4,\"truncated\":false}";
const BAD_REQUEST: &[u8] = b"{\"code\":\"E_BAD_REQUEST\",\"message\":\"invalid request\"}";
const PATH_INVALID: &[u8] = b"{\"code\":\"E_PATH_INVALID\",\"message\":\"unknown path\"}";
const UNKNOWN_METHOD: &[u8] = b"{\"code\":\"E_UNKNOWN_METHOD\",\"message\":\"unknown method\"}";

/// Appends one reply line: `Ok` carries a result object, `Err` an error object.
fn reply(out: &mut Vec<u8>, id: &[u8], outcome: Result<&[u8], &[u8]>) {
    out.extend_from_slice(b"{\"v\":1,\"id\":");
    out.extend_from_slice(id);
    let (head, body) = match outcome {
        Ok(result) => (&b",\"ok\":true,\"result\":"[..], result),
        Err(error) => (&b",\"ok\":false,\"error\":"[..], error),
    };
    out.extend_from_slice(head);
    out.extend_from_slice(body);
    out.extend_from_slice(b"}\n");
}

struct Rpc {
    requests: u64,
    ping_result: Vec<u8>,
    buf: Vec<u8>,
}

impl Rpc {
    fn respond(&mut self, line: &[u8], out: &mut Vec<u8>) {
        self.requests += 1;
        let Some(r) = parse_request(line) else {
            return reply(out, b"null", Err(BAD_REQUEST));
        };
        let outcome = match r.method {
            b"\"ping\"" => Ok(&self.ping_result[..]),
            b"\"state\"" if r.path == Some(b"\"mode\"") => Ok(STATE_RESULT),
            b"\"state\"" => Err(PATH_INVALID),
            _ => Err(UNKNOWN_METHOD),
        };
        reply(out, r.id, outcome);
    }
}

impl Service for Rpc {
    fn readable<S: Read + Write>(&mut self, conn: &mut Conn<S>) -> bool {
        loop {
            let room = (LINE_LIMIT + 1 - conn.input.len()).min(self.buf.len());
            let n = match conn.stream.read(&mut self.buf[..room]) {
                Ok(0) => return false,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => return false,
            };
            // Earlier bytes hold no newline, so only the new bytes are searched first.
            let mut search = conn.input.len();
            conn.input.extend_from_slice(&self.buf[..n]);
            let mut start = 0;
            while let Some(nl) = conn.input[search..].iter().position(|&b| b == b'\n') {
                let end = search + nl;
                self.respond(&conn.input[start..end], &mut conn.out);
                start = end + 1;
                search = start;
            }
            conn.input.drain(..start);
            if conn.input.len() > LINE_LIMIT {
                return false;
            }
            if !conn.out.is_empty() {
                break; // answer before reading more
            }
        }
        conn.flush()
    }

    fn stats(&self, _accepted: u64) -> String {
        format!("{{\"requests\":{}}}", self.requests)
    }
}

fn rpc_mode(path: &OsStr) {
    let path = Path::new(path);
    let listener = UnixListener::bind(path).unwrap_or_else(|e| die(format_args!("listen: {e}")));
    set_backlog(&listener);
    if let Err(e) = listener.set_nonblocking(true) {
        die(format_args!("listen: {e}"));
    }
    say("READY");
    let ping_result = format!(
        "{{\"pid\":{},\"cell_name\":\"sysio\",\"status\":\"running\",\"step_running_ms\":0,\"queued\":0}}",
        process::id()
    );
    let mut rpc = Rpc { requests: 0, ping_result: ping_result.into_bytes(), buf: vec![0; CHUNK] };
    serve(listener, &mut rpc);
    if let Err(e) = std::fs::remove_file(path) {
        die(format_args!("unlink: {e}"));
    }
}

fn main() {
    let args: Vec<OsString> = std::env::args_os().collect();
    match (args.get(1).and_then(|a| a.to_str()), args.len()) {
        (Some("spawn"), 6) => spawn_mode(&args[2], parse_u64(&args[3]), parse_u64(&args[4]), parse_u64(&args[5])),
        (Some("pipe-read"), 5) => pipe_mode(&args[2], false, parse_u64(&args[3]), parse_u64(&args[4])),
        (Some("pipe-write"), 5) => pipe_mode(&args[2], true, parse_u64(&args[3]), parse_u64(&args[4])),
        (Some("fanin"), 2) => fanin_mode(),
        (Some("rpc"), 3) => rpc_mode(&args[2]),
        _ => {
            eprintln!(
                "usage: sysio spawn CHILD COUNT INFLIGHT ROUNDS | pipe-read CHILD BYTES ROUNDS | \
                 pipe-write CHILD BYTES ROUNDS | fanin | rpc SOCKET"
            );
            process::exit(2);
        }
    }
}
