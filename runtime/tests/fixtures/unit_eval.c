#include "unit_fixture.h"

enum {
#define TYPE_ID(kind, name, type, text, hash) T_##kind,
    UNIT_SCALARS(TYPE_ID)
#undef TYPE_ID
    T_ENUM, T_ARRAY, T_OPTION, T_HANDLE, T_RESULT,
};
static const char *const choices[] = {"Low", "High"};
static const zorn_field_desc_t fields[] = {
#define FIELD(kind, name, type, text, hash) {#name, T_##kind, offsetof(unit_result_t, name)},
    UNIT_SCALARS(FIELD)
#undef FIELD
    {"choice", T_ENUM, offsetof(unit_result_t, choice)},
    {"a", T_ARRAY, offsetof(unit_result_t, a)},
    {"b", T_ARRAY, offsetof(unit_result_t, b)},
    {"some", T_OPTION, offsetof(unit_result_t, some)},
    {"none", T_OPTION, offsetof(unit_result_t, none)},
    {"handle", T_HANDLE, offsetof(unit_result_t, handle)},
};
static const zorn_type_desc_t types[] = {
#define SCALAR(kind, name, type, text, hash) \
    [T_##kind] = {ZORN_K_##kind, sizeof(type), _Alignof(type), 1, text, H64(hash), 0, 0, 0, NULL, NULL},
    UNIT_SCALARS(SCALAR)
#undef SCALAR
    [T_ENUM] = {ZORN_K_ENUM, 4, 4, 1, "Choice", H64("bd000020"), 0, 2, 0, NULL, choices},
    [T_ARRAY] = {ZORN_K_ARRAY, UNIT_COUNT, 1, 1, "[u8; 65]", H64("bd000021"),
                 T_U8, UNIT_COUNT, 0, NULL, NULL},
    [T_OPTION] = {ZORN_K_OPTION, sizeof(unit_option_t), _Alignof(unit_option_t), 1,
                  "Option<i64>", H64("bd000022"), T_I64, 0, offsetof(unit_option_t, value), NULL, NULL},
    [T_HANDLE] = {ZORN_K_HANDLE, sizeof(zorn_handle_t), _Alignof(zorn_handle_t), 1,
                  "Handle<i64>", H64("bd000023"), T_I64, 0, 0, NULL, NULL},
    [T_RESULT] = {ZORN_K_STRUCT, sizeof(unit_result_t), _Alignof(unit_result_t), 1,
                  "UnitResult", UNIT_RESULT, 0, sizeof(fields) / sizeof(fields[0]), 0, fields, NULL},
};
static const zorn_import_t imports[] = {{"zorn_sqrt_f64", "fn zorn_sqrt_f64(f64) -> f64", NULL}};
static const zorn_trap_site_t sites[] = {{"<eval>", 1, 1, "query"}, {"<eval>", 2, 3, "assert false"},
                                       {"<eval>", 3, 4, "while true"}, {"<eval>", 4, 5, "arena_alloc"}};

static void eval(zorn_ctx_t *ctx, const void *state, void *out)
{
    ZORN_ENTER(ctx, 0);
    const unit_state_t *s = state;
    double root = ((double (*)(zorn_ctx_t *, double))ctx->imports[0])(ctx, 9.0);
    if (root != 3.0) zorn_trap(ctx, ZORN_TRAP_ASSERT, 0);
    if (s->amount % 4 == 1) {
        zorn_arena_t scratch;
        ctx->api->arena_init(ctx, &scratch, sizeof(int64_t), _Alignof(int64_t));
        for (int64_t i = 0; i < 40; ++i) {
            zorn_safepoint(ctx, 3);
            (void)ctx->api->arena_alloc(ctx, &scratch, &i, sizeof(i), 3);
        }
        zorn_trap(ctx, ZORN_TRAP_ASSERT, 1);
    }
    if (s->amount % 4 == 2)
        for (;;) zorn_safepoint(ctx, 2);
    *(unit_result_t *)out = (unit_result_t){
        .flag = true, .i8 = INT8_MIN, .i16 = INT16_MIN, .i32 = INT32_MIN, .i64 = INT64_MIN,
        .u8 = UINT8_MAX, .u16 = UINT16_MAX, .u32 = UINT32_MAX, .u64 = UINT64_MAX, .usize = 65537,
        .f32 = 0.125f, .f64 = root, .choice = 1,
        .a = {[64] = 45}, .b = {[64] = 67},
        .some = {1, s->amount}, .none = {0, 999}, .handle = {0, 1},
    };
}

static const zorn_unit_descriptor_t descriptor = {
    .abi_version = ZORN_RT_ABI_VERSION, .descriptor_size = sizeof(zorn_unit_descriptor_t),
    .kind = ZORN_UNIT_EVAL, .cell_name = UNIT_NAME, .base_ir_hash = UNIT_IR2,
    .state_type_hash = UNIT_STATE, .source = "query(in state)",
    .types = types, .type_count = sizeof(types) / sizeof(types[0]), .result_type = T_RESULT,
    .trap_sites = sites, .trap_site_count = sizeof(sites) / sizeof(sites[0]),
    .imports = imports, .import_count = 1, .run_eval = eval,
};

const zorn_unit_descriptor_t *zorn_unit_describe(void) { return &descriptor; }
