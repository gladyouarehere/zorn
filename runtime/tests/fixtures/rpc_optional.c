#include "cell_fixture.h"

#define OPT_IR H64("5e615e61")
#define OPT_STATE H64("5e625e62")

typedef struct { int64_t x; } point_t;
typedef struct { uint8_t tag; point_t value; } option_t;
typedef struct { option_t focus; } state_t;

enum { T_I64, T_POINT, T_OPTION, T_STATE };
static const zorn_field_desc_t point_fields[] = {{"x", T_I64, offsetof(point_t, x)}};
static const zorn_field_desc_t state_fields[] = {{"focus", T_OPTION, offsetof(state_t, focus)}};
static const zorn_type_desc_t types[] = {
    [T_I64] = {ZORN_K_I64, 8, 8, 1, "i64", HASH_I64, 0, 0, 0, NULL, NULL},
    [T_POINT] = {ZORN_K_STRUCT, sizeof(point_t), _Alignof(point_t), 1,
                 "Point", H64("5e635e63"), 0, 1, 0, point_fields, NULL},
    [T_OPTION] = {ZORN_K_OPTION, sizeof(option_t), _Alignof(option_t), 1,
                  "Option<Point>", H64("5e645e64"), T_POINT, 0, offsetof(option_t, value), NULL, NULL},
    [T_STATE] = {ZORN_K_STRUCT, sizeof(state_t), _Alignof(state_t), 1,
                 "OptionalState", OPT_STATE, 0, 1, 0, state_fields, NULL},
};
static const zorn_trap_site_t sites[] = {
    {"optional.init", 1, 1, "init"}, {"optional.step", 2, 1, "step"}, {"optional.invariant", 3, 1, "invariant"},
};

static void init(zorn_ctx_t *ctx, void *out)
{
    ZORN_ENTER(ctx, 0);
    *(state_t *)out = (state_t){0};
}

static void step(zorn_ctx_t *ctx, void *state, double dt)
{
    ZORN_ENTER(ctx, 1);
    (void)dt;
    ((state_t *)state)->focus = (option_t){1, {17}};
}

static int32_t check(zorn_ctx_t *ctx, const void *state)
{
    ZORN_ENTER(ctx, 2);
    (void)state;
    return -1;
}

static const zorn_cell_descriptor_t descriptor = {
    .abi_version = ZORN_RT_ABI_VERSION, .descriptor_size = sizeof(zorn_cell_descriptor_t),
    .cell_name = "optional", .ir_hash = OPT_IR, .state_type_hash = OPT_STATE,
    .types = types, .type_count = sizeof(types) / sizeof(types[0]), .state_type = T_STATE,
    .trap_sites = sites, .trap_site_count = sizeof(sites) / sizeof(sites[0]),
    .init = init, .step = step, .check_invariants = check,
};

const zorn_cell_descriptor_t *zorn_cell_describe(void) { return &descriptor; }
