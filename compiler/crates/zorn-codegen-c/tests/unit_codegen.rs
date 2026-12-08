mod common;

use std::fs;
use std::process::Command;

use zorn_check::{Platform, check_eval, check_exec, check_parameterized_eval};
use zorn_codegen_c::{BuildOptions, build_unit, generate_unit};
use sha2::{Digest, Sha256};

const LIVE: &str = "\
extern \"C\" fn zorn_log_i64(x: i64) caps [log] -> void;
struct Arg { delta: i32 }
struct State { x: i32 }
cell counter { state: State; caps: [log]; }
fn counter.init() -> State { return State { x: 7 }; }
fn counter.step(inout s: State, dt: f64) caps [log] -> void { zorn_log_i64(cast<i64>(s.x)); }
fn inner(x: i32) -> i32 { return x * 2; }
fn outer(in a: Arg) -> i32 { return inner(a.delta); }
fn counter.compare(in s: State, x: i64, y: u64) -> bool { return x < cast<i64>(s.x) && y > 0; }
";

const PROBE: &str = r#"
#include "zorn_rt.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>

struct zorn_t_State { int32_t f_x; };

static void capture_log(zorn_ctx_t *ctx, int64_t n) { *(int64_t *)ctx->host = n; }

int main(int argc, char **argv)
{
    const zorn_unit_descriptor_t *unit = zorn_unit_describe();
    assert(unit->abi_version == ZORN_RT_ABI_VERSION && unit->descriptor_size == sizeof *unit);
    assert(argc == 2);
    if (strcmp(argv[1], "exec") == 0) {
        assert(unit->kind == ZORN_UNIT_EXEC && unit->run_exec && !unit->run_eval);
        assert(unit->import_count == 1 && strcmp(unit->imports[0].name, "zorn_log_i64") == 0);
        int64_t logged = -1;
        const zorn_fnptr_t imports[] = {(zorn_fnptr_t)capture_log};
        zorn_ctx_t ctx = {.imports = imports, .host = &logged};
        struct zorn_t_State state = {7};
        unit->run_exec(&ctx, &state, NULL);
        assert(state.f_x == 20 && logged == 20);
        return 0;
    }
    assert(strcmp(argv[1], "eval") == 0);
    assert(unit->kind == ZORN_UNIT_EVAL && unit->run_eval && !unit->run_exec);
    assert(!unit->import_count && !unit->imports);
    assert(unit->result_type < unit->type_count);
    const zorn_type_desc_t *option = &unit->types[unit->result_type];
    assert(option->kind == ZORN_K_OPTION && option->elem < unit->type_count);
    assert(unit->types[option->elem].kind == ZORN_K_I32);

    void *result = calloc(1, option->size);
    assert(result);
    zorn_ctx_t ctx = {0};
    const struct zorn_t_State state = {7};
    unit->run_eval(&ctx, &state, result);
    assert(*(const unsigned char *)result == 1);
    int32_t payload;
    memcpy(&payload, (const unsigned char *)result + option->payload_offset, sizeof payload);
    assert(payload == 20);
    free(result);
}
"#;

#[test]
fn reachable_functions_and_new_result_type_build_cleanly_on_gcc_and_clang() {
    // Runtime `ir` returns canonical bytes without the functions' destruction plans.
    let live = zorn_ir::parse(&zorn_ir::emit(&common::program(LIVE)).unwrap()).unwrap();
    let platform = Platform::base();
    let eval = check_eval(&live, "Some(outer(in Arg { delta: state.x + 3 }))").unwrap();
    let exec = check_exec(&live, "state.x = outer(in Arg { delta: state.x + 3 });\nzorn_log_i64(cast<i64>(state.x));", None).unwrap();
    for cc in ["gcc", "clang"] {
        let dir = common::TempDir::new(cc);
        // At -O0 both reachable user functions remain visible to the native stack qualifier.
        let opts = BuildOptions { cc: Some(cc.into()), opt: "-O0".into(), ..BuildOptions::default() };
        let built = build_unit(&live, &eval, platform, dir.path(), &opts).unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
        assert_eq!(built.cc_output, "", "{cc} emitted diagnostics");
        assert_eq!(built.symbols.exported, ["zorn_unit_describe"]);
        let stack = built.stack.as_ref().unwrap();
        for name in ["zorn_fn_outer", "zorn_fn_inner"] {
            assert!(stack.checked.iter().any(|frame| frame.function == name), "{cc}: missing {name}");
        }
        let c = fs::read(&built.source_path).unwrap();
        let hash: String = Sha256::digest(&c).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(built.unit_hash, hash);
        assert_eq!(built.so_path, dir.path().join(format!("unit-{hash}.so")));

        let eval_so = built.so_path;
        let opts = BuildOptions { cc: Some(cc.into()), ..BuildOptions::default() };
        let built = build_unit(&live, &exec, platform, dir.path(), &opts).unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
        assert_eq!(built.cc_output, "", "{cc} emitted diagnostics");
        assert_eq!(built.symbols.exported, ["zorn_unit_describe"]);

        let probe_c = dir.path().join("probe.c");
        let probe = dir.path().join("probe");
        fs::write(&probe_c, PROBE).unwrap();
        for (kind, so) in [("eval", eval_so), ("exec", built.so_path)] {
            let output = Command::new(cc).args(["-std=c17", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "-I"])
                .arg(common::repo().join("runtime/include")).arg(&probe_c).arg(so).arg("-o").arg(&probe).output().unwrap();
            assert!(output.status.success(), "{cc} {kind}: {}", String::from_utf8_lossy(&output.stderr));
            let output = Command::new(&probe).arg(kind).env("LD_BIND_NOW", "1").output().unwrap();
            assert!(output.status.success(), "{cc} {kind}: {}", String::from_utf8_lossy(&output.stderr));
        }
    }
}

#[test]
fn checked_unit_cannot_be_rebound_to_a_different_generation() {
    let unit = check_eval(&common::program(LIVE), "state.x").unwrap();
    let changed = common::program(&LIVE.replace("x: 7", "x: 8"));
    assert_eq!(generate_unit(&changed, &unit, Platform::base()).unwrap_err().code, "E_INTERNAL");
}

#[test]
fn parameterized_unit_forwards_changing_values_and_qualifies_dispatch() {
    let live = common::program(LIVE);
    let params = vec![("arg0".into(), "i64".into()), ("arg1".into(), "u64".into())];
    let unit = check_parameterized_eval(&live, "counter.compare(in state, arg0, arg1)", &params).unwrap();
    let dir = common::TempDir::new("parameterized");
    let opts = BuildOptions { cc: Some("gcc".into()), opt: "-O0".into(), ..BuildOptions::default() };
    let built = build_unit(&live, &unit, Platform::base(), dir.path(), &opts).unwrap();
    let stack = built.stack.as_ref().unwrap();
    for name in ["zorn_g_run", "zorn_g_unit", "zorn_ce_7_counter_compare"] {
        assert!(stack.checked.iter().any(|frame| frame.function == name), "missing {name}");
    }
    let probe_c = dir.path().join("params.c");
    let probe = dir.path().join("params");
    fs::write(&probe_c, r#"
#include "zorn_rt.h"
#include <assert.h>
struct zorn_t_State { int32_t f_x; };
int main(void) {
    const zorn_unit_descriptor_t *base = zorn_unit_describe();
    assert(base->descriptor_size == sizeof(zorn_param_unit_descriptor_t));
    assert(base->kind == ZORN_UNIT_EVAL && !base->run_eval && !base->run_exec);
    const zorn_param_unit_descriptor_t *unit = (const zorn_param_unit_descriptor_t *)base;
    assert(unit->param_count == 2 && unit->param_types[0] == ZORN_UNIT_ARG_I64 && unit->param_types[1] == ZORN_UNIT_ARG_U64);
    zorn_ctx_t ctx = {0};
    struct zorn_t_State state = {7};
    zorn_unit_arg_t args[2] = {{.i64 = -3}, {.u64 = UINT64_MAX}};
    _Bool result = 0;
    unit->run_eval_params(&ctx, &state, args, &result);
    assert(result);
    args[0].i64 = 8;
    unit->run_eval_params(&ctx, &state, args, &result);
    assert(!result);
    args[0].i64 = -3;
    args[1].u64 = 0;
    unit->run_eval_params(&ctx, &state, args, &result);
    assert(!result);
}
"#).unwrap();
    let output = Command::new("gcc").args(["-std=c17", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "-I"])
        .arg(common::repo().join("runtime/include")).arg(&probe_c).arg(&built.so_path).arg("-o").arg(&probe).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let output = Command::new(&probe).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}
