//! Entry-poll sharing and directly constructed repeat chunks preserve interrupt boundaries.

mod common;

use std::fs;
use std::process::Command;

use common::*;

fn probe(dir: &TempDir, cc: &str, opt: &str, source: &str) {
    fs::write(dir.path().join("probe.c"), source).unwrap();
    let output = Command::new(cc).current_dir(dir.path())
        .args(["-std=c17", opt, "-Wall", "-Wextra", "-Wpedantic", "-Werror", "probe.c", "-o", "probe"])
        .output().unwrap();
    assert!(output.status.success(), "{cc}: {}", String::from_utf8_lossy(&output.stderr));
    let output = Command::new(dir.path().join("probe")).output().unwrap();
    assert!(output.status.success(), "{cc}: {}", String::from_utf8_lossy(&output.stderr));
}

const LOOPS: &str = "
struct S { count: u64 }
cell c { state: S; caps: []; }
fn short(inout s: S) -> void {
    for i in 0usize..3usize { s.count += 1; }
}
fn long(inout s: S, n: usize) -> void {
    for i in 0usize..n {
        s.count += 1;
        if i == 2usize { continue; }
    }
}
fn c.init() -> S { return S { count: 0 }; }
fn c.step(inout s: S, dt: f64) -> void {
    short(inout s);
    s.count = 0;
    long(inout s, 5000usize);
}
";

const LOOP_PROBE: &str = r#"
#include "zorn_rt.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>

static unsigned short_entries, long_entries;
static uint64_t count(zorn_ctx_t *ctx)
{
    const zorn_cell_descriptor_t *d = zorn_cell_describe();
    uint64_t value;
    memcpy(&value, (const unsigned char *)ctx->host + d->types[d->state_type].fields[0].offset, sizeof value);
    return value;
}
static void observe_poll(zorn_ctx_t *ctx, uint32_t site)
{
    const zorn_trap_site_t *s = &zorn_cell_describe()->trap_sites[site];
    if (ctx->host && strcmp(s->fn, "short") == 0) {
        assert(strncmp(s->what, "fn short", 8) == 0);
        ++short_entries;
    }
    if (ctx->host && strcmp(s->fn, "long") == 0) {
        if (strncmp(s->what, "fn long", 7) == 0) {
            assert(count(ctx) == 0);
            ++long_entries;
        } else {
            assert(strncmp(s->what, "for i", 5) == 0);
            assert(short_entries == 1 && long_entries == 1 && count(ctx) == 4096);
            atomic_store_explicit(&ctx->poll, ZORN_POLL_INTERRUPT, memory_order_relaxed);
        }
    }
    zorn_safepoint(ctx, site);
}
#define zorn_safepoint observe_poll
#include "generated.c"
#undef zorn_safepoint

static void interrupt(zorn_ctx_t *ctx, uint32_t site)
{
    (void)site;
    assert(count(ctx) == 4096);
    free(ctx->host);
    exit(EXIT_SUCCESS);
}
int main(void)
{
    const zorn_cell_descriptor_t *d = zorn_cell_describe();
    const zorn_host_api_t api = { .safepoint = interrupt };
    zorn_ctx_t ctx = { .api = &api };
    void *state = calloc(1, d->types[d->state_type].size);
    assert(state);
    d->init(&ctx, state);
    ctx.host = state;
    d->step(&ctx, state, 0.0);
    free(state);
    return EXIT_FAILURE;
}
"#;

#[test]
fn entry_poll_covers_first_chunk_and_the_next_chunk_is_interruptible() {
    let ir = program(LOOPS);
    for cc in compilers() {
        for opt in ["-O0", "-O2"] {
            let dir = TempDir::new("entry-loop-poll");
            let built = build(&ir, dir.path(), cc, opt, &[]).unwrap_or_else(|e| panic!("{cc} {opt}: {e}: {}", e.details));
            assert!(built.generated.c_source.contains("/* zorn_entry_safepoint_for_counted_loop */"));
            assert!(built.generated.c_source.contains("goto zorn_g_first"));
            probe(&dir, cc, opt, LOOP_PROBE);
        }
    }
}

const REPEATS: &str = "
struct S { first: [u8; 8], second: [u8; 16] }
cell c { state: S; caps: []; }
fn c.init() -> S { return S { first: [0; _], second: [0; _] }; }
fn c.step(inout s: S, dt: f64) -> void {
    s.first = [1; _];
    s.second = [2; _];
}
";

const REPEAT_PROBE: &str = r#"
#include "zorn_rt.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>

static unsigned repeat_polls, init_entries, init_repeat_polls;
static void observe_poll(zorn_ctx_t *ctx, uint32_t site)
{
    const zorn_trap_site_t *s = &zorn_cell_describe()->trap_sites[site];
    if (!ctx->host && strcmp(s->fn, "c.init") == 0) {
        if (strncmp(s->what, "fn c.init", 9) == 0) ++init_entries;
        if (s->what[0] == '[') ++init_repeat_polls;
    }
    if (ctx->host && s->what[0] == '[' && ++repeat_polls == 2)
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
    const unsigned char *state = ctx->host;
    assert(strcmp(d->trap_sites[site].what, "[2; _]") == 0);
    for (size_t i = 0; i < 8; ++i) assert(state[fields[0].offset + i] == 1);
    for (size_t i = 0; i < 16; ++i) assert(state[fields[1].offset + i] == 0);
    free(ctx->host);
    exit(EXIT_SUCCESS);
}
int main(void)
{
    const zorn_cell_descriptor_t *d = zorn_cell_describe();
    const zorn_host_api_t api = { .safepoint = interrupt };
    zorn_ctx_t ctx = { .api = &api };
    void *state = calloc(1, d->types[d->state_type].size);
    assert(state);
    d->init(&ctx, state);
    /* The init wrapper and function poll at entry; only the second repeat needs another poll. */
    assert(init_entries == 2 && init_repeat_polls == 1);
    ctx.host = state;
    d->step(&ctx, state, 0.0);
    free(state);
    return EXIT_FAILURE;
}
"#;

#[test]
fn constant_repeats_keep_a_poll_between_live_assignments() {
    let ir = program(REPEATS);
    for cc in compilers() {
        let dir = TempDir::new("literal-repeat-poll");
        let built = build(&ir, dir.path(), cc, "-O2", &[]).unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
        assert!(built.generated.c_source.contains("/* zorn_constant_repeat_chunk */"));
        probe(&dir, cc, "-O2", REPEAT_PROBE);
    }
}

const LEAVES: &str = "
struct S { count: u64 }
cell c { state: S; caps: []; }
fn c.init() -> S { return S { count: 0 }; }
fn c.step(inout s: S, dt: f64) -> void {
    s.count = recursive(0);
    for i in 0usize..20usize { s.count = leaf(s.count); }
}
fn recursive(n: u64) -> u64 {
    if n == 0 { return 0; }
    return recursive(n - 1) + 1;
}
fn leaf(n: u64) -> u64 { return n + 1; }
";

const LEAF_PROBE: &str = r#"
#include "zorn_rt.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>

static unsigned leaves;
static void observe_poll(zorn_ctx_t *ctx, uint32_t site)
{
    const zorn_trap_site_t *s = &zorn_cell_describe()->trap_sites[site];
    if (ctx->host && strcmp(s->fn, "leaf") == 0 && ++leaves == 11)
        atomic_store_explicit(&ctx->poll, ZORN_POLL_INTERRUPT, memory_order_relaxed);
    zorn_safepoint(ctx, site);
}
#define zorn_safepoint observe_poll
#include "generated.c"
#undef zorn_safepoint

static void interrupt(zorn_ctx_t *ctx, uint32_t site)
{
    const zorn_cell_descriptor_t *d = zorn_cell_describe();
    uint64_t count;
    memcpy(&count, (const unsigned char *)ctx->host + d->types[d->state_type].fields[0].offset, sizeof count);
    assert(strcmp(d->trap_sites[site].fn, "leaf") == 0);
    assert(leaves == 11 && count == 10);
    free(ctx->host);
    exit(EXIT_SUCCESS);
}
int main(void)
{
    const zorn_cell_descriptor_t *d = zorn_cell_describe();
    const zorn_host_api_t api = { .safepoint = interrupt };
    zorn_ctx_t ctx = { .api = &api };
    void *state = calloc(1, d->types[d->state_type].size);
    assert(state);
    d->init(&ctx, state);
    ctx.host = state;
    d->step(&ctx, state, 0.0);
    free(state);
    return EXIT_FAILURE;
}
"#;

#[test]
fn inlined_leaf_still_polls_every_entry_and_recursive_functions_remain_checked() {
    let ir = program(LEAVES);
    for cc in compilers() {
        for opt in ["-O0", "-O2"] {
            let dir = TempDir::new("inline-leaf-poll");
            let built = build(&ir, dir.path(), cc, opt, &[]).unwrap_or_else(|e| panic!("{cc} {opt}: {e}: {}", e.details));
            assert!(built.generated.c_source.contains("static inline __attribute__((always_inline)) uint64_t zorn_fn_leaf("));
            assert!(!built.generated.c_source.contains("static inline __attribute__((always_inline)) uint64_t zorn_fn_recursive("));
            assert!(built.generated.checked_functions.iter().any(|name| name == "zorn_fn_recursive"));
            probe(&dir, cc, opt, LEAF_PROBE);
        }
    }
}

const LEAF_LIMIT: &str = "
struct S { data: Bytes, count: u64 }
cell c { state: S; caps: []; }
fn c.init() -> S { return S { data: bytes_new(), count: 0 }; }
fn c.step(inout s: S, dt: f64) -> void {
    bytes_push(inout s.data, 1);
    s.count = leaf(s.count);
}
fn leaf(n: u64) -> u64 { return n + 1; }
";

const LEAF_LIMIT_PROBE: &str = r#"
#include "zorn_rt.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>

static void grow(zorn_ctx_t *ctx, zorn_bytes_t *bytes, uint32_t site)
{
    (void)site;
    bytes->data = malloc(16);
    assert(bytes->data);
    bytes->cap = 16;
    /* A returning host service can update the host-owned stack limit. */
    ctx->stack_limit = UINTPTR_MAX;
}
static void trap(zorn_ctx_t *ctx, uint32_t code, uint32_t site)
{
    const zorn_cell_descriptor_t *d = zorn_cell_describe();
    zorn_bytes_t *bytes = (zorn_bytes_t *)((unsigned char *)ctx->host + d->types[d->state_type].fields[0].offset);
    assert(code == ZORN_TRAP_STACK_OVERFLOW);
    assert(strcmp(d->trap_sites[site].fn, "leaf") == 0);
    free(bytes->data);
    free(ctx->host);
    exit(EXIT_SUCCESS);
}
#include "generated.c"
int main(void)
{
    const zorn_cell_descriptor_t *d = zorn_cell_describe();
    const zorn_host_api_t api = { .bytes_grow = grow, .trap = trap };
    zorn_ctx_t ctx = { .api = &api };
    void *state = calloc(1, d->types[d->state_type].size);
    assert(state);
    d->init(&ctx, state);
    ctx.host = state;
    d->step(&ctx, state, 0.0);
    free(state);
    return EXIT_FAILURE;
}
"#;

#[test]
fn inlined_leaf_checks_the_current_stack_limit_after_a_host_callback() {
    let ir = program(LEAF_LIMIT);
    for cc in compilers() {
        for opt in ["-O0", "-O2"] {
            let dir = TempDir::new("inline-leaf-stack-limit");
            build(&ir, dir.path(), cc, opt, &[]).unwrap_or_else(|e| panic!("{cc} {opt}: {e}: {}", e.details));
            probe(&dir, cc, opt, LEAF_LIMIT_PROBE);
        }
    }
}

const EFFECTFUL_BOUND: &str = "
struct S { count: u64 }
cell c { state: S; caps: []; }
fn bound(inout s: S) -> usize { s.count = 7; return 10usize; }
fn work(inout s: S) -> void {
    for i in 0usize..bound(inout s) { s.count += 1; }
}
fn c.init() -> S { return S { count: 0 }; }
fn c.step(inout s: S, dt: f64) -> void { work(inout s); }
";

const EFFECTFUL_BOUND_PROBE: &str = r#"
#include "zorn_rt.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>

static void observe_poll(zorn_ctx_t *ctx, uint32_t site)
{
    const zorn_trap_site_t *s = &zorn_cell_describe()->trap_sites[site];
    if (ctx->host && strcmp(s->fn, "work") == 0 && strncmp(s->what, "for i", 5) == 0)
        atomic_store_explicit(&ctx->poll, ZORN_POLL_INTERRUPT, memory_order_relaxed);
    zorn_safepoint(ctx, site);
}
#define zorn_safepoint observe_poll
#include "generated.c"
#undef zorn_safepoint

static void interrupt(zorn_ctx_t *ctx, uint32_t site)
{
    const zorn_cell_descriptor_t *d = zorn_cell_describe();
    uint64_t count;
    memcpy(&count, (const unsigned char *)ctx->host + d->types[d->state_type].fields[0].offset, sizeof count);
    assert(strcmp(d->trap_sites[site].fn, "work") == 0 && count == 7);
    free(ctx->host);
    exit(EXIT_SUCCESS);
}
int main(void)
{
    const zorn_cell_descriptor_t *d = zorn_cell_describe();
    const zorn_host_api_t api = { .safepoint = interrupt };
    zorn_ctx_t ctx = { .api = &api };
    void *state = calloc(1, d->types[d->state_type].size);
    assert(state);
    d->init(&ctx, state);
    ctx.host = state;
    d->step(&ctx, state, 0.0);
    free(state);
    return EXIT_FAILURE;
}
"#;

#[test]
fn effectful_loop_bound_runs_before_its_own_poll() {
    let ir = program(EFFECTFUL_BOUND);
    for cc in compilers() {
        let dir = TempDir::new("effectful-loop-bound");
        build(&ir, dir.path(), cc, "-O2", &[]).unwrap_or_else(|e| panic!("{cc}: {e}: {}", e.details));
        probe(&dir, cc, "-O2", EFFECTFUL_BOUND_PROBE);
    }
}
