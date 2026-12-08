mod common;

use common::{build, compilers, program, run_cell, TempDir};

#[test]
fn long_trap_text_and_location_follow_canonical_source() {
    let name = "denominator_".repeat(11);
    for (denominator, canonical) in [
        (name.clone(), name.clone()),
        (format!("identity({name})"), format!("identity( {name}, )")),
    ] {
        let source = format!(
            "struct State {{ n: i32 }} cell c {{ state: State; caps: []; }}
             fn identity(x: i32) -> i32 {{ return x; }}
             fn c.init() -> State {{ return State {{ n: 0 }}; }}
             fn c.step(inout s: State, dt: f64) -> void {{ let {name} = s.n; s.n = 1 / {denominator}; }}"
        );
        let dir = TempDir::new("trap-text");
        let bundle = build(&program(&source), dir.path(), compilers()[0], "-O2", &[]).unwrap();
        let (line, assignment) = bundle.generated.source.lines().enumerate()
            .find(|(_, line)| line.contains("s.n = 1 / ")).unwrap();
        let col = assignment.find("1 / ").unwrap() + 1;
        let run = run_cell(&bundle.binary, false, &[]);
        let trap = &run.json["trap"];
        assert_eq!(trap["code"], "TRAP_DIV_ZERO");
        assert_eq!(trap["fn"], "c.step");
        assert_eq!(trap["line"], line + 1);
        assert_eq!(trap["col"], col);
        let folded = format!("1 / {canonical}");
        assert_eq!(trap["what"], &folded[..120]);
    }
}
