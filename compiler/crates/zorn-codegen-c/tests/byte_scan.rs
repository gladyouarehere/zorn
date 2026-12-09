mod common;
use common::*;

#[test]
fn borrowed_scan_traps_after_the_valid_prefix() {
    let ir = program(r#"
        struct State { data: Bytes, sum: usize }
        cell c { state: State; }
        fn scan(in data: Bytes, inout sum: usize) -> void {
            for i in 0usize..bytes_len(in data) + 1usize {
                sum += cast<usize>(bytes_get(in data, i));
            }
        }
        fn c.init() -> State {
            let mut data = bytes_new();
            for i in 0usize..4097usize { bytes_push(inout data, 3u8); }
            return State { data: move data, sum: 0 };
        }
        fn c.step(inout s: State, dt: f64) -> void { scan(in s.data, inout s.sum); }
    "#);
    for cc in compilers() {
        let dir = TempDir::new("byte-scan");
        let built = build(&ir, dir.path(), cc, "-O2", &[]).unwrap();
        let run = run_cell(&built.binary, false, &["--ticks".into(), "1".into()]);
        assert_eq!(run.json["trap"]["code"], "TRAP_INDEX_OOB", "{}", run.stderr);
        assert_eq!(run.json["trap"]["what"], "bytes_get(in data, i)");
        assert_eq!(run.json["state"]["sum"], 4097 * 3);
    }
}
