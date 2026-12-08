#include "zorn_platform.h"

#include <stdio.h>
#include <stdlib.h>

int main(void) {
    zorn_json_t json = {0};
    const char *error = NULL;
    if (!zorn_platform_write_manifest(&json)) {
        error = "could not encode platform manifest";
    } else {
        size_t len = zorn_json_size(&json);
        if (fwrite(zorn_json_data(&json), 1, len, stdout) != len ||
            fputc('\n', stdout) == EOF || fflush(stdout) == EOF) {
            error = "could not write platform manifest";
        }
    }
    zorn_json_destroy(&json);
    if (!error) return EXIT_SUCCESS;
    fprintf(stderr, "print_platform: %s\n", error);
    return EXIT_FAILURE;
}
