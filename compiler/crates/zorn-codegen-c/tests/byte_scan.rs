mod common;
use common::*;

#[test]
fn guarded_reads_preserve_tails_trap_sites_and_mutations() {
    let ir = program(r#"
struct Buffer { data: Bytes }
struct State { buf: Buffer, sum: u32 }
cell c { state: State; }
fn c.init() -> State {
    let mut b = bytes_new(); bytes_push(inout b, 4); bytes_push(inout b, 7);
    return State { buf: Buffer { data: move b }, sum: 0 };
}
fn scan(inout s: State, ahead: usize) -> void {
    let n = bytes_len(in s.buf.data);
    let mut i = 0usize;
    while i < n && bytes_get(in s.buf.data, i) != 0 {
        s.sum += cast<u32>(bytes_get(in s.buf.data, i + ahead));
        i += 1;
    }
}
fn at(in b: Bytes, i: usize) -> u8 { return bytes_get(in b, i); }
fn clear(inout b: Buffer) -> usize { bytes_clear(inout b.data); return 0; }
fn c.step(inout s: State, dt: f64) -> void {
    if dt == 3.0 {
        let n = bytes_len(in s.buf.data);
        let mut i = clear(inout s.buf);
        while i < n && bytes_get(in s.buf.data, i) != 0 { i += 1; }
    } else if dt == 4.0 {
        let n = bytes_len(in s.buf.data);
        let mut i = 0usize;
        while i < n && bytes_get(in s.buf.data, i) != 0 {
            s.sum += 1; i += 1;
            if i == 1 { s.buf = Buffer { data: bytes_new() }; }
        }
    } else if dt == 5.0 {
        let n = bytes_len(in s.buf.data);
        let mut i = 0usize;
        while i < n && bytes_get(in s.buf.data, i) != 0 {
            s.sum += cast<u32>(at(in s.buf.data, i + 1)); i += 1;
        }
    } else {
        if dt == 2.0 { bytes_clear(inout s.buf.data); }
        let mut ahead = 0usize;
        if dt == 1.0 { ahead = 1; }
        scan(inout s, ahead);
    }
}
"#);
    for cc in compilers() {
        let dir = TempDir::new("byte-scan");
        let built = build(&ir, dir.path(), cc, "-O2", &[]).unwrap();
        for (dt, polls, sum, fault, site) in [
            (0, 0, 11, "", ""), (2, 0, 0, "", ""),
            (1, 0, 7, "TRAP_INDEX_OOB", "bytes_get(in s.buf.data, i + ahead)"),
            (3, 0, 0, "TRAP_INDEX_OOB", "bytes_get(in s.buf.data, i)"),
            (4, 0, 1, "TRAP_INDEX_OOB", "bytes_get(in s.buf.data, i)"),
            (5, 0, 7, "TRAP_INDEX_OOB", "bytes_get(in b, i)"),
            (0, 5, 4, "TRAP_DEADLINE", "while i < n && bytes_get(in s.buf.data, i) != 0"),
        ] {
            let mut args = vec!["--ticks".into(), "1".into(), "--dt".into(), dt.to_string()];
            if polls != 0 { args.extend(["--deadline-safepoints".into(), polls.to_string()]); }
            let run = run_cell(&built.binary, false, &args);
            let j = &run.json;
            assert_eq!(j["state"]["sum"], sum, "{cc}, dt={dt}, polls={polls}: {j} {}", run.stderr);
            if fault.is_empty() { assert_eq!(j["status"], "running", "{j}"); }
            else { assert_eq!(j["trap"]["code"], fault, "{j}"); assert_eq!(j["trap"]["what"], site, "{j}"); }
        }
    }
}
