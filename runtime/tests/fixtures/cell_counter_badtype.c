/* A payload enum (DESIGN.md §10.6.3) whose payload variant is not at the common
 * payload offset: the host refuses the bundle at load time (E_LOAD_FAILED). */
#define FIXTURE_COUNTER
#define COUNTER_IR IR_CT
#define COUNTER_BASE IR_C1
#include "zorn_rt.h"
static const char *const bad_variants[] = {"Ok", "Empty"};
static const zorn_field_desc_t bad_payloads[] = {{"Ok", 0, 16}, {"Empty", UINT32_MAX, 8}};
#define COUNTER_EXTRA_TYPE {ZORN_K_PAYLOAD_ENUM, 24, 8, 1, "Bad", H64("c9c9c9ff"), 0, 2, 8, bad_payloads, bad_variants}
#include "cell_fixture.h"
