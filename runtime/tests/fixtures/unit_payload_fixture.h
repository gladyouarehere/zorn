/* An eval unit whose result is a Copy payload enum (DESIGN.md §10.6.3):
 * enum ParseResult { Ok(i64), Err(usize), Empty }, returning Ok(state.amount).
 * UNIT_PAYLOAD_BAD gives the Err variant a payload type outside the table, which
 * the host refuses at load time (E_LOAD_FAILED). */
#include "unit_fixture.h"

typedef struct zorn_t_ParseResult {
    uint32_t tag;
    union { int64_t v0; uint64_t v1; } payload;
} zorn_t_ParseResult;
_Static_assert(sizeof(zorn_t_ParseResult) == 16, "IDL sizeof mismatch: ParseResult");
_Static_assert(_Alignof(zorn_t_ParseResult) == 8, "IDL alignof mismatch: ParseResult");
_Static_assert(offsetof(zorn_t_ParseResult, payload) == 8, "IDL offsetof mismatch: ParseResult.payload");

enum { T_I64, T_USIZE, T_RESULT, T_COUNT };
#ifdef UNIT_PAYLOAD_BAD
#define ERR_PAYLOAD T_COUNT
#else
#define ERR_PAYLOAD T_USIZE
#endif
static const char *const variants[] = {"Ok", "Err", "Empty"};
static const zorn_field_desc_t payloads[] = {
    {"Ok", T_I64, 8}, {"Err", ERR_PAYLOAD, 8}, {"Empty", UINT32_MAX, 8},
};
static const zorn_type_desc_t types[T_COUNT] = {
    [T_I64] = {ZORN_K_I64, 8, 8, 1, "i64", H64("bd000014"), 0, 0, 0, NULL, NULL},
    [T_USIZE] = {ZORN_K_USIZE, 8, 8, 1, "usize", H64("bd000019"), 0, 0, 0, NULL, NULL},
    [T_RESULT] = {ZORN_K_PAYLOAD_ENUM, sizeof(zorn_t_ParseResult), 8, 1, "ParseResult", H64("bd000030"),
                  0, 3, offsetof(zorn_t_ParseResult, payload), payloads, variants},
};
static const zorn_trap_site_t sites[] = {{"<eval>", 1, 1, "parse(in state)"}};

static void eval(zorn_ctx_t *ctx, const void *state, void *out)
{
    ZORN_ENTER(ctx, 0);
    zorn_t_ParseResult r = {0};
    r.payload.v0 = ((const unit_state_t *)state)->amount;
    *(zorn_t_ParseResult *)out = r;
}

static const zorn_unit_descriptor_t descriptor = {
    .abi_version = ZORN_RT_ABI_VERSION, .descriptor_size = sizeof(zorn_unit_descriptor_t),
    .kind = ZORN_UNIT_EVAL, .cell_name = UNIT_NAME, .base_ir_hash = UNIT_IR2,
    .state_type_hash = UNIT_STATE, .source = "parse(in state)",
    .types = types, .type_count = T_COUNT, .result_type = T_RESULT,
    .trap_sites = sites, .trap_site_count = 1, .run_eval = eval,
};

const zorn_unit_descriptor_t *zorn_unit_describe(void) { return &descriptor; }
