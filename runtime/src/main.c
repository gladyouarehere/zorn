#define _XOPEN_SOURCE 700
/* zorn-host: runs one cell behind a control stream (DESIGN.md §§7.2, 8.1–8.2, 8.5.1). */
#include "zorn_host.h"
#include "zorn_json.h"
#include "zorn_platform.h"
#include "zorn_profile.h"
#include "zorn_rpc.h"
#include "zorn_store.h"
#include "zorn_transfer.h"
#include "zorn_unit.h"

#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

/* One line per extension (tk-3398c4, tk-9abf8f, ...). Unknown flags are offered to
 * each parse_flag; pre_create runs before zorn_host_create, post_create after. */
static const zorn_host_ext_t *const extensions[] = {
    &zorn_ext_transfer, /* first: --await-seed supplies the cell before the store opens */
    &zorn_ext_store,
    &zorn_ext_unit,
    NULL,
};

#define EXIT_USAGE 2
#define EXIT_START 1
#define PATH_BYTES 4096

/* zorn-host [<cell.so>] [--tick-ms 16] [--dt nominal|measured] [--max-ticks N]
 *                [--socket-dir DIR] [--grant a,b] [--step-deadline-ms N]
 *                [--on-fault park|exit|restore] [--check-invariants never|tick|N]
 *                [--snapshots N] [--mem-limit BYTES] [--request-timeout-ms N] [--paused]
 *                [--store [DIR]] [--restore] [--checkpoint-every N] [--expect-cell NAME]
 *                [--control-fd FD] [--stdout-fd FD] [--stderr-fd FD] [--arg VALUE]...
 *                [--native-adapter ABSOLUTE_DSO]
 *                [--cli-launch foreground|detached]
 *                [--await-seed] [--transfer-storage BYTES] [--transfer-handles N]
 *                [--transfer-idle-ms MS]   (managed wire 3, zorn_transfer.h)
 * zorn-host --print-platform
 * An extension's pre_create may supply the cell (the stored head with --store). */

typedef struct options {
    const char *cell, *socket_dir;
    const char *cli_launch;
    const char *native_adapter;
    bool store_requested;
    bool print_platform;
    int control_fd;
    uint32_t request_timeout_ms;
    char **grants;
    uint32_t grant_count;
    char *grant_buf;
    const char **args; /* program arguments, in order (DESIGN.md §10.6.5) */
    size_t arg_count;
} options_t;

/* ---- Structured start-up errors (one JSON object on stderr) ---------------- */

static int fail_error(const zorn_host_error_t *err, int status)
{
    zorn_json_t j = {0};
    if (zorn_json_object_begin(&j) && zorn_json_key(&j, "ok") && zorn_json_bool(&j, false) &&
        zorn_json_key(&j, "error") && zorn_host_error_write(&j, err) && zorn_json_object_end(&j) &&
        zorn_json_data(&j)) {
        zorn_transfer_seed_failed(zorn_json_data(&j));
        fprintf(stderr, "%s\n", zorn_json_data(&j));
    } else {
        fprintf(stderr, "{\"ok\":false,\"error\":{\"code\":\"E_OOM\",\"message\":\"cannot report a start-up "
                        "error\",\"details\":{}}}\n");
    }
    zorn_json_destroy(&j);
    return status;
}

static int usage_error(const char *flag, const char *message)
{
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    zorn_host_error_set(&err, "E_USAGE", "%s", message);
    if (flag) zorn_host_error_str(&err, "flag", flag);
    return fail_error(&err, EXIT_USAGE);
}

/* The CLI must know the mode before a run-once init can block or have effects. */
static bool cli_initial_loaded(void *user, bool run_once, zorn_host_error_t *err)
{
    const options_t *opts = user;
    if (!run_once) return true;
    if (strcmp(opts->cli_launch, "detached") == 0) {
        zorn_host_error_set(err, "E_USAGE", "--detach does not apply to a run-once program");
        zorn_host_error_str(err, "flag", "--detach");
        zorn_host_error_bool(err, "run_once", true);
        return false;
    }
    fputs("{\"initializing\":true,\"run_once\":true}\n", stdout);
    fflush(stdout);
    return true;
}

static int print_platform(void)
{
    zorn_json_t json = {0};
    bool ok = zorn_platform_write_manifest(&json);
    if (ok) {
        size_t len = zorn_json_size(&json);
        ok = fwrite(zorn_json_data(&json), 1, len, stdout) == len && fputc('\n', stdout) != EOF &&
             fflush(stdout) != EOF;
    }
    zorn_json_destroy(&json);
    if (ok) return 0;
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    zorn_host_error_set(&err, "E_INTERNAL", "could not write the platform manifest");
    return fail_error(&err, EXIT_START);
}

/* ---- Flags ---------------------------------------------------------------------- */

static bool parse_u64(const char *s, uint64_t max, uint64_t *out)
{
    if (!s || *s < '0' || *s > '9') return false;
    errno = 0;
    char *end;
    unsigned long long v = strtoull(s, &end, 10);
    if (errno || *end || v > max) return false;
    *out = v;
    return true;
}

static bool parse_u32(const char *s, uint32_t *out)
{
    uint64_t v;
    if (!parse_u64(s, UINT32_MAX, &v)) return false;
    *out = (uint32_t)v;
    return true;
}

/* --grant a,b: "" grants nothing. */
static bool split_grants(const char *list, options_t *o)
{
    free(o->grant_buf);
    free(o->grants);
    o->grants = NULL;
    o->grant_count = 0;
    if (!(o->grant_buf = strdup(list))) return false;
    size_t n = 1;
    for (const char *p = list; *p; p++) n += *p == ',';
    if (!(o->grants = calloc(n, sizeof(*o->grants)))) return false;
    for (char *p = o->grant_buf; *p;) {
        char *comma = strchr(p, ',');
        if (comma) *comma = '\0';
        if (*p) o->grants[o->grant_count++] = p;
        if (!comma) break;
        p = comma + 1;
    }
    return true;
}

typedef enum { V_NONE, V_U32, V_U64, V_STR } vkind_t;

static int parse_args(int argc, char **argv, options_t *o, zorn_host_config_t *cfg)
{
    for (int i = 1; i < argc; i++) {
        const char *arg = argv[i];
        if (arg[0] != '-' || arg[1] == '\0') {
            if (o->cell) return usage_error(arg, "exactly one cell .so is expected");
            o->cell = arg;
            continue;
        }
        const char *value = i + 1 < argc ? argv[i + 1] : NULL;
        int used = 1; /* arguments consumed: the flag, plus its value when 2 */
        uint64_t u;
        if (strcmp(arg, "--cli-launch") == 0) {
            if (o->cli_launch || !value ||
                (strcmp(value, "foreground") != 0 && strcmp(value, "detached") != 0))
                return usage_error(arg, "--cli-launch needs foreground or detached");
            o->cli_launch = value;
            used = 2;
        } else if (strcmp(arg, "--native-adapter") == 0) {
            if (o->native_adapter || !value || value[0] != '/')
                return usage_error(arg, "--native-adapter needs one absolute DSO path");
            o->native_adapter = value;
            used = 2;
        } else if (strcmp(arg, "--print-platform") == 0) {
            o->print_platform = true;
        } else if (strcmp(arg, "--paused") == 0) {
            cfg->start_paused = true;
        } else if (strcmp(arg, "--tick-ms") == 0) {
            if (!parse_u32(value, &cfg->tick_ms) || cfg->tick_ms == 0)
                return usage_error(arg, "--tick-ms needs a positive integer");
            used = 2;
        } else if (strcmp(arg, "--dt") == 0) {
            if (value && strcmp(value, "nominal") == 0) cfg->dt_mode = ZORN_DT_NOMINAL;
            else if (value && strcmp(value, "measured") == 0) cfg->dt_mode = ZORN_DT_MEASURED;
            else return usage_error(arg, "--dt needs nominal or measured");
            used = 2;
        } else if (strcmp(arg, "--max-ticks") == 0) {
            if (!parse_u64(value, UINT64_MAX, &cfg->max_ticks))
                return usage_error(arg, "--max-ticks needs a non-negative integer (0: unlimited)");
            used = 2;
        } else if (strcmp(arg, "--socket-dir") == 0) {
            if (!value || !*value) return usage_error(arg, "--socket-dir needs a directory");
            o->socket_dir = value;
            used = 2;
        } else if (strcmp(arg, "--control-fd") == 0) {
            if (o->control_fd >= 0 || !parse_u64(value, INT_MAX, &u))
                return usage_error(arg, "--control-fd needs one non-negative descriptor number");
            o->control_fd = (int)u;
            used = 2;
        } else if (strcmp(arg, "--stdout-fd") == 0 || strcmp(arg, "--stderr-fd") == 0) {
            if (!parse_u64(value, INT_MAX, &u) || fcntl((int)u, F_GETFD) < 0)
                return usage_error(arg, "the flag needs one open descriptor number");
            if (strcmp(arg, "--stdout-fd") == 0) zorn_platform_set_output_fd((int)u);
            else zorn_platform_set_stderr_fd((int)u);
            used = 2;
        } else if (strcmp(arg, "--arg") == 0) {
            /* One program argument, which may be empty or start with '-' (DESIGN.md §10.6.5). */
            if (!value) return usage_error(arg, "--arg needs a value");
            if (!o->args && !(o->args = calloc((size_t)argc, sizeof *o->args)))
                return usage_error(arg, "out of memory");
            o->args[o->arg_count++] = value;
            used = 2;
        } else if (strcmp(arg, "--grant") == 0) {
            if (!value) return usage_error(arg, "--grant needs a comma-separated list of capabilities");
            if (!split_grants(value, o)) return usage_error(arg, "out of memory");
            cfg->grants = (const char *const *)o->grants;
            cfg->grant_count = o->grant_count;
            cfg->grants_set = true;
            used = 2;
        } else if (strcmp(arg, "--step-deadline-ms") == 0) {
            if (!parse_u32(value, &cfg->step_deadline_ms))
                return usage_error(arg, "--step-deadline-ms needs a non-negative integer (0: off)");
            used = 2;
        } else if (strcmp(arg, "--on-fault") == 0) {
            if (value && strcmp(value, "park") == 0) cfg->on_fault = ZORN_ON_FAULT_PARK;
            else if (value && strcmp(value, "exit") == 0) cfg->on_fault = ZORN_ON_FAULT_EXIT;
            else if (value && strcmp(value, "restore") == 0) cfg->on_fault = ZORN_ON_FAULT_RESTORE;
            else return usage_error(arg, "--on-fault needs park, exit or restore");
            used = 2;
        } else if (strcmp(arg, "--check-invariants") == 0) {
            if (value && strcmp(value, "never") == 0) cfg->check_invariants = 0;
            else if (value && strcmp(value, "tick") == 0) cfg->check_invariants = 1;
            else if (!parse_u32(value, &cfg->check_invariants) || cfg->check_invariants == 0)
                return usage_error(arg, "--check-invariants needs never, tick or a positive integer");
            used = 2;
        } else if (strcmp(arg, "--snapshots") == 0) {
            if (!parse_u32(value, &cfg->snapshots)) return usage_error(arg, "--snapshots needs a non-negative integer");
            used = 2;
        } else if (strcmp(arg, "--mem-limit") == 0) {
            if (!parse_u64(value, SIZE_MAX, &u)) return usage_error(arg, "--mem-limit needs a byte count (0: unlimited)");
            cfg->mem_limit = (size_t)u;
            used = 2;
        } else if (strcmp(arg, "--request-timeout-ms") == 0) {
            if (!parse_u32(value, &o->request_timeout_ms))
                return usage_error(arg, "--request-timeout-ms needs a non-negative integer (0: no limit)");
            used = 2;
        } else {
            int taken = 0;
            for (size_t e = 0; extensions[e] && !taken; e++) {
                if (!extensions[e]->parse_flag) continue;
                taken = extensions[e]->parse_flag(arg, value);
                if (taken < 0) return usage_error(arg, extensions[e]->usage ? extensions[e]->usage : "invalid value");
                if (taken && extensions[e] == &zorn_ext_store) o->store_requested = true;
            }
            if (!taken) return usage_error(arg, "unknown flag");
            if (taken == 2 && !value) return usage_error(arg, "the flag needs a value");
            used = taken;
        }
        i += used - 1;
    }
    return 0;
}

/* ---- Cell thread ------------------------------------------------------------------ */

typedef struct run {
    zorn_host_config_t cfg;
    const options_t *opts;
    const char *dir, *gen_dir, *project_dir;
    int status;
} run_t;

static bool extensions_ready(zorn_json_t *ready)
{
    for (size_t e = 0; extensions[e]; e++)
        if (extensions[e]->ready && !extensions[e]->ready(ready)) return false;
    return true;
}

static void extensions_tick(zorn_host_t *host)
{
    for (size_t e = 0; extensions[e]; e++)
        if (extensions[e]->tick) extensions[e]->tick(host);
}

static void *cell_main(void *arg)
{
    run_t *run = arg;
    zorn_json_t err_json = {0};
    zorn_host_t *host = zorn_host_create(&run->cfg, &err_json);
    if (!host) {
        zorn_transfer_seed_failed(zorn_json_data(&err_json));
        fprintf(stderr, "%s\n", zorn_json_data(&err_json) ? zorn_json_data(&err_json)
                                                         : "{\"ok\":false,\"error\":{\"code\":\"E_INIT_FAILED\","
                                                           "\"message\":\"cannot create the host\",\"details\":{}}}");
        zorn_json_destroy(&err_json);
        run->status = EXIT_START;
        return NULL;
    }
    zorn_json_destroy(&err_json);
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    for (size_t e = 0; extensions[e]; e++) {
        if (extensions[e]->post_create && !extensions[e]->post_create(host, &err)) {
            if (!err.code) zorn_host_error_set(&err, "E_INIT_FAILED", "extension %s failed", extensions[e]->name);
            zorn_host_destroy(host);
            run->status = fail_error(&err, EXIT_START);
            return NULL;
        }
    }
    zorn_rpc_config_t rcfg = {.dir = run->opts->control_fd < 0 ? run->dir : NULL,
                            .control_fd = run->opts->control_fd,
                            .request_timeout_ms = run->opts->request_timeout_ms,
                            .project_dir = run->project_dir, .store_dir = run->cfg.store_dir,
                            .after_tick = extensions_tick};
    zorn_transfer_ext_rpc_config(&rcfg);
    zorn_rpc_t *rpc = zorn_rpc_start(host, &rcfg, &err);
    if (!rpc) {
        zorn_host_destroy(host);
        run->status = fail_error(&err, EXIT_START);
        return NULL;
    }
    zorn_json_t ready = {0};
    const char *socket = zorn_rpc_socket(rpc);
    if (zorn_json_object_begin(&ready) && zorn_json_key(&ready, "ready") && zorn_json_bool(&ready, true) &&
        zorn_json_key(&ready, "pid") && zorn_json_u64(&ready, (uint64_t)getpid()) && zorn_json_key(&ready, "cell_name") &&
        zorn_json_string(&ready, zorn_host_cell_name(host)) &&
        (!socket || (zorn_json_key(&ready, "socket") && zorn_json_string(&ready, socket))) &&
        (!zorn_host_run_once(host) || (zorn_json_key(&ready, "run_once") && zorn_json_bool(&ready, true))) &&
        extensions_ready(&ready) && zorn_json_object_end(&ready) && zorn_json_data(&ready)) {
        printf("%s\n", zorn_json_data(&ready));
        fflush(stdout); /* a closed stdout must not stop the host */
    }
    zorn_json_destroy(&ready);
    run->status = zorn_rpc_run(rpc);
    zorn_rpc_stop(rpc);
    zorn_host_destroy(host);
    return NULL;
}

int main(int argc, char **argv)
{
    options_t opts = {.control_fd = -1, .request_timeout_ms = ZORN_RPC_DEFAULT_TIMEOUT_MS};
    run_t run = {.opts = &opts};
    zorn_host_config_init(&run.cfg);
    int status = parse_args(argc, argv, &opts, &run.cfg);
    if (status == 0 && opts.print_platform) {
        status = opts.cell || opts.control_fd >= 0 || opts.native_adapter
                     ? usage_error("--print-platform", "--print-platform takes no cell or control stream")
                     : print_platform();
        goto out;
    }
    if (status) goto out;
    if (opts.native_adapter && (opts.control_fd >= 0 || opts.store_requested ||
                                run.cfg.on_fault == ZORN_ON_FAULT_RESTORE)) {
        status = usage_error("--native-adapter", "native adapters require standalone execution without store or restore");
        goto out;
    }
    if (opts.cli_launch) {
        run.cfg.initial_loaded = cli_initial_loaded;
        run.cfg.initial_loaded_user = &opts;
    }
    run.cfg.controlled = opts.control_fd >= 0;
    if (!zorn_platform_set_args(opts.arg_count, opts.args)) {
        status = usage_error("--arg", "out of memory");
        goto out;
    }

    static char cwd[PATH_BYTES], dir[PATH_BYTES], gen_dir[PATH_BYTES];
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    if (opts.control_fd >= 0 && !zorn_rpc_prepare_control_fd(opts.control_fd, &err)) {
        status = fail_error(&err, EXIT_START);
        goto out;
    }
#ifndef ZORN_NATIVE_FIXTURE_HOST
    if (!zorn_native_profile_admit(&err)) {
        status = fail_error(&err, EXIT_START);
        goto out;
    }
#endif
    if (opts.native_adapter) {
        const char *message;
        if (!zorn_platform_load_native(opts.native_adapter, &message)) {
            zorn_host_error_set(&err, "E_INIT_FAILED", "cannot load native adapter: %s", message);
            status = fail_error(&err, EXIT_START);
            goto out;
        }
    }
    if (!getcwd(cwd, sizeof(cwd))) {
        zorn_host_error_set(&err, "E_INIT_FAILED", "cannot read the working directory: %s", strerror(errno));
        status = fail_error(&err, EXIT_START);
        goto out;
    }
    if (!zorn_rpc_signals_install()) {
        zorn_host_error_set(&err, "E_INIT_FAILED", "cannot install signal handlers");
        status = fail_error(&err, EXIT_START);
        goto out;
    }
    if (!zorn_rpc_runtime_dir(opts.socket_dir, dir, sizeof(dir), &err) || !zorn_rpc_prepare_dir(dir, &err) ||
        !zorn_rpc_make_gen_dir(dir, (long)getpid(), gen_dir, sizeof(gen_dir), &err)) {
        status = fail_error(&err, EXIT_START);
        goto out;
    }
    run.cfg.so_path = opts.cell;
    run.cfg.gen_dir = gen_dir;
    run.dir = dir;
    run.gen_dir = gen_dir;
    run.project_dir = cwd;
    /* Provider endpoints default to a socket in the host's private runtime
     * directory. The managed launcher clears the environment, so publish the
     * resolved directory before any provider connects. */
    if (!getenv("ZORN_HOST_RUNTIME_DIR") && setenv("ZORN_HOST_RUNTIME_DIR", dir, 1) != 0) {
        zorn_host_error_set(&err, "E_INIT_FAILED", "cannot publish the runtime directory: %s", strerror(errno));
        status = fail_error(&err, EXIT_START);
        zorn_rpc_remove_gen_dir(gen_dir);
        goto out;
    }
    zorn_platform_init_endpoints();
    zorn_transfer_ext_bind(opts.control_fd);
    for (size_t e = 0; extensions[e]; e++) {
        if (extensions[e]->pre_create && !extensions[e]->pre_create(&run.cfg, &err)) {
            if (!err.code) zorn_host_error_set(&err, "E_INIT_FAILED", "extension %s failed", extensions[e]->name);
            status = fail_error(&err, EXIT_START);
            zorn_rpc_remove_gen_dir(gen_dir);
            goto out;
        }
    }
    if (!run.cfg.so_path) {
        status = usage_error(NULL, "missing <cell.so>");
        zorn_rpc_remove_gen_dir(gen_dir);
        goto out;
    }
    int rc = zorn_host_run_cell_thread(0, cell_main, &run, NULL);
    if (rc) {
        zorn_host_error_set(&err, "E_INIT_FAILED", "cannot start the cell thread: %s", strerror(rc));
        run.status = fail_error(&err, EXIT_START);
    }
    zorn_rpc_remove_gen_dir(gen_dir);
    status = run.status;
out:
    free(opts.args);
    free(opts.grants);
    free(opts.grant_buf);
    return status;
}
