/* Counter patch (base C1) importing zorn_log_str under a canonical signature that
 * differs from the platform's in one byte: E_IMPORT_UNAVAILABLE. */
#include "zorn_rt.h"

#define zorn_cell_describe zorn_fx_base_describe
const zorn_cell_descriptor_t *zorn_fx_base_describe(void);
#define FIXTURE_COUNTER
#define COUNTER_IR H64("c9c9c9c9")
#define COUNTER_BASE IR_C1
#define COUNTER_IMPORT IMPORT_LOG
#define COUNTER_CAP_NAME "log"
#define COUNTER_DESTROY 1
#include "cell_fixture.h"
#undef zorn_cell_describe

/* "... -> void" with its last byte changed. */
static const zorn_import_t badsig_imports[] = {{"zorn_log_str", "fn zorn_log_str(in str) caps [log] -> voif", "log"}};

static zorn_cell_descriptor_t badsig_descriptor;

const zorn_cell_descriptor_t *zorn_cell_describe(void)
{
    badsig_descriptor = *zorn_fx_base_describe();
    badsig_descriptor.imports = badsig_imports;
    return &badsig_descriptor;
}
