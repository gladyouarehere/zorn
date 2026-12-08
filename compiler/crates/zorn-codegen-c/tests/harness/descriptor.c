#include "zorn_rt.h"
#include "zorn_reflect.h"

#include <assert.h>
#include <inttypes.h>
#include <setjmp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    uint8_t tag;
    uint64_t value;
} option_u64_t;

typedef struct {
    uint8_t ticks;
    uint64_t value;
    option_u64_t maybe;
    uint32_t phase;
    zorn_arena_t samples;
} state_t;

_Static_assert(offsetof(state_t, value) > 1, "the fixture needs padding");

static const uint64_t matching_input[] = {UINT64_C(0x100000007), 9, 13};
static const uint64_t distinct_input[] = {3, 5, 7};
enum { STEPS = sizeof matching_input / sizeof *matching_input };

typedef struct {
    zorn_ctx_t ctx;
    zorn_fnptr_t imports[2];
    zorn_domain_t *domain;
    unsigned char *state;
    const uint64_t *input;
    const char *text;
    size_t text_len, reads, logs;
    jmp_buf *handler;
    uint32_t trap_code, trap_site;
} instance_t;

static uint64_t recorded_clock(zorn_ctx_t *ctx)
{
    instance_t *p = ctx->host;
    assert(p->reads < STEPS);
    return p->input[p->reads++];
}

static uint64_t alternate_clock(zorn_ctx_t *ctx)
{
    return 100 + recorded_clock(ctx);
}

static void log_text(zorn_ctx_t *ctx, zorn_str_t text)
{
    instance_t *p = ctx->host;
    assert(text.len == p->text_len);
    assert(memcmp(text.ptr, p->text, text.len) == 0);
    p->logs++;
}

static void trap(zorn_ctx_t *ctx, uint32_t code, uint32_t site)
{
    instance_t *p = ctx->host;
    assert(p->handler);
    p->trap_code = code;
    p->trap_site = site;
    longjmp(*p->handler, 1);
}

static void arena_init(zorn_ctx_t *ctx, zorn_arena_t *a, uint32_t size, uint32_t align)
{
    (void)ctx;
    zorn_arena_init_in(a, size, align);
}

static void arena_destroy(zorn_ctx_t *ctx, zorn_arena_t *a)
{
    instance_t *p = ctx->host;
    zorn_arena_destroy_in(p->domain, a);
}

static zorn_handle_t arena_alloc(zorn_ctx_t *ctx, zorn_arena_t *a, const void *value,
                               uint32_t size, uint32_t site)
{
    instance_t *p = ctx->host;
    zorn_handle_t handle;
    if (!zorn_arena_alloc_in(p->domain, a, value, size, &handle)) zorn_trap(ctx, ZORN_TRAP_OOM, site);
    return handle;
}

static const zorn_host_api_t api = {
    .abi_version = ZORN_RT_ABI_VERSION,
    .api_size = sizeof api,
    .trap = trap,
    .arena_init = arena_init,
    .arena_destroy = arena_destroy,
    .arena_alloc = arena_alloc,
};

static void start(const zorn_cell_descriptor_t *d, instance_t *p, bool distinct)
{
    assert(d->import_count == 2);
    for (size_t i = 0; i < d->import_count; i++) {
        const char *name = d->imports[i].name;
        if (strcmp(name, "zorn_clock_now_ns") == 0) {
            p->imports[i] = (zorn_fnptr_t)(distinct ? alternate_clock : recorded_clock);
        } else {
            assert(strcmp(name, "zorn_log_str") == 0);
            p->imports[i] = (zorn_fnptr_t)log_text;
        }
    }
    p->ctx.api = &api;
    p->ctx.imports = p->imports;
    p->ctx.host = p;
    p->input = distinct ? distinct_input : matching_input;
    p->text = distinct ? "x\0yz" : "a\0b";
    p->text_len = distinct ? 4 : 3;
    p->domain = zorn_domain_create(0);
    assert(p->domain);
    p->state = malloc(sizeof(state_t));
    assert(p->state);
    d->init(&p->ctx, p->state);
    assert(d->check_invariants(&p->ctx, p->state) == -1);
}

static void finish(instance_t *p)
{
    zorn_domain_destroy(p->domain);
    free(p->state);
}

static void step(const zorn_cell_descriptor_t *d, instance_t *p, double dt)
{
    jmp_buf handler;
    p->handler = &handler;
    if (setjmp(handler) == 0) d->step(&p->ctx, p->state, dt);
    p->handler = NULL;
}

static void expect(const instance_t *p, size_t ticks, uint64_t value, uint32_t code)
{
    state_t state;
    memcpy(&state, p->state, sizeof state);
    assert(state.ticks == ticks && state.value == value);
    assert(p->reads == ticks && p->logs == ticks);
    assert(p->trap_code == code);
}

static void pad(instance_t *p, int byte)
{
    /* Only the gap between the u8 and u64 differs; all Zorn values stay equal. */
    memset(p->state + 1, byte, offsetof(state_t, value) - 1);
}

static void expect_reflected(const zorn_cell_descriptor_t *d, instance_t *a, instance_t *b,
                              size_t ticks, uint64_t value)
{
    zorn_arena_t aa, ab;
    memcpy(&aa, a->state + offsetof(state_t, samples), sizeof aa);
    memcpy(&ab, b->state + offsetof(state_t, samples), sizeof ab);
    assert(a->state != b->state && aa.slots && ab.slots && aa.slots != ab.slots);
    assert(aa.gens && ab.gens && aa.gens != ab.gens);

    pad(a, 0x55);
    pad(b, 0xaa);
    zorn_json_t ja = {0}, jb = {0};
    zorn_reflect_page_t page;
    assert(zorn_reflect_write(d->types, d->state_type, a->state, NULL, &ja, &page));
    assert(zorn_reflect_write(d->types, d->state_type, b->state, NULL, &jb, &page));
    char expected[192];
    int n = snprintf(expected, sizeof expected,
        "{\"ticks\":%zu,\"value\":%" PRIu64 ",\"maybe\":{\"some\":17},\"phase\":\"Amber\","
        "\"samples\":{\"len\":1,\"slots\":1,\"items\":[{\"handle\":{\"index\":0,\"gen\":1},\"value\":9}]}}",
        ticks, value);
    assert(n > 0 && (size_t)n < sizeof expected);
    assert(zorn_json_size(&ja) == (size_t)n && zorn_json_size(&jb) == (size_t)n);
    assert(memcmp(zorn_json_data(&ja), zorn_json_data(&jb), (size_t)n) == 0);
    assert(memcmp(zorn_json_data(&ja), expected, (size_t)n) == 0);
    zorn_json_destroy(&ja);
    zorn_json_destroy(&jb);
}

static void dump_tables(const zorn_cell_descriptor_t *d)
{
    static const char *const kinds[] = {
        [ZORN_K_BOOL] = "bool", [ZORN_K_I8] = "i8", [ZORN_K_I16] = "i16", [ZORN_K_I32] = "i32",
        [ZORN_K_I64] = "i64", [ZORN_K_U8] = "u8", [ZORN_K_U16] = "u16", [ZORN_K_U32] = "u32",
        [ZORN_K_U64] = "u64", [ZORN_K_USIZE] = "usize", [ZORN_K_F32] = "f32", [ZORN_K_F64] = "f64",
        [ZORN_K_ENUM] = "enum", [ZORN_K_STRUCT] = "struct", [ZORN_K_ARRAY] = "array",
        [ZORN_K_OPTION] = "option", [ZORN_K_HANDLE] = "handle", [ZORN_K_ARENA] = "arena",
        [ZORN_K_SEQ] = "seq",
        [ZORN_K_STRING] = "string",
    };
    assert(!d->base_ir_hash && !d->migrate_from_hash && !d->migrate);
    puts(d->manifest_json);
    printf("%u %s %s %s\n", d->abi_version, d->cell_name, d->ir_hash, d->state_type_hash);
    printf("%u %u %u %u %u %u\n", d->type_count, d->state_type, d->trap_site_count,
           d->import_count, d->cap_count, d->invariant_count);
    const zorn_type_desc_t *state = &d->types[d->state_type];
    printf("%s %u %u\n", state->name, state->size, state->align);
    for (uint32_t i = 0; i < d->type_count; i++) {
        const zorn_type_desc_t *t = &d->types[i];
        assert(t->kind < sizeof kinds / sizeof kinds[0] && kinds[t->kind]);
        printf("type %u %s %s %s %u %u %u\n", i, t->name, t->type_hash, kinds[t->kind],
               t->size, t->align, t->is_copy);
        if (t->kind == ZORN_K_STRUCT) {
            printf("fields %u\n", t->count);
            for (uint32_t j = 0; j < t->count; j++) {
                const zorn_field_desc_t *f = &t->fields[j];
                printf("%s %u %u\n", f->name, f->type, f->offset);
            }
        } else if (t->kind == ZORN_K_ENUM) {
            printf("variants %u\n", t->count);
            for (uint32_t j = 0; j < t->count; j++) puts(t->variants[j]);
        }
        if (t->kind == ZORN_K_ARRAY || t->kind == ZORN_K_OPTION || t->kind == ZORN_K_HANDLE ||
            t->kind == ZORN_K_ARENA || t->kind == ZORN_K_SEQ) printf("elem %u\n", t->elem);
        if (t->kind == ZORN_K_OPTION) printf("payload %u\n", t->payload_offset);
        if (t->kind == ZORN_K_ARRAY) printf("length %u\n", t->count);
    }
    for (uint32_t i = 0; i < d->import_count; i++) {
        const zorn_import_t *import = &d->imports[i];
        printf("%s\t%s\t%s\n", import->name, import->sig, import->cap ? import->cap : "-");
    }
    for (uint32_t i = 0; i < d->cap_count; i++) puts(d->caps[i]);
    for (uint32_t i = 0; i < d->invariant_count; i++) printf("%u %s\n", i, d->invariants[i]);
}

int main(int argc, char **argv)
{
    assert(argc == 2);
    const zorn_cell_descriptor_t *d = zorn_cell_describe();
    assert(d->abi_version == ZORN_RT_ABI_VERSION && d->descriptor_size == sizeof *d);
    assert(d->state_type < d->type_count && d->types[d->state_type].size == sizeof(state_t));
    assert(d->types[d->state_type].align == _Alignof(state_t));
    assert(d->invariant_count == 2);
    if (strcmp(argv[1], "tables") == 0) {
        dump_tables(d);
        return 0;
    }
    const bool with_destroy = strcmp(argv[1], "with-destroy") == 0;
    if (with_destroy || strcmp(argv[1], "without-destroy") == 0) {
        assert((d->destroy != NULL) == with_destroy);
        if (with_destroy) {
            instance_t p = {0};
            start(d, &p, false);
            d->destroy(&p.ctx, p.state);
            expect(&p, 0, 42, 0);
            finish(&p);
        }
        return 0;
    }

    if (strcmp(argv[1], "invariants") == 0) {
        instance_t p = {0};
        start(d, &p, false);
        const uint64_t zero = 0;
        memcpy(p.state + offsetof(state_t, value), &zero, sizeof zero);
        assert(d->check_invariants(&p.ctx, p.state) == 1);
        p.state[offsetof(state_t, ticks)] = 4;
        assert(d->check_invariants(&p.ctx, p.state) == 0);
        finish(&p);
        return 0;
    }

    const bool determinism = strcmp(argv[1], "determinism") == 0;
    assert(determinism || strcmp(argv[1], "abi") == 0);

    instance_t a = {0}, b = {0}, c = {0};
    start(d, &a, false);
    start(d, &c, true);
    expect(&a, 0, 1, 0);
    expect(&c, 0, 1, 0);
    if (determinism) {
        start(d, &b, false);
        expect(&b, 0, 1, 0);
        expect_reflected(d, &a, &b, 0, 1);
    }

    uint64_t matching_value = 1, distinct_value = 1;
    const size_t steps = determinism ? STEPS : 1;
    for (size_t i = 0; i < steps; i++) {
        if (determinism) {
            pad(&a, 0x55);
            pad(&b, 0xaa);
        }
        step(d, &a, 1.0);
        step(d, &c, 2.0);
        matching_value += matching_input[i] + 1;
        distinct_value += distinct_input[i] + 102;

        const uint32_t code = i + 1 == STEPS ? ZORN_TRAP_DIV_ZERO : 0;
        if (determinism) {
            step(d, &b, 1.0);
            expect(&b, i + 1, matching_value, code);
            if (code) {
                assert(a.trap_site == b.trap_site && a.trap_site < d->trap_site_count);
                const zorn_trap_site_t *site = &d->trap_sites[a.trap_site];
                assert(strcmp(site->fn, "counter.step") == 0);
                assert(strcmp(site->what, "s.value / divisor") == 0);
            }
        }
        expect(&a, i + 1, matching_value, code);
        expect(&c, i + 1, distinct_value, 0);
        if (determinism) expect_reflected(d, &a, &b, i + 1, matching_value);
    }

    finish(&a);
    if (determinism) finish(&b);
    finish(&c);
    return 0;
}
