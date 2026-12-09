mod common;
use common::*;

#[test]
fn sparse_membership_matches_every_key_and_rejects_hash_collisions() {
    let keys = [0i64, 7, 29, 68, 87, 109, 157, 223, 251];
    let signed = [-9223372036854775808i64, -907, -251, -68, -1, 0, 29, 68, 9223372036854775807];
    let chain = |terms: Vec<String>| terms.into_iter().map(|k| format!("x == {k}")).collect::<Vec<_>>().join(" || ");
    let mut probes = String::new();
    for &x in &signed {
        probes.push_str(&format!("if !signed({x}) {{ s.errors += 1; }}\n"));
    }
    for x in -256..256 {
        probes.push_str(&format!("if signed({x}) != {} {{ s.errors += 1; }}\n", signed.contains(&x)));
    }
    let ir = program(&format!(r#"
struct State {{ errors: u32, calls: u32 }}
cell c {{ state: State; }}
fn c.init() -> State {{ return State {{ errors: 0, calls: 0 }}; }}
fn unsigned(x: u64) -> bool {{ return {} || x == 0 || x == 18446744073709551615; }}
fn signed(x: i64) -> bool {{ return {}; }}
fn late(inout s: State) -> bool {{ s.calls += 1; return true; }}
fn c.step(inout s: State, dt: f64) -> void {{
    let oracle: [bool; 256] = [{}];
    for i in 0usize .. 256usize {{
        if unsigned(cast<u64>(i)) != oracle[i] {{ s.errors += 1; }}
    }}
    if !unsigned(18446744073709551615) || unsigned(18446744073709551614) {{ s.errors += 1; }}
    {}
    if unsigned(7) || late(inout s) {{ }}
    if unsigned(8) || late(inout s) {{ }}
}}
"#, chain(keys.iter().map(ToString::to_string).collect()), chain(signed.iter().map(ToString::to_string).collect()),
        (0..256).map(|i| keys.contains(&i).to_string()).collect::<Vec<_>>().join(","), probes));
    for cc in compilers() {
        let dir = TempDir::new("integer-membership");
        let cell = build(&ir, dir.path(), cc, "-O2", &[]).unwrap();
        let run = run_cell(&cell.binary, false, &["--ticks".into(), "1".into()]);
        assert_eq!(run.json["status"], "running", "{} {}", run.json, run.stderr);
        assert_eq!(run.json["state"]["errors"], 0, "{cc}");
        assert_eq!(run.json["state"]["calls"], 1, "{cc}");
    }
}
