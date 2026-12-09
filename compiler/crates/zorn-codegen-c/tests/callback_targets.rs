mod common;

use std::process::Command;
use zorn_check::Platform;
use zorn_codegen_c::{GenOptions, generate};
use common::*;

#[test]
fn callable_targets_are_typed_and_exclude_imports_and_borrows() {
    let source = r#"
        struct State { n: i32 }
        cell app { state: State; caps: [native]; }
        extern "C" fn zorn_clock_now_ns() caps [clock] -> u64;
        fn add(x: i32, y: i32) -> i32 { return helper(x) + y; }
        fn helper(x: i32) -> i32 { return x * 2; }
        fn nothing() -> void { }
        fn borrowed(in x: i32) -> i32 { return x; }
        fn clock_value() caps [clock] -> u64 { return zorn_clock_now_ns(); }
        fn indirect() caps [clock] -> u64 { return clock_value(); }
        fn app.init() -> State { return State { n: 0 }; }
        fn app.step(inout s: State, dt: f64) -> void { }
    "#;
    let (ast, diagnostics) = zorn_syntax::parse_program(source, "test.zorn");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let ast = ast.unwrap();
    let platform = Platform::with_native(&ast).unwrap();
    let (mut ir, diagnostics) = zorn_ir::lower(ast);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let diagnostics = zorn_check::check_program(&mut ir, &platform, &zorn_check::Options { warnings: false });
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let opts = GenOptions { platform: &platform, lineage: None, triple: "x86_64-unknown-linux-gnu" };
    let generated = generate(&ir, &opts).unwrap();
    assert_eq!(generated.c_source, generate(&ir, &opts).unwrap().c_source);
    let dir = TempDir::new("callback-targets");
    let source = dir.path().join("test.c");
    let exe = dir.path().join("test");
    std::fs::write(&source, format!("{}\n{}", generated.c_source, r#"
#include <assert.h>
#include <string.h>
int main(void) {
    const zorn_cell_descriptor_t *d = zorn_cell_describe();
    const zorn_callback_target_t *add = NULL, *nothing = NULL;
    for (uint32_t i = 0; i < d->callback_count; ++i) {
        const zorn_callback_target_t *t = &d->callbacks[i];
        assert(strcmp(t->name, "borrowed") && strcmp(t->name, "clock_value") && strcmp(t->name, "indirect"));
        if (!strcmp(t->name, "add")) add = t;
        if (!strcmp(t->name, "nothing")) nothing = t;
    }
    assert(add && !strcmp(add->sig, "fn(i32,i32)->i32"));
    assert(nothing && !strcmp(nothing->sig, "fn()->void"));
    zorn_ctx_t ctx = {0};
    int32_t x = 7, y = 3, result = 0;
    const void *args[] = { &x, &y };
    add->invoke(&ctx, args, &result);
    assert(result == 17);
    nothing->invoke(&ctx, NULL, NULL);
    return 0;
}
"#)).unwrap();
    let cc = compilers().first().copied().expect("C compiler");
    let output = Command::new(cc).args(["-std=c17", "-O2", "-Wall", "-Wextra", "-Werror"])
        .arg("-I").arg(repo().join("runtime/include")).arg(&source).arg("-o").arg(&exe).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let output = Command::new(&exe).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));

    let ordinary = program(r#"
        struct State { n: i32 }
        cell app { state: State; }
        fn add(x: i32) -> i32 { return x + 1; }
        fn app.init() -> State { return State { n: 0 }; }
        fn app.step(inout s: State, dt: f64) -> void { }
    "#);
    let ordinary = generate(&ordinary, &GenOptions {
        platform: Platform::base(), lineage: None, triple: "x86_64-unknown-linux-gnu",
    }).unwrap();
    std::fs::write(&source, format!("{}\n#include <assert.h>\nint main(void) {{ const zorn_cell_descriptor_t *d = zorn_cell_describe(); assert(!d->callbacks && !d->callback_count); return 0; }}\n", ordinary.c_source)).unwrap();
    let output = Command::new(cc).args(["-std=c17", "-O2", "-Wall", "-Wextra", "-Werror"])
        .arg("-I").arg(repo().join("runtime/include")).arg(&source).arg("-o").arg(&exe).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let output = Command::new(&exe).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}
