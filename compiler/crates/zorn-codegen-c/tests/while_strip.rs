//! Poll-bound and fallback tests for recognized monotone while loops.
mod common;

use common::*;
use std::fs;
use std::process::Command;

const SOURCE: &str = r#"
struct State { stride: i32, count: u64 }
cell c { state: State; caps: []; }
fn c.init() -> State { return State { stride: 0, count: 0 }; }
fn c.step(inout s: State, dt: f64) -> void {
    let mut k: i32 = 0;
    let bound: i32 = 1000000;
    let stride = s.stride;
    while k <= bound {
        s.count += 1;
        k = k + stride;
    }
}
"#;

const PROBE: &str = r#"
#include "zorn_rt.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>

static unsigned polls;
static uint64_t expected;
static void observe_poll(zorn_ctx_t *ctx, uint32_t site)
{
    const char *what = zorn_cell_describe()->trap_sites[site].what;
    if (ctx->host && strcmp(what, "while k <= bound") == 0 && ++polls == 2)
        atomic_store_explicit(&ctx->poll, ZORN_POLL_INTERRUPT, memory_order_relaxed);
    zorn_safepoint(ctx, site);
}
#define zorn_safepoint observe_poll
#include "generated.c"
#undef zorn_safepoint

static void interrupt(zorn_ctx_t *ctx, uint32_t site)
{
    const zorn_cell_descriptor_t *d = zorn_cell_describe();
    const zorn_field_desc_t *fields = d->types[d->state_type].fields;
    uint64_t count;
    assert(strcmp(d->trap_sites[site].what, "while k <= bound") == 0);
    memcpy(&count, (const unsigned char *)ctx->host + fields[1].offset, sizeof count);
    assert(count == expected);
    free(ctx->host);
    exit(EXIT_SUCCESS);
}
int main(int argc, char **argv)
{
    assert(argc == 3);
    const int32_t stride = (int32_t)atoi(argv[1]);
    expected = (uint64_t)strtoull(argv[2], NULL, 10);
    const zorn_cell_descriptor_t *d = zorn_cell_describe();
    const zorn_field_desc_t *fields = d->types[d->state_type].fields;
    const zorn_host_api_t api = { .safepoint = interrupt };
    zorn_ctx_t ctx = { .api = &api };
    void *state = malloc(d->types[d->state_type].size);
    assert(state);
    d->init(&ctx, state);
    memcpy((unsigned char *)state + fields[0].offset, &stride, sizeof stride);
    ctx.host = state;
    d->step(&ctx, state, 0.0);
    free(state);
    return EXIT_FAILURE;
}
"#;

#[test]
fn positive_strides_poll_within_4096_and_other_strides_poll_each_iteration() {
    let descending = SOURCE.replace("let mut k: i32 = 0;", "let mut k: i32 = 1000000;")
        .replace("let bound: i32 = 1000000;", "let bound: i32 = 0;")
        .replace("while k <= bound", "while k >= bound")
        .replace("k = k + stride;", "k = k - stride;");
    for (source, condition, half_chunk) in [(SOURCE, "while k <= bound", 2048),
        (descending.as_str(), "while k >= bound", 4096)] {
        let ir = program(source);
        for cc in compilers() {
            let dir = TempDir::new("while-strip-poll");
            build(&ir, dir.path(), cc, "-O2", &[]).unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
            fs::write(dir.path().join("probe.c"), PROBE.replace("while k <= bound", condition)).unwrap();
            let output = Command::new(cc).current_dir(dir.path())
                .args(["-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "probe.c", "-o", "probe"])
                .output().unwrap();
            assert!(output.status.success(), "{cc}: {}", String::from_utf8_lossy(&output.stderr));
            for (stride, count) in [(1, 4096), (2, half_chunk), (0, 1), (-1, 1)] {
                let output = Command::new(dir.path().join("probe"))
                    .args([stride.to_string(), count.to_string()]).output().unwrap();
                assert!(output.status.success(), "{cc}, stride {stride}: {}", String::from_utf8_lossy(&output.stderr));
            }
        }
    }
}

#[test]
fn only_the_proven_straight_line_shape_is_strip_mined() {
    let ir = program(r#"
struct State { count: u64 }
cell c { state: State; caps: []; }
fn bump(inout n: i32) -> i32 { n += 1; return n; }
fn c.init() -> State { return State { count: 0 }; }
fn c.step(inout s: State, dt: f64) -> void {
    let mut k: i32 = 0;
    let mut limit: i32 = 30;
    let mut stride: i32 = 2;
    while k < limit { s.count += 1; k += stride; }
    while k < limit { limit += 1; k += stride; }
    while k < limit { stride += 1; k += stride; }
    while k < limit { s.count += cast<u64>(bump(inout stride)); k += stride; }
    while k < limit { if k == 1 { continue; } k += stride; }
}
"#);
    let dir = TempDir::new("while-strip-shape");
    build(&ir, dir.path(), compilers()[0], "-O2", &[]).unwrap();
    let c = fs::read_to_string(dir.path().join("generated.c")).unwrap();
    assert_eq!(c.matches("zorn_strip_end_i32(").count(), 1, "{c}");
}

#[test]
fn strided_stores_preserve_poll_and_first_fault_prefix() {
    let ir = program(r#"
struct State { start: i32, bound: i32, stride: i32, flags: [bool; 5000], after: i32, fill: bool }
cell c { state: State; caps: []; }
fn c.init() -> State { return State { start: 1, bound: 5000, stride: 1, flags: [false; _], after: 0, fill: false }; }
fn c.step(inout s: State, dt: f64) -> void {
    if s.fill {
        for i in cast<usize>(s.start)..cast<usize>(s.bound) { s.flags[i] = true; }
        return;
    }
    let mut k = s.start;
    let bound = s.bound;
    let stride = s.stride;
    while k <= bound {
        s.flags[cast<usize>(k - 1)] = true;
        k = k + stride;
    }
    s.after = k;
}
"#);
    for cc in compilers() {
        let dir = TempDir::new("while-store");
        build(&ir, dir.path(), cc, "-O2", &[]).unwrap();
        fs::write(dir.path().join("probe.c"), r#"
#include "zorn_rt.h"
#include <assert.h>
#include <setjmp.h>
#include <string.h>
static jmp_buf done;
static unsigned polls, stop;
static uint32_t fault;
static const char *what;
static void trap(zorn_ctx_t *ctx, uint32_t code, uint32_t site) {
    (void)ctx;
    fault = code; what = zorn_cell_describe()->trap_sites[site].what;
    longjmp(done, 1);
}
static void poll(zorn_ctx_t *ctx, uint32_t site) {
    if (!strcmp(zorn_cell_describe()->trap_sites[site].what, "while k <= bound") && ++polls == stop)
        trap(ctx, ZORN_TRAP_INTERRUPT, site);
}
#define zorn_safepoint poll
#include "generated.c"
#undef zorn_safepoint
static zorn_t_State s;
static void run(int32_t start, int32_t bound, int32_t stride, unsigned stop_at, unsigned stores,
                uint32_t code, const char *site) {
    zorn_host_api_t api = { .trap = trap };
    zorn_ctx_t ctx = { .api = &api };
    s = (zorn_t_State){ .f_start = start, .f_bound = bound, .f_stride = stride };
    polls = fault = 0; stop = stop_at; what = "";
    if (!setjmp(done)) zorn_cell_describe()->step(&ctx, &s, 0.0);
    assert(fault == code && !strcmp(what, site));
    bool expected[5000] = {false};
    int64_t k = start;
    for (unsigned i = 0; i < stores; ++i, k += stride) expected[k-1] = true;
    assert(!memcmp(expected, s.f_flags.e, sizeof expected));
    assert(s.f_after == (code ? 0 : k));
}
int main(void) {
    zorn_host_api_t api = { .trap = trap };
    zorn_ctx_t ctx = { .api = &api };
    s = (zorn_t_State){ .f_fill = true, .f_start = 1, .f_bound = 5001 };
    if (!setjmp(done)) { zorn_cell_describe()->step(&ctx, &s, 0.0); assert(0); }
    assert(fault == ZORN_TRAP_INDEX_OOB && !strcmp(what, "s.flags[i]"));
    for (unsigned i = 0; i < 5000; ++i) assert(s.f_flags.e[i] == (i != 0));
    run(0, -1, 1, 0, 0, 0, "");
    run(2, 5000, 3, 0, 1667, 0, "");
    run(1, 5000, 1, 2, 4096, ZORN_TRAP_INTERRUPT, "while k <= bound");
    run(3, 5000, 0, 2, 1, ZORN_TRAP_INTERRUPT, "while k <= bound");
    run(3, 5000, -1, 2, 1, ZORN_TRAP_INTERRUPT, "while k <= bound");
    run(4999, 5001, 2, 0, 1, ZORN_TRAP_INDEX_OOB, "s.flags[cast<usize>(k - 1)]");
    run(1, 1, INT32_MAX, 0, 1, ZORN_TRAP_INT_OVERFLOW, "k + stride");
    run(0, 1, 1, 0, 0, ZORN_TRAP_CAST_RANGE, "cast<usize>(k - 1)");
    run(INT32_MIN, 1, 1, 0, 0, ZORN_TRAP_INT_OVERFLOW, "k - 1");
    return 0;
}
"#).unwrap();
        let output = Command::new(cc).current_dir(dir.path())
            .args(["-std=c17", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror", "probe.c", "-o", "probe"])
            .output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(Command::new(dir.path().join("probe")).status().unwrap().success(), "{cc}");
    }
}
