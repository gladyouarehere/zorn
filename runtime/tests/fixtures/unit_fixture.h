#ifndef UNIT_FIXTURE_H
#define UNIT_FIXTURE_H

#include "cell_fixture.h"

#define UNIT_NAME "unit_cell"
#define UNIT_IR1 H64("bd000001")
#define UNIT_IR2 H64("bd000002")
#define UNIT_STATE H64("bd000003")
#define UNIT_RESULT H64("bd000004")
#define UNIT_EXEC_SOURCE "state.amount += 4;\nreturn arena_len(in state.items);"
#define UNIT_REPAIR_SOURCE "state.amount = 3;"
#define UNIT_INVARIANT "state.amount > 0"
#define UNIT_COUNT 65

typedef struct unit_state {
    int64_t amount;
    zorn_arena_t items;
} unit_state_t;

#define UNIT_SCALARS(X) \
    X(BOOL, flag, bool, "bool", "bd000010") \
    X(I8, i8, int8_t, "i8", "bd000011") \
    X(I16, i16, int16_t, "i16", "bd000012") \
    X(I32, i32, int32_t, "i32", "bd000013") \
    X(I64, i64, int64_t, "i64", "bd000014") \
    X(U8, u8, uint8_t, "u8", "bd000015") \
    X(U16, u16, uint16_t, "u16", "bd000016") \
    X(U32, u32, uint32_t, "u32", "bd000017") \
    X(U64, u64, uint64_t, "u64", "bd000018") \
    X(USIZE, usize, size_t, "usize", "bd000019") \
    X(F32, f32, float, "f32", "bd00001a") \
    X(F64, f64, double, "f64", "bd00001b")

typedef struct unit_option {
    uint8_t tag;
    int64_t value;
} unit_option_t;

typedef struct unit_result {
#define MEMBER(kind, name, type, text, hash) type name;
    UNIT_SCALARS(MEMBER)
#undef MEMBER
    uint32_t choice;
    uint8_t a[UNIT_COUNT], b[UNIT_COUNT];
    unit_option_t some, none;
    zorn_handle_t handle;
} unit_result_t;

#endif
