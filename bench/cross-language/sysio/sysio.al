// agentlang side of the sysio benchmark (see README.md). Launch paused with
// `--arg MODE ...`; the first step after `resume` starts the clock.
//
//   spawn CHILD COUNT INFLIGHT ROUNDS   start COUNT `CHILD exit i%251`, at most INFLIGHT at once
//   pipe-read CHILD BYTES ROUNDS        read BYTES from `CHILD source BYTES`, checksum them
//   pipe-write CHILD BYTES ROUNDS       write BYTES of the pattern to `CHILD sink`
//   fanin                               loopback TCP echo over one-shot poll watches
//   rpc                                 idle cell; the host answers the Unix NDJSON RPC
//
// Children have no readiness watch (DESIGN.md §10.6.22), so process modes request
// an immediate next step with `al_poll_wait(0)` while a child is in flight.
struct Child {
    unused: u8,
}

struct TcpListener {
    unused: u8,
}

struct TcpStream {
    unused: u8,
}

extern "C" fn al_clock_now_ns() caps [clock] -> u64;

extern "C" fn al_process_start(in path: Bytes, in argv: Bytes) caps [process] -> Handle<Child>;

extern "C" fn al_process_status(h: Handle<Child>) caps [process] -> i64;

extern "C" fn al_process_write(h: Handle<Child>, in data: Bytes, start: usize, count: usize) caps [process] -> i64;

extern "C" fn al_process_stdout(h: Handle<Child>, inout data: Bytes, start: usize, count: usize) caps [process] -> i64;

extern "C" fn al_process_close_stdin(h: Handle<Child>) caps [process] -> i64;

extern "C" fn al_process_close(h: Handle<Child>) caps [process] -> bool;

extern "C" fn al_tcp_listen(port: u16) caps [tcp] -> Handle<TcpListener>;

extern "C" fn al_tcp_port(listener: Handle<TcpListener>) caps [tcp] -> i64;

extern "C" fn al_tcp_accept(listener: Handle<TcpListener>) caps [tcp] -> Handle<TcpStream>;

extern "C" fn al_tcp_accept_error(listener: Handle<TcpListener>) caps [tcp] -> i64;

extern "C" fn al_tcp_read(stream: Handle<TcpStream>, inout data: Bytes, offset: usize, count: usize) caps [tcp] -> i64;

extern "C" fn al_tcp_write(stream: Handle<TcpStream>, in data: Bytes, offset: usize, count: usize) caps [tcp] -> i64;

extern "C" fn al_tcp_close_listener(listener: Handle<TcpListener>) caps [tcp] -> bool;

extern "C" fn al_tcp_close(stream: Handle<TcpStream>) caps [tcp] -> bool;

extern "C" fn al_poll_watch_tcp_listener(listener: Handle<TcpListener>, id: u64) caps [tcp] -> i64;

extern "C" fn al_poll_watch_tcp_read(stream: Handle<TcpStream>, id: u64) caps [tcp] -> i64;

extern "C" fn al_poll_watch_tcp_write(stream: Handle<TcpStream>, id: u64) caps [tcp] -> i64;

extern "C" fn al_poll_timer(id: u64, ms: u32) caps [poll] -> i64;

extern "C" fn al_poll_next() caps [poll] -> i64;

extern "C" fn al_poll_wait(ms: u32) caps [poll] -> void;

struct Round {
    count: u64,
    exit_sum: u64,
    bytes: u64,
    s1: u64,
    s2: u64,
    elapsed_ns: u64,
}

struct Slot {
    child: Option<Handle<Child>>,
    expected: u64,
    waiting: bool,
}

struct Peer {
    stream: Option<Handle<TcpStream>>,
    offset: usize,
    pending: usize,
}

struct Sysio {
    mode: u8, // 1 spawn, 2 pipe-read, 3 pipe-write, 4 rpc, 5 fanin
    running: bool, // the clock of the current round is running
    done: bool, // every round finished
    path: Bytes,
    argv: Bytes,
    count: u64,
    inflight: u64,
    rounds: u64,
    size: u64,
    round: u64,
    started_ns: u64,
    // spawn
    launched: u64,
    reaped: u64,
    live: u64,
    exit_sum: u64,
    busy_retries: u64,
    start_retries: u64,
    last_status: i64,
    pipe_restarts: u64,
    slots: [Slot; 16],
    // pipes
    child: Option<Handle<Child>>,
    stdin_closed: bool,
    eof: bool,
    moved: u64,
    s1: u64,
    s2: u64,
    buf: Bytes,
    pattern: Bytes,
    line_len: usize,
    results: [Round; 64],
    // fan-in
    port: i64,
    listener: Option<Handle<TcpListener>>,
    accept_armed: bool,
    active: u64,
    accepted: u64,
    echoed: u64,
    errors: u64,
    peers: [Peer; 255],
}

cell sysio {
    state: Sysio;
    caps: [args, clock, poll, process, tcp];
}

fn word_is(in b: Bytes, in expected: String) -> bool {
    let mut t = string_new();
    if !string_push_utf8(inout t, in b) {
        return false;
    }
    return string_eq(in t, in expected);
}

fn parse_u64(in b: Bytes) -> u64 {
    let n = bytes_len(in b);
    assert n > 0usize;
    let mut v: u64 = 0;
    for k in 0..n {
        let d = bytes_get(in b, k);
        assert d >= 48 && d <= 57;
        v = v * 10 + cast<u64>(d - 48);
    }
    return v;
}

fn arg_u64(i: usize) caps [args] -> u64 {
    let b = arg(i);
    return parse_u64(in b);
}

fn push_word(inout b: Bytes, in w: Bytes) -> void {
    for k in 0..bytes_len(in w) {
        bytes_push(inout b, bytes_get(in w, k));
    }
    bytes_push(inout b, 0);
}

fn push_decimal(inout b: Bytes, value: u64) -> void {
    let mut digits = [0u8; 20];
    let mut n = 0usize;
    let mut v = value;
    if v == 0 {
        digits[0] = 48;
        n = 1;
    }
    while v > 0 {
        digits[n] = cast<u8>(v % 10) + 48;
        v = v / 10;
        n += 1;
    }
    while n > 0usize {
        n -= 1;
        bytes_push(inout b, digits[n]);
    }
    bytes_push(inout b, 0);
}

fn zeros(n: usize) -> Bytes {
    let mut b = bytes_new();
    for _i in 0..n {
        bytes_push(inout b, 0);
    }
    return move b;
}

fn pattern_buffer() -> Bytes {
    let mut b = bytes_new();
    for i in 0..65536usize + 251 {
        bytes_push(inout b, cast<u8>((i * 167 + 13) % 251));
    }
    return move b;
}

fn sysio.init() caps [args, tcp] -> Sysio {
    let word = arg(0);
    let mut mode: u8 = 0;
    let mut count: u64 = 0;
    let mut inflight: u64 = 0;
    let mut rounds: u64 = 0;
    let mut size: u64 = 0;
    let mut path = bytes_new();
    if word_is(in word, in string_from("spawn")) {
        assert arg_count() == 5usize;
        mode = 1;
        path = arg(1);
        count = arg_u64(2);
        inflight = arg_u64(3);
        rounds = arg_u64(4);
        assert inflight >= 1 && inflight <= 16;
    } else if word_is(in word, in string_from("pipe-read")) || word_is(
        in word,
        in string_from("pipe-write"),
    ) {
        assert arg_count() == 4usize;
        mode = 3;
        if word_is(in word, in string_from("pipe-read")) {
            mode = 2;
        }
        path = arg(1);
        size = arg_u64(2);
        rounds = arg_u64(3);
    } else if word_is(in word, in string_from("rpc")) {
        assert arg_count() == 1usize;
        mode = 4;
    } else {
        assert word_is(in word, in string_from("fanin"));
        assert arg_count() == 1usize;
        mode = 5;
    }
    assert rounds <= 64;
    let mut port: i64 = 0;
    let mut listener: Option<Handle<TcpListener>> = None;
    let mut buf = bytes_new();
    let mut pattern = bytes_new();
    if mode == 5 {
        let l = al_tcp_listen(0);
        port = al_tcp_port(l);
        assert port > 0;
        assert al_poll_watch_tcp_listener(l, 256) == 0;
        listener = Some(l);
        buf = zeros(255usize * 4096usize);
    } else if mode == 2 {
        buf = zeros(65536usize);
    } else if mode == 3 {
        buf = zeros(128);
        pattern = pattern_buffer();
    }
    let none_round = Round { count: 0, exit_sum: 0, bytes: 0, s1: 0, s2: 0, elapsed_ns: 0 };
    return Sysio {
        mode: mode,
        running: false,
        done: false,
        path: move path,
        argv: bytes_new(),
        count: count,
        inflight: inflight,
        rounds: rounds,
        size: size,
        round: 0,
        started_ns: 0,
        launched: 0,
        reaped: 0,
        live: 0,
        exit_sum: 0,
        busy_retries: 0,
        start_retries: 0,
        last_status: 0,
        pipe_restarts: 0,
        slots: [Slot { child: None, expected: 0, waiting: false }; 16],
        child: None,
        stdin_closed: false,
        eof: false,
        moved: 0,
        s1: 0,
        s2: 0,
        buf: move buf,
        pattern: move pattern,
        line_len: 0,
        results: [none_round; 64],
        port: port,
        listener: listener,
        accept_armed: mode == 5,
        active: 0,
        accepted: 0,
        echoed: 0,
        errors: 0,
        peers: [Peer { stream: None, offset: 0, pending: 0 }; 255],
    };
}

// ---- process modes ----------------------------------------------------------
// A start can fail before the broker sees it (its listen backlog is full) or be
// refused with -EBUSY until the broker reaps an earlier monitor process. Both are
// retried on a later step and counted.
fn try_start(inout s: Sysio) caps [process] -> Option<Handle<Child>> {
    let h = al_process_start(in s.path, in s.argv);
    if al_process_status(h) == -9 {
        s.start_retries += 1;
        return None;
    }
    return Some(h);
}

// The broker answers a full table with -EBUSY and then closes the connection
// without reading the request, so the refusal can also arrive as -ECONNRESET or
// as a connection closed without a reply (-EPIPE).
fn refused(status: i64) -> bool {
    return status == -16 || status == -104 || status == -32;
}

fn exit_argv(inout s: Sysio, code: u64) -> void {
    bytes_clear(inout s.argv);
    push_word(inout s.argv, in string_to_bytes(in string_from("exit")));
    push_decimal(inout s.argv, code);
}

fn finish_round(inout s: Sysio, count: u64, exit_sum: u64, bytes: u64) caps [clock] -> void {
    let elapsed = al_clock_now_ns() - s.started_ns;
    let r = cast<usize>(s.round);
    s.results[r] = Round {
        count: count,
        exit_sum: exit_sum,
        bytes: bytes,
        s1: s.s1,
        s2: s.s2,
        elapsed_ns: elapsed,
    };
    s.round += 1;
    s.running = false;
    if s.round == s.rounds {
        s.done = true;
    }
}

fn spawn_step(inout s: Sysio) caps [clock, process] -> void {
    for i in 0..16usize {
        match s.slots[i].child {
            Some(h) => {
                let st = al_process_status(h);
                if refused(st) {
                    assert al_process_close(h);
                    s.slots[i].child = None;
                    s.slots[i].waiting = true;
                    s.busy_retries += 1;
                } else if st != -115 && st != 0 {
                    s.last_status = st;
                    assert st >= 1 && st <= 256; // normal exit; signals and launch errors fail
                    let code = cast<u64>(st - 1);
                    assert code == s.slots[i].expected;
                    s.exit_sum += code;
                    assert al_process_close(h);
                    s.slots[i].child = None;
                    s.live -= 1;
                    s.reaped += 1;
                }
            },
            None => {},
        }
    }
    for i in 0..16usize {
        if !s.slots[i].waiting && s.launched < s.count && s.live < s.inflight {
            match s.slots[i].child {
                Some(_busy) => {},
                None => {
                    s.slots[i] = Slot { child: None, expected: s.launched % 251, waiting: true };
                    s.launched += 1;
                    s.live += 1;
                },
            }
        }
        if s.slots[i].waiting {
            exit_argv(inout s, s.slots[i].expected);
            let started = try_start(inout s);
            match started {
                Some(h) => {
                    s.slots[i].child = Some(h);
                    s.slots[i].waiting = false;
                },
                None => {},
            }
        }
    }
    if s.reaped == s.count {
        finish_round(inout s, s.count, s.exit_sum, 0);
        s.launched = 0;
        s.reaped = 0;
        s.exit_sum = 0;
    }
}

fn start_pipe_child(inout s: Sysio) caps [process] -> void {
    bytes_clear(inout s.argv);
    if s.mode == 2 {
        push_word(inout s.argv, in string_to_bytes(in string_from("source")));
        push_decimal(inout s.argv, s.size);
    } else {
        push_word(inout s.argv, in string_to_bytes(in string_from("sink")));
    }
    s.child = try_start(inout s);
    s.stdin_closed = false;
    s.eof = false;
    s.moved = 0;
    s.s1 = 0;
    s.s2 = 0;
    s.line_len = 0;
}

fn close_stdin(inout s: Sysio, h: Handle<Child>) caps [process] -> void {
    if !s.stdin_closed {
        let r = al_process_close_stdin(h);
        if r != -115 {
            assert r == 0;
            s.stdin_closed = true;
        }
    }
}

fn pipe_read_step(inout s: Sysio, h: Handle<Child>) caps [process] -> void {
    close_stdin(inout s, h);
    let mut a = s.s1;
    let mut b = s.s2;
    while !s.eof {
        let n = al_process_stdout(h, inout s.buf, 0, 65536usize);
        if n == -115 || n == -11 || n == -4 {
            break;
        }
        assert n >= 0;
        if n == 0 {
            s.eof = true;
        } else {
            let count = cast<usize>(n);
            for k in 0..count {
                a += cast<u64>(bytes_get(in s.buf, k));
                b += a;
            }
            s.moved += cast<u64>(n);
        }
    }
    s.s1 = a;
    s.s2 = b;
}

fn parse_field(in b: Bytes, inout at: usize, end: usize, stop: u8) -> u64 {
    let mut v: u64 = 0;
    let begin = at;
    while at < end && bytes_get(in b, at) != stop {
        let d = bytes_get(in b, at);
        assert d >= 48 && d <= 57;
        v = v * 10 + cast<u64>(d - 48);
        at += 1;
    }
    assert at > begin && at < end;
    at += 1;
    return v;
}

fn pipe_write_step(inout s: Sysio, h: Handle<Child>) caps [process] -> void {
    while s.moved < s.size {
        let left = s.size - s.moved;
        let mut n = 65536usize;
        if left < cast<u64>(n) {
            n = cast<usize>(left);
        }
        let w = al_process_write(h, in s.pattern, cast<usize>(s.moved % 251), n);
        if w == -115 || w == -11 || w == -4 {
            return;
        }
        assert w > 0;
        s.moved += cast<u64>(w);
    }
    close_stdin(inout s, h);
    if !s.stdin_closed {
        return;
    }
    while !s.eof {
        let room = bytes_len(in s.buf) - s.line_len;
        assert room > 0usize;
        let n = al_process_stdout(h, inout s.buf, s.line_len, room);
        if n == -11 || n == -4 {
            return;
        }
        assert n >= 0;
        if n == 0 {
            s.eof = true;
        } else {
            s.line_len += cast<usize>(n);
        }
    }
    let mut at = 0usize;
    let count = parse_field(in s.buf, inout at, s.line_len, 32);
    let a = parse_field(in s.buf, inout at, s.line_len, 32);
    let b = parse_field(in s.buf, inout at, s.line_len, 10);
    assert at == s.line_len;
    assert count == s.size;
    s.s1 = a;
    s.s2 = b;
}

// A refusal, or a broker connection that closes without the exit status after a
// complete stream, restarts the round with a fresh clock; `pipe_restarts` counts it.
fn restart_pipe(inout s: Sysio, h: Handle<Child>, status: i64) caps [process] -> void {
    s.last_status = status;
    assert al_process_close(h);
    s.child = None;
    s.running = false;
    s.pipe_restarts += 1;
}

fn pipe_step(inout s: Sysio) caps [clock, process] -> void {
    match s.child {
        None => {
            start_pipe_child(inout s);
        },
        Some(_h) => {},
    }
    match s.child {
        Some(h) => {
            let early = al_process_status(h);
            if refused(early) {
                restart_pipe(inout s, h, early);
                return;
            }
            if s.mode == 2 {
                pipe_read_step(inout s, h);
            } else {
                pipe_write_step(inout s, h);
            }
            if s.eof {
                let st = al_process_status(h);
                if refused(st) {
                    restart_pipe(inout s, h, st);
                } else if st != -115 && st != 0 {
                    s.last_status = st;
                    assert st == 1; // exit status 0
                    assert al_process_close(h);
                    s.child = None;
                    let mut bytes = s.size;
                    if s.mode == 2 {
                        bytes = s.moved;
                    }
                    finish_round(inout s, 1, 0, bytes);
                }
            }
        },
        None => {},
    }
}

// ---- fan-in -------------------------------------------------------------------
fn retry_io(status: i64) -> bool {
    return status == -11 || status == -4;
}

fn accept_peers(inout s: Sysio, l: Handle<TcpListener>) caps [tcp, poll] -> void {
    s.accept_armed = false;
    let mut slot = 0usize;
    while s.active < cast<u64>(255usize) {
        let stream = al_tcp_accept(l);
        let error = al_tcp_accept_error(l);
        if error != 0 {
            if retry_io(error) {
                break;
            }
            // A readable listener can keep failing to accept, e.g. at the fd limit.
            s.errors += 1;
            assert al_poll_timer(256, 100) == 0;
            s.accept_armed = true;
            return;
        }
        let mut placed = false;
        while !placed {
            assert slot < 255usize;
            match s.peers[slot].stream {
                Some(_open) => {
                    slot += 1;
                },
                None => {
                    s.peers[slot] = Peer { stream: Some(stream), offset: 0, pending: 0 };
                    assert al_poll_watch_tcp_read(stream, cast<u64>(slot) + 1) == 0;
                    placed = true;
                },
            }
        }
        s.active += 1;
        s.accepted += 1;
    }
    // Leave queued connections in the kernel while every peer slot is in use.
    if s.active < cast<u64>(255usize) {
        assert al_poll_watch_tcp_listener(l, 256) == 0;
        s.accept_armed = true;
    }
}

// One read and one write at most; no new read until the previous bytes have drained.
fn echo_ready(inout s: Sysio, i: usize, stream: Handle<TcpStream>) caps [tcp] -> i64 {
    let id = cast<u64>(i) + 1;
    let base = i * 4096usize;
    if s.peers[i].pending == 0usize {
        let count = al_tcp_read(stream, inout s.buf, base, 4096usize);
        if retry_io(count) {
            assert al_poll_watch_tcp_read(stream, id) == 0;
            return 1;
        }
        if count <= 0 {
            return count;
        }
        s.peers[i].offset = base;
        s.peers[i].pending = cast<usize>(count);
        s.echoed += cast<u64>(count);
    }
    let count = al_tcp_write(stream, in s.buf, s.peers[i].offset, s.peers[i].pending);
    if count > 0 {
        s.peers[i].offset += cast<usize>(count);
        s.peers[i].pending -= cast<usize>(count);
    } else if count < 0 && !retry_io(count) {
        return count;
    }
    if s.peers[i].pending == 0usize {
        assert al_poll_watch_tcp_read(stream, id) == 0;
    } else {
        assert al_poll_watch_tcp_write(stream, id) == 0;
    }
    return 1;
}

fn fanin_step(inout s: Sysio) caps [tcp, poll] -> void {
    // Take all ready IDs before rearming any, so the lowest ID cannot starve the others.
    let mut ready = [false; 256];
    let mut id = al_poll_next();
    while id > 0 {
        ready[cast<usize>(id - 1)] = true;
        id = al_poll_next();
    }
    assert id == 0;
    for i in 0..255usize {
        if ready[i] {
            match s.peers[i].stream {
                Some(stream) => {
                    let status = echo_ready(inout s, i, stream);
                    if status <= 0 {
                        assert al_tcp_close(stream);
                        s.peers[i] = Peer { stream: None, offset: 0, pending: 0 };
                        s.active -= 1;
                        if status < 0 {
                            s.errors += 1;
                        }
                    }
                },
                None => {
                    assert false;
                },
            }
        }
    }
    match s.listener {
        Some(l) => {
            if ready[255usize] || !s.accept_armed && s.active < cast<u64>(255usize) {
                accept_peers(inout s, l);
            }
        },
        None => {},
    }
}

fn sysio.step(inout s: Sysio, _dt: f64) caps [clock, poll, process, tcp] -> void {
    if s.mode == 5 {
        fanin_step(inout s);
        al_poll_wait(60000);
        return;
    }
    if s.mode == 4 || s.done {
        al_poll_wait(60000);
        return;
    }
    if !s.running {
        s.running = true;
        s.started_ns = al_clock_now_ns();
    }
    if s.mode == 1 {
        spawn_step(inout s);
    } else {
        pipe_step(inout s);
    }
    if s.done {
        al_poll_wait(60000);
    } else {
        al_poll_wait(0);
    }
}

fn sysio.destroy(inout s: Sysio) caps [process, tcp] -> void {
    for i in 0..16usize {
        match s.slots[i].child {
            Some(h) => {
                al_process_close(h);
            },
            None => {},
        }
    }
    match s.child {
        Some(h) => {
            al_process_close(h);
        },
        None => {},
    }
    for i in 0..255usize {
        match s.peers[i].stream {
            Some(stream) => {
                al_tcp_close(stream);
            },
            None => {},
        }
    }
    match s.listener {
        Some(l) => {
            al_tcp_close_listener(l);
        },
        None => {},
    }
}
