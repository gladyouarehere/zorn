// Rust port of the B+ tree key-value and WAL benchmark (see btree.c).
//
//   btree memory N ROUNDS
//   btree wal N ROUNDS DIR GROUP
//
// A line-by-line port of the C reference: the same node layout, split,
// borrow and merge rules give the same tree shape. Nodes live in an arena
// `Vec<Node>` addressed by `u32` indices; released slots go on a free list.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::process::exit;
use std::time::Instant;

const MAX_KEYS: usize = 63;
const MIN_KEYS: usize = 31;
const SCAN_LEN: u64 = 100;
const PAGE: usize = 4096;
const RECORD: usize = 32;
const TORN: usize = 20;
const WAL_MAGIC: u32 = 0x57414C31;
const OP_PUT: u32 = 1;
const OP_DEL: u32 = 2;
const FNV_INIT: u32 = 2166136261;
const NIL: u32 = u32::MAX;

fn die(what: &str) -> ! {
    eprintln!("btree: {what}");
    exit(1);
}

fn ns_since(t: Instant) -> u64 {
    t.elapsed().as_nanos() as u64
}

fn key_of(i: u64) -> u64 {
    i.wrapping_mul(2654435761) & 0xffffffff
}
fn val_of(k: u64) -> u64 {
    k ^ 0x5bd1e995
}
fn fnv(h: u32, x: u64) -> u32 {
    (h ^ x as u32).wrapping_mul(16777619)
}

#[derive(Clone)]
struct Node {
    leaf: bool,
    n: usize,
    keys: [u64; MAX_KEYS],
    vals: [u64; MAX_KEYS],
    kids: [u32; MAX_KEYS + 1],
    next: u32,
}

impl Node {
    fn new(leaf: bool) -> Node {
        Node {
            leaf,
            n: 0,
            keys: [0; MAX_KEYS],
            vals: [0; MAX_KEYS],
            kids: [NIL; MAX_KEYS + 1],
            next: NIL,
        }
    }
}

/// First index i with k < keys[i], or n.
fn child_index(n: &Node, k: u64) -> usize {
    let mut i = 0;
    while i < n.n && k >= n.keys[i] {
        i += 1;
    }
    i
}

/// First index i with keys[i] >= k, or n.
fn lower_bound(n: &Node, k: u64) -> usize {
    let mut i = 0;
    while i < n.n && n.keys[i] < k {
        i += 1;
    }
    i
}

#[derive(Clone, Copy)]
struct Shape {
    height: u64,
    nodes: u64,
    leaves: u64,
    count: u64,
    fnv: u32,
}

struct Tree {
    nodes: Vec<Node>,
    free: Vec<u32>,
    root: u32,
}

impl Tree {
    fn new() -> Tree {
        let mut t = Tree { nodes: Vec::new(), free: Vec::new(), root: NIL };
        t.root = t.alloc(true);
        t
    }

    fn alloc(&mut self, leaf: bool) -> u32 {
        if let Some(i) = self.free.pop() {
            self.nodes[i as usize] = Node::new(leaf);
            i
        } else {
            if self.nodes.len() >= NIL as usize {
                die("out of memory");
            }
            self.nodes.push(Node::new(leaf));
            (self.nodes.len() - 1) as u32
        }
    }

    fn release(&mut self, i: u32) {
        self.free.push(i);
    }

    fn node(&self, i: u32) -> &Node {
        &self.nodes[i as usize]
    }

    fn node_mut(&mut self, i: u32) -> &mut Node {
        &mut self.nodes[i as usize]
    }

    /// Two distinct nodes, both mutable.
    fn pair(&mut self, a: u32, b: u32) -> (&mut Node, &mut Node) {
        let (a, b) = (a as usize, b as usize);
        assert!(a != b);
        if a < b {
            let (x, y) = self.nodes.split_at_mut(b);
            (&mut x[a], &mut y[0])
        } else {
            let (x, y) = self.nodes.split_at_mut(a);
            (&mut y[0], &mut x[b])
        }
    }

    fn split_child(&mut self, parent: u32, i: usize) {
        let c = self.node(parent).kids[i];
        let leaf = self.node(c).leaf;
        let r = self.alloc(leaf);
        let sep;
        {
            let (cn, rn) = self.pair(c, r);
            if leaf {
                // left keeps 32, right takes 31; the separator is copied up
                rn.keys[..MAX_KEYS - 32].copy_from_slice(&cn.keys[32..MAX_KEYS]);
                rn.vals[..MAX_KEYS - 32].copy_from_slice(&cn.vals[32..MAX_KEYS]);
                rn.n = MAX_KEYS - 32;
                cn.n = 32;
                rn.next = cn.next;
                cn.next = r;
                sep = rn.keys[0];
            } else {
                // left keeps 31 keys, key 31 moves up, right takes 31
                rn.keys[..MAX_KEYS - 32].copy_from_slice(&cn.keys[32..MAX_KEYS]);
                rn.kids[..=MAX_KEYS - 32].copy_from_slice(&cn.kids[32..=MAX_KEYS]);
                rn.n = MAX_KEYS - 32;
                sep = cn.keys[31];
                cn.n = 31;
            }
        }
        let p = self.node_mut(parent);
        let pn = p.n;
        p.keys.copy_within(i..pn, i + 1);
        p.kids.copy_within(i + 1..pn + 1, i + 2);
        p.keys[i] = sep;
        p.kids[i + 1] = r;
        p.n += 1;
    }

    /// Inserts or replaces; returns true when the key was new.
    fn put(&mut self, k: u64, v: u64) -> bool {
        if self.node(self.root).n == MAX_KEYS {
            let r = self.alloc(false);
            self.node_mut(r).kids[0] = self.root;
            self.root = r;
            self.split_child(r, 0);
        }
        let mut n = self.root;
        loop {
            if self.node(n).leaf {
                let nd = self.node_mut(n);
                let pos = lower_bound(nd, k);
                if pos < nd.n && nd.keys[pos] == k {
                    nd.vals[pos] = v;
                    return false;
                }
                let cnt = nd.n;
                nd.keys.copy_within(pos..cnt, pos + 1);
                nd.vals.copy_within(pos..cnt, pos + 1);
                nd.keys[pos] = k;
                nd.vals[pos] = v;
                nd.n += 1;
                return true;
            }
            let mut i = child_index(self.node(n), k);
            if self.node(self.node(n).kids[i]).n == MAX_KEYS {
                self.split_child(n, i);
                if k >= self.node(n).keys[i] {
                    i += 1;
                }
            }
            n = self.node(n).kids[i];
        }
    }

    fn get(&self, k: u64) -> Option<u64> {
        let mut n = self.node(self.root);
        while !n.leaf {
            n = self.node(n.kids[child_index(n, k)]);
        }
        let pos = lower_bound(n, k);
        if pos < n.n && n.keys[pos] == k { Some(n.vals[pos]) } else { None }
    }

    fn borrow_left(&mut self, parent: u32, i: usize) {
        let (l, c, pk) = {
            let p = self.node(parent);
            (p.kids[i - 1], p.kids[i], p.keys[i - 1])
        };
        let new_pk;
        {
            let (ln, cn) = self.pair(l, c);
            let cnt = cn.n;
            cn.keys.copy_within(0..cnt, 1);
            if cn.leaf {
                cn.vals.copy_within(0..cnt, 1);
                cn.keys[0] = ln.keys[ln.n - 1];
                cn.vals[0] = ln.vals[ln.n - 1];
                new_pk = cn.keys[0];
            } else {
                cn.kids.copy_within(0..cnt + 1, 1);
                cn.keys[0] = pk;
                cn.kids[0] = ln.kids[ln.n];
                new_pk = ln.keys[ln.n - 1];
            }
            ln.n -= 1;
            cn.n += 1;
        }
        self.node_mut(parent).keys[i - 1] = new_pk;
    }

    fn borrow_right(&mut self, parent: u32, i: usize) {
        let (c, r, pk) = {
            let p = self.node(parent);
            (p.kids[i], p.kids[i + 1], p.keys[i])
        };
        let new_pk;
        {
            let (cn, rn) = self.pair(c, r);
            let rcnt = rn.n;
            if cn.leaf {
                cn.keys[cn.n] = rn.keys[0];
                cn.vals[cn.n] = rn.vals[0];
                rn.keys.copy_within(1..rcnt, 0);
                rn.vals.copy_within(1..rcnt, 0);
                new_pk = rn.keys[0];
            } else {
                cn.keys[cn.n] = pk;
                cn.kids[cn.n + 1] = rn.kids[0];
                new_pk = rn.keys[0];
                rn.keys.copy_within(1..rcnt, 0);
                rn.kids.copy_within(1..rcnt + 1, 0);
            }
            cn.n += 1;
            rn.n -= 1;
        }
        self.node_mut(parent).keys[i] = new_pk;
    }

    /// Merges kids[i + 1] into kids[i] and releases it.
    fn merge(&mut self, parent: u32, i: usize) {
        let (l, r, pk) = {
            let p = self.node(parent);
            (p.kids[i], p.kids[i + 1], p.keys[i])
        };
        {
            let (ln, rn) = self.pair(l, r);
            let (lc, rc) = (ln.n, rn.n);
            if ln.leaf {
                ln.keys[lc..lc + rc].copy_from_slice(&rn.keys[..rc]);
                ln.vals[lc..lc + rc].copy_from_slice(&rn.vals[..rc]);
                ln.n += rc;
                ln.next = rn.next;
            } else {
                ln.keys[lc] = pk;
                ln.keys[lc + 1..lc + 1 + rc].copy_from_slice(&rn.keys[..rc]);
                ln.kids[lc + 1..lc + 2 + rc].copy_from_slice(&rn.kids[..=rc]);
                ln.n += 1 + rc;
            }
        }
        let p = self.node_mut(parent);
        let pn = p.n;
        p.keys.copy_within(i + 1..pn, i);
        p.kids.copy_within(i + 2..pn + 1, i + 1);
        p.n -= 1;
        self.release(r);
    }

    /// Gives kids[i] (which has MIN_KEYS) one more key; returns the index of
    /// the child that now covers the range kids[i] covered.
    fn fill(&mut self, parent: u32, i: usize) -> usize {
        let p = self.node(parent);
        if i > 0 && self.node(p.kids[i - 1]).n > MIN_KEYS {
            self.borrow_left(parent, i);
            return i;
        }
        if i < p.n && self.node(p.kids[i + 1]).n > MIN_KEYS {
            self.borrow_right(parent, i);
            return i;
        }
        if i < p.n {
            self.merge(parent, i);
            return i;
        }
        self.merge(parent, i - 1);
        i - 1
    }

    /// Removes a key; returns true when it was present.
    fn del(&mut self, k: u64) -> bool {
        let mut n = self.root;
        let mut found = false;
        loop {
            if self.node(n).leaf {
                let nd = self.node_mut(n);
                let pos = lower_bound(nd, k);
                if pos < nd.n && nd.keys[pos] == k {
                    let cnt = nd.n;
                    nd.keys.copy_within(pos + 1..cnt, pos);
                    nd.vals.copy_within(pos + 1..cnt, pos);
                    nd.n -= 1;
                    found = true;
                }
                break;
            }
            let mut i = child_index(self.node(n), k);
            if self.node(self.node(n).kids[i]).n == MIN_KEYS {
                i = self.fill(n, i);
            }
            n = self.node(n).kids[i];
        }
        let root = self.node(self.root);
        if !root.leaf && root.n == 0 {
            let old = self.root;
            self.root = root.kids[0];
            self.release(old);
        }
        found
    }

    /// Folds up to `limit` entries with key >= start into *h; returns the count.
    fn scan(&self, start: u64, limit: u64, h: &mut u32) -> u64 {
        let mut n = self.node(self.root);
        while !n.leaf {
            n = self.node(n.kids[child_index(n, start)]);
        }
        let mut pos = lower_bound(n, start);
        let mut seen = 0u64;
        let mut cur = Some(n);
        while let Some(nd) = cur {
            if seen >= limit {
                break;
            }
            if pos == nd.n {
                cur = if nd.next == NIL { None } else { Some(self.node(nd.next)) };
                pos = 0;
                continue;
            }
            *h = fnv(fnv(*h, nd.keys[pos]), nd.vals[pos]);
            pos += 1;
            seen += 1;
        }
        seen
    }

    fn shape_walk(&self, n: u32, depth: u64, s: &mut Shape) {
        s.nodes += 1;
        let nd = self.node(n);
        if nd.leaf {
            s.leaves += 1;
            if depth > s.height {
                s.height = depth;
            }
            return;
        }
        for i in 0..=nd.n {
            self.shape_walk(nd.kids[i], depth + 1, s);
        }
    }

    /// Height, node and leaf counts, and the full-scan digest.
    fn shape(&self) -> Shape {
        let mut s = Shape { height: 0, nodes: 0, leaves: 0, count: 0, fnv: FNV_INIT };
        self.shape_walk(self.root, 1, &mut s);
        let mut n = self.root;
        while !self.node(n).leaf {
            n = self.node(n).kids[0];
        }
        while n != NIL {
            let nd = self.node(n);
            for i in 0..nd.n {
                s.fnv = fnv(fnv(s.fnv, nd.keys[i]), nd.vals[i]);
                s.count += 1;
            }
            n = nd.next;
        }
        s
    }
}

// ---- output -----------------------------------------------------------------

fn print_shape(out: &mut String, name: &str, s: Shape) {
    let _ = write!(
        out,
        "\"{}\":{{\"height\":{},\"nodes\":{},\"leaves\":{},\"count\":{},\"fnv\":{}}}",
        name, s.height, s.nodes, s.leaves, s.count, s.fnv
    );
}

/// Nearest-rank percentiles of n > 0 samples; sorts them.
fn print_latency(out: &mut String, name: &str, v: &mut [u64], n: u64) {
    let v = &mut v[..n as usize];
    v.sort_unstable();
    let at = |p: u64| v[((p * n + 999) / 1000 - 1) as usize];
    let _ = write!(
        out,
        "\"{}\":{{\"p50\":{},\"p95\":{},\"p99\":{},\"max\":{}}}",
        name,
        at(500),
        at(950),
        at(990),
        v[(n - 1) as usize]
    );
}

// ---- memory mode --------------------------------------------------------------

fn memory_round(out: &mut String, n: u64, latency: bool, lat: &mut [Vec<u64>]) {
    let mut t = Tree::new();
    let mut ns = [0u64; 5];
    let scans = n / SCAN_LEN;

    let mut t0 = Instant::now();
    let mut tick = t0;
    for i in 0..n {
        if latency {
            tick = Instant::now();
        }
        let k = key_of(i);
        if !t.put(k, val_of(k)) {
            die("duplicate insert");
        }
        if latency {
            lat[0][i as usize] = ns_since(tick);
        }
    }
    ns[0] = ns_since(t0);
    let inserted = t.shape();

    let mut hits = 0u64;
    let mut lookup_fnv = FNV_INIT;
    t0 = Instant::now();
    for j in 0..n {
        if latency {
            tick = Instant::now();
        }
        let k = if j % 4 == 3 { key_of(n + j) } else { key_of(j) };
        if let Some(v) = t.get(k) {
            hits += 1;
            lookup_fnv = fnv(lookup_fnv, v);
        }
        if latency {
            lat[1][j as usize] = ns_since(tick);
        }
    }
    ns[1] = ns_since(t0);

    let mut entries = 0u64;
    let mut scan_fnv = FNV_INIT;
    t0 = Instant::now();
    for j in 0..scans {
        if latency {
            tick = Instant::now();
        }
        entries += t.scan(key_of(j * 7919 % n), SCAN_LEN, &mut scan_fnv);
        if latency {
            lat[2][j as usize] = ns_since(tick);
        }
    }
    ns[2] = ns_since(t0);

    let mut full_fnv = FNV_INIT;
    t0 = Instant::now();
    let full = t.scan(0, u64::MAX, &mut full_fnv);
    ns[3] = ns_since(t0);

    let mut removed = 0u64;
    t0 = Instant::now();
    let mut j = 0u64;
    while j < n {
        if latency {
            tick = Instant::now();
        }
        removed += t.del(key_of(j)) as u64;
        if latency {
            lat[3][(j / 2) as usize] = ns_since(tick);
        }
        j += 2;
    }
    ns[4] = ns_since(t0);
    let deleted = t.shape();
    drop(t);

    let _ = write!(
        out,
        "{{\"ns\":{{\"insert\":{},\"lookup\":{},\"scan\":{},\"full_scan\":{},\"delete\":{}}},\"check\":{{",
        ns[0], ns[1], ns[2], ns[3], ns[4]
    );
    print_shape(out, "inserted", inserted);
    let _ = write!(
        out,
        ",\"lookup\":{{\"hits\":{},\"fnv\":{}}},\"scan\":{{\"scans\":{},\"entries\":{},\"fnv\":{}}},\
         \"full_scan\":{{\"count\":{},\"fnv\":{}}},\"delete\":{{\"removed\":{}}},",
        hits, lookup_fnv, scans, entries, scan_fnv, full, full_fnv, removed
    );
    print_shape(out, "deleted", deleted);
    out.push('}');
    if latency {
        out.push_str(",\"latency\":{");
        print_latency(out, "insert", &mut lat[0], n);
        out.push(',');
        print_latency(out, "lookup", &mut lat[1], n);
        out.push(',');
        print_latency(out, "scan", &mut lat[2], scans);
        out.push(',');
        print_latency(out, "delete", &mut lat[3], n.div_ceil(2));
        out.push('}');
    }
    out.push('}');
}

// ---- WAL mode -----------------------------------------------------------------

struct Wal<'a> {
    file: File,
    group: u64,
    page: [u8; PAGE],
    used: usize,
    records: u64,
    bytes: u64,
    fsyncs: u64,
    sync_lat: &'a mut [u64],
}

fn get32(p: &[u8]) -> u32 {
    u32::from_le_bytes(p[..4].try_into().unwrap())
}

fn get64(p: &[u8]) -> u64 {
    u64::from_le_bytes(p[..8].try_into().unwrap())
}

fn record_check(op: u32, k: u64, v: u64, seq: u32) -> u32 {
    let mut h = FNV_INIT;
    h = fnv(h, WAL_MAGIC as u64);
    h = fnv(h, op as u64);
    h = fnv(h, k & 0xffffffff);
    h = fnv(h, k >> 32);
    h = fnv(h, v & 0xffffffff);
    h = fnv(h, v >> 32);
    fnv(h, seq as u64)
}

fn encode(p: &mut [u8], op: u32, k: u64, v: u64, seq: u32) {
    p[0..4].copy_from_slice(&WAL_MAGIC.to_le_bytes());
    p[4..8].copy_from_slice(&op.to_le_bytes());
    p[8..16].copy_from_slice(&k.to_le_bytes());
    p[16..24].copy_from_slice(&v.to_le_bytes());
    p[24..28].copy_from_slice(&seq.to_le_bytes());
    p[28..32].copy_from_slice(&record_check(op, k, v, seq).to_le_bytes());
}

fn write_all(f: &mut File, p: &[u8]) {
    if f.write_all(p).is_err() {
        die("WAL write failed");
    }
}

impl Wal<'_> {
    fn flush(&mut self) {
        write_all(&mut self.file, &self.page[..self.used]);
        self.bytes += self.used as u64;
        self.used = 0;
    }

    fn sync(&mut self, latency: bool) {
        let tick = if latency { Some(Instant::now()) } else { None };
        self.flush();
        if self.file.sync_data().is_err() {
            die("fdatasync failed");
        }
        if let Some(tick) = tick {
            self.sync_lat[self.fsyncs as usize] = ns_since(tick);
        }
        self.fsyncs += 1;
    }

    fn append(&mut self, op: u32, k: u64, v: u64, latency: bool) {
        let used = self.used;
        encode(&mut self.page[used..used + RECORD], op, k, v, self.records as u32);
        self.used += RECORD;
        self.records += 1;
        if self.used == PAGE {
            self.flush();
        }
        if self.group != 0 && self.records % self.group == 0 {
            self.sync(latency);
        }
    }
}

fn recover(path: &OsStr, records: &mut u64, torn: &mut u64) -> Shape {
    let mut f = match File::open(path) {
        Ok(f) => f,
        Err(_) => die("cannot open the WAL for recovery"),
    };
    let mut t = Tree::new();
    let mut buf = [0u8; PAGE + RECORD];
    let mut have = 0usize;
    *records = 0;
    loop {
        let r = match f.read(&mut buf[have..have + PAGE]) {
            Ok(r) => r,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => die("WAL read failed"),
        };
        if r == 0 {
            break;
        }
        have += r;
        let mut at = 0usize;
        while have - at >= RECORD {
            let p = &buf[at..at + RECORD];
            let (op, seq) = (get32(&p[4..]), get32(&p[24..]));
            let (k, v) = (get64(&p[8..]), get64(&p[16..]));
            if get32(p) != WAL_MAGIC || seq != *records as u32 || get32(&p[28..]) != record_check(op, k, v, seq) {
                die("corrupt WAL record");
            }
            if op == OP_PUT {
                t.put(k, v);
            } else if op == OP_DEL {
                t.del(k);
            } else {
                die("unknown WAL operation");
            }
            *records += 1;
            at += RECORD;
        }
        buf.copy_within(at..have, 0);
        have -= at;
    }
    drop(f);
    *torn = have as u64;
    t.shape()
}

fn wal_round(out: &mut String, n: u64, dir: &OsStr, group: u64, latency: bool, lat: &mut [u64], sync_lat: &mut [u64]) {
    let mut path = OsString::from(dir);
    path.push("/btree.wal");
    if path.as_bytes().len() >= 4096 {
        die("directory path too long");
    }
    let file = match OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path) {
        Ok(f) => f,
        Err(_) => die("cannot create the WAL"),
    };
    let mut w = Wal { file, group, page: [0; PAGE], used: 0, records: 0, bytes: 0, fsyncs: 0, sync_lat };
    let mut t = Tree::new();
    let mut ns = [0u64; 2];
    let mut m = 0usize;

    let mut t0 = Instant::now();
    let mut tick = t0;
    for i in 0..n {
        if latency {
            tick = Instant::now();
        }
        let k = key_of(i);
        w.append(OP_PUT, k, val_of(k), latency);
        t.put(k, val_of(k));
        if latency {
            lat[m] = ns_since(tick);
        }
        m += 1;
    }
    let mut j = 0u64;
    while j < n {
        if latency {
            tick = Instant::now();
        }
        w.append(OP_DEL, key_of(j), 0, latency);
        t.del(key_of(j));
        if latency {
            lat[m] = ns_since(tick);
        }
        j += 2;
        m += 1;
    }
    if group != 0 && w.records % group != 0 {
        w.sync(latency);
    } else {
        w.flush();
    }
    ns[0] = ns_since(t0);
    let live = t.shape();
    drop(t);

    // The crash: the first TORN bytes of the next record reach the file.
    let mut tail = [0u8; RECORD];
    encode(&mut tail, OP_PUT, key_of(n), val_of(key_of(n)), w.records as u32);
    write_all(&mut w.file, &tail[..TORN]);
    let Wal { file, records: written, bytes, fsyncs, sync_lat, .. } = w;
    drop(file);

    let (mut records, mut torn) = (0u64, 0u64);
    t0 = Instant::now();
    let recovered = recover(&path, &mut records, &mut torn);
    ns[1] = ns_since(t0);

    let _ = write!(
        out,
        "{{\"ns\":{{\"wal_write\":{},\"recovery\":{}}},\"check\":{{\"written\":{{\"records\":{},\"bytes\":{},\
         \"fsyncs\":{}}},",
        ns[0],
        ns[1],
        written,
        bytes + TORN as u64,
        fsyncs
    );
    print_shape(out, "live", live);
    let _ = write!(out, ",\"recovered\":{{\"records\":{},\"torn_bytes\":{}}},", records, torn);
    print_shape(out, "recovered_tree", recovered);
    out.push('}');
    if latency {
        out.push_str(",\"latency\":{");
        print_latency(out, "wal_write", lat, m as u64);
        if group != 0 {
            out.push(',');
            print_latency(out, "fsync", sync_lat, fsyncs);
        }
        out.push('}');
    }
    out.push('}');
}

fn parse_u64(s: &OsStr) -> u64 {
    let s = s.as_bytes();
    if s.is_empty() {
        die("bad number");
    }
    let mut v = 0u64;
    for &c in s {
        if !c.is_ascii_digit() || v > (u64::MAX - 9) / 10 {
            die("bad number");
        }
        v = v * 10 + (c - b'0') as u64;
    }
    v
}

fn main() {
    let argv: Vec<OsString> = std::env::args_os().collect();
    let argc = argv.len();
    let wal = argc == 6 && argv[1] == "wal";
    if !wal && !(argc == 4 && argv[1] == "memory") {
        die("usage: btree memory N ROUNDS | btree wal N ROUNDS DIR GROUP");
    }
    let n = parse_u64(&argv[2]);
    let rounds = parse_u64(&argv[3]);
    let group = if wal { parse_u64(&argv[5]) } else { 0 };
    if !(SCAN_LEN..=10000000).contains(&n) || rounds < 1 {
        die("need 100 <= N <= 10000000 and ROUNDS >= 1");
    }
    let mutations = n + n.div_ceil(2);
    let mut lat: Vec<Vec<u64>> = (0..4).map(|_| vec![0u64; (mutations + 1) as usize]).collect();
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"mode\":\"{}\",\"n\":{},\"group\":{},\"rounds\":[",
        if wal { "wal" } else { "memory" },
        n,
        group
    );
    // ROUNDS throughput rounds, then one round that times every operation.
    for r in 0..=rounds {
        if r == rounds {
            out.push_str("],\"latency_round\":");
        } else if r != 0 {
            out.push(',');
        }
        if wal {
            let (a, b) = lat.split_at_mut(1);
            wal_round(&mut out, n, &argv[4], group, r == rounds, &mut a[0], &mut b[0]);
        } else {
            memory_round(&mut out, n, r == rounds, &mut lat);
        }
    }
    out.push_str("}\n");
    drop(lat);
    let mut so = std::io::stdout().lock();
    if so.write_all(out.as_bytes()).is_err() || so.flush().is_err() {
        die("stdout write failed");
    }
}
