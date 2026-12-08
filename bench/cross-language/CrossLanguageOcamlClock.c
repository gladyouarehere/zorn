#include <time.h>
#include <caml/alloc.h>
#include <caml/fail.h>
#include <caml/mlvalues.h>

CAMLprim value cross_language_clock_ns(value unit) {
    struct timespec ts;
    (void)unit;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0)
        caml_failwith("clock_gettime failed");
    return Val_long((intnat)ts.tv_sec * 1000000000 + ts.tv_nsec);
}
