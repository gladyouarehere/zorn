#define _GNU_SOURCE
#ifdef __linux__
#include "zorn_capture.h"
#include "zorn_json.h"
#include "zorn_host_base.h"
#include "zorn_platform.h"
#include "zorn_resource.h"

#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

/* The window provider owns this resource kind in providers/window/client.inc. */
#define WINDOW_KIND 0x57494e01u
#include "../../providers/window/frame.h"

typedef struct { uint32_t id, material; } capture_model;
typedef struct {
    zorn_bytes_t rgba;
    zorn_seq_t ids;
    uint64_t width, height;
    zorn_bytes_t names[10];
    zorn_seq_t models, model_names;
    uint32_t mesh[9], material[9], overrides[9][2], materials;
} capture_state;

static void capture_test(zorn_ctx_t *ctx, zorn_resources_t *table, zorn_handle_t h,
                         int64_t (*present)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *, uint32_t, uint32_t))
{
    enum { U32, MODE, MATERIAL, OPTION };
    static const char *const variants[] = {"solid"};
    static const zorn_field_desc_t field[] = {{"color", U32, 0}};
    static const zorn_type_desc_t types[] = {
        [U32] = {.kind=ZORN_K_U32, .size=4, .align=4},
        [MODE] = {.kind=ZORN_K_ENUM, .size=4, .align=4, .count=1, .variants=variants},
        [MATERIAL] = {.kind=ZORN_K_STRUCT, .size=4, .align=4, .count=1, .fields=field},
        [OPTION] = {.kind=ZORN_K_OPTION, .size=8, .align=4, .elem=MATERIAL, .payload_offset=4}
    };
    unsigned char rgba[4] = {0};
    uint32_t id = 10;
    capture_model models[28];
    zorn_bytes_t names[28];
    char text[28][200];
    for (unsigned i = 0; i < 28; i++) {
        memset(text[i], 'a' + i % 26, sizeof text[i]);
        text[i][0] = 'A' + i / 26;
        names[i] = (zorn_bytes_t){(unsigned char *)text[i], sizeof text[i], sizeof text[i]};
        models[i] = (capture_model){i + 10, 0};
    }
    capture_state s = {.rgba={rgba, 4, 4}, .ids={(unsigned char *)&id, 1, 1},
        .width=1, .height=1, .models={(unsigned char *)models, 28, 28},
        .model_names={(unsigned char *)names, 28, 28}};
    zorn_capture_t *c = calloc(1, sizeof *c);
    assert(c);
    c->plan = (zorn_capture_plan_t){
        .root=(unsigned char *)&s, .resources=table, .window=h, .types=types,
        .rgba={.offset=offsetof(capture_state, rgba)}, .ids={.offset=offsetof(capture_state, ids)},
        .width={.offset=offsetof(capture_state, width)}, .height={.offset=offsetof(capture_state, height)},
        .names={.offset=offsetof(capture_state, names)}, .models={.offset=offsetof(capture_state, models)},
        .model_names={.offset=offsetof(capture_state, model_names)},
        .model_id={.offset=offsetof(capture_model, id)},
        .model_material={.offset=offsetof(capture_model, material), .size=4},
        .model_stride=sizeof(capture_model), .materials={.offset=offsetof(capture_state, materials), .size=4},
        .mesh_type=MODE, .override_type=OPTION, .materials_type=MATERIAL, .material_type=MATERIAL
    };
    for (unsigned i = 0; i < 9; i++) {
        c->plan.objects[i].mesh.offset = offsetof(capture_state, mesh) + i * 4;
        c->plan.objects[i].material = (zorn_capture_field_t){offsetof(capture_state, material) + i * 4, 4, MODE};
        c->plan.objects[i].override = (zorn_capture_field_t){offsetof(capture_state, overrides) + i * 8, 8, OPTION};
    }
    zorn_capture_active = c;
    assert(present(ctx, h, &s.rgba, 1, 1) == 0);
    zorn_capture_end(true, 1, "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef");
    unsigned char header[128];
    int fd = zorn_window_capture_fd();
    assert(pread(fd, header, sizeof header, 0) == sizeof header && header[8] == 2);
    uint32_t len = (uint32_t)header[20] | (uint32_t)header[21] << 8 |
                   (uint32_t)header[22] << 16 | (uint32_t)header[23] << 24;
    assert(len <= ZORN_CAPTURE_META_MAX);
    char metadata[ZORN_CAPTURE_META_MAX];
    assert(pread(fd, metadata, len, 128) == (ssize_t)len);
    zorn_json_doc_t doc = {0};
    assert(zorn_json_parse(&doc, metadata, len, NULL));
    const zorn_json_value_t *model = zorn_json_first(zorn_json_get(&doc, zorn_json_root(&doc), "models"));
    size_t name_len;
    const char *name = zorn_json_get_string(&doc, zorn_json_get(&doc, model, "name"), &name_len);
    assert(name && name_len == sizeof text[0] && !memcmp(name, text[0], name_len));
    zorn_json_doc_destroy(&doc);
    free(c);
}

static void watermark_child(void)
{
    const char *grants[] = {"window"};
    zorn_fnptr_t slot;
    const zorn_import_t imports[] = {
        {"zorn_window_open", "fn zorn_window_open(u32, u32) caps [window] -> Handle<Window>", "window"},
        {"zorn_window_present", "fn zorn_window_present(Handle<Window>, in Bytes, u32, u32) caps [window] -> i64", "window"},
        {"zorn_window_close", "fn zorn_window_close(Handle<Window>) caps [window] -> bool", "window"},
    };
    assert(zorn_platform_resolve(&imports[0], 1, grants, 1, false, &slot, NULL));
    zorn_handle_t (*open_window)(zorn_ctx_t *, uint32_t, uint32_t) =
        (zorn_handle_t (*)(zorn_ctx_t *, uint32_t, uint32_t))slot;
    assert(zorn_platform_resolve(&imports[1], 1, grants, 1, false, &slot, NULL));
    int64_t (*present)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *, uint32_t, uint32_t) =
        (int64_t (*)(zorn_ctx_t *, zorn_handle_t, const zorn_bytes_t *, uint32_t, uint32_t))slot;
    assert(zorn_platform_resolve(&imports[2], 1, grants, 1, false, &slot, NULL));
    bool (*close_window)(zorn_ctx_t *, zorn_handle_t) = (bool (*)(zorn_ctx_t *, zorn_handle_t))slot;
    zorn_resources_t table = {0}, other = {0};
    zorn_ctx_host_t host = {.resources = &table};
    zorn_ctx_t ctx = {.host = &host};
    zorn_handle_t h = open_window(&ctx, 1, 1);
    assert(zorn_resource_token(h));
    int server = accept(atoi(getenv("ZORN_TEST_LISTENER")), NULL, NULL);
    assert(server >= 0);
    uint64_t seq;
    assert(zorn_window_observation_watermark(&table, &seq) && seq == 0);
    assert(!zorn_window_observation_watermark(&other, &seq));
    unsigned char rgba[4] = {0};
    zorn_bytes_t pixels = {rgba, 4, 4};
    capture_test(&ctx, &table, h, present);
    assert(zorn_window_observation_watermark(&table, &seq) && seq == 1);
    assert(present(&ctx, h, &pixels, 1, 1) == -EAGAIN);
    assert(zorn_window_observation_watermark(&table, &seq) && seq == 1);
    int arena = zorn_resource_aux_fd(&ctx, WINDOW_KIND, h);
    uint64_t done = 1;
    assert(pwrite(arena, &done, sizeof(done), offsetof(zorn_window_arena_t, done)) == sizeof(done));
    zorn_resources_begin(&table);
    assert(present(&ctx, h, &pixels, 1, 1) == 0);
    zorn_resources_finish(&table, false);
    assert(zorn_window_observation_watermark(&table, &seq) && seq == 2);
    uint64_t exhausted = UINT64_MAX;
    assert(pwrite(arena, &exhausted, sizeof(exhausted), offsetof(zorn_window_arena_t, seq)) == sizeof(exhausted));
    assert(pwrite(arena, &exhausted, sizeof(exhausted), offsetof(zorn_window_arena_t, done)) == sizeof(exhausted));
    assert(present(&ctx, h, &pixels, 1, 1) == -EOVERFLOW);
    assert(zorn_window_observation_watermark(&table, &seq) && seq == UINT64_MAX);
    uint64_t queued = 2;
    assert(pwrite(arena, &queued, sizeof(queued), offsetof(zorn_window_arena_t, seq)) == sizeof(queued));
    assert(pwrite(arena, &done, sizeof(done), offsetof(zorn_window_arena_t, done)) == sizeof(done));
    zorn_resources_begin(&table);
    assert(close_window(&ctx, h));
    assert(!zorn_window_observation_watermark(&table, &seq));
    zorn_resources_finish(&table, false);
    assert(zorn_window_observation_watermark(&table, &seq) && seq == 2);
    assert(close_window(&ctx, h));
    assert(!zorn_window_observation_watermark(&table, &seq));
    zorn_handle_t replacement = open_window(&ctx, 1, 1);
    assert(zorn_resource_token(replacement) && replacement.gen != h.gen);
    int replacement_server = accept(atoi(getenv("ZORN_TEST_LISTENER")), NULL, NULL);
    assert(replacement_server >= 0);
    assert(!zorn_window_observation_watermark(&table, &seq));
    assert(close_window(&ctx, replacement));
    close(replacement_server);
    zorn_resources_destroy(&table);
    close(server);
}

static void watermark_test(void)
{
    char dir[] = "/tmp/zorn-window-test-XXXXXX";
    assert(mkdtemp(dir));
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    assert(snprintf(addr.sun_path, sizeof(addr.sun_path), "%s/window.sock", dir) > 0);
    int listener = socket(AF_UNIX, SOCK_SEQPACKET, 0), obs[2];
    assert(listener >= 0 && bind(listener, (struct sockaddr *)&addr, sizeof(addr)) == 0);
    assert(listen(listener, 1) == 0 && socketpair(AF_UNIX, SOCK_SEQPACKET, 0, obs) == 0);
    int capture = memfd_create("capture", MFD_ALLOW_SEALING);
    assert(capture >= 0 && ftruncate(capture, 128 + ZORN_CAPTURE_META_MAX + ZORN_CAPTURE_PLANE_MAX) == 0);
    assert(fcntl(capture, F_ADD_SEALS, F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_SEAL) == 0);
    pid_t pid = fork();
    assert(pid >= 0);
    if (!pid) {
        char number[32];
        assert(setenv("ZORN_WINDOW_SOCKET", addr.sun_path, 1) == 0);
        assert(setenv("ZORN_WINDOW_FRAME_BUDGET", "65536", 1) == 0);
        snprintf(number, sizeof(number), "%d", listener);
        assert(setenv("ZORN_TEST_LISTENER", number, 1) == 0);
        snprintf(number, sizeof(number), "%d", obs[0]);
        assert(setenv("ZORN_WINDOW_OBSERVATION_FD", number, 1) == 0);
        snprintf(number, sizeof(number), "%d", capture);
        assert(setenv("ZORN_WINDOW_CAPTURE_FD", number, 1) == 0);
        execl("/proc/self/exe", "test_window", "watermark", (char *)NULL);
        _exit(127);
    }
    int status;
    assert(waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 0);
    close(listener); close(obs[0]); close(obs[1]); close(capture);
    assert(unlink(addr.sun_path) == 0 && rmdir(dir) == 0);
}

int main(int argc, char **argv)
{
    if (argc > 1 && !strcmp(argv[1], "watermark")) {
        watermark_child();
        return 0;
    }
    watermark_test();
    const zorn_import_t wanted = {
        "zorn_window_next", "fn zorn_window_next(Handle<Window>) caps [window] -> i64", "window"};
    const char *grants[] = {"window"};
    zorn_fnptr_t slot = NULL;
    assert(zorn_platform_resolve(&wanted, 1, grants, 1, false, &slot, NULL));
    int64_t (*next)(zorn_ctx_t *, zorn_handle_t) = (int64_t (*)(zorn_ctx_t *, zorn_handle_t))slot;
    const zorn_import_t relative_import = {
        "zorn_window_relative", "fn zorn_window_relative(Handle<Window>, bool) caps [window] -> i64", "window"};
    assert(zorn_platform_resolve(&relative_import, 1, grants, 1, false, &slot, NULL));
    int64_t (*relative)(zorn_ctx_t *, zorn_handle_t, bool) =
        (int64_t (*)(zorn_ctx_t *, zorn_handle_t, bool))slot;

    zorn_resources_t table = {0};
    zorn_ctx_host_t host = {.resources = &table};
    zorn_ctx_t ctx = {.host = &host};
    int pair[2];
    assert(socketpair(AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK, 0, pair) == 0);
    zorn_handle_t window = zorn_resource_adopt(&ctx, WINDOW_KIND, pair[0]);
    assert(zorn_resource_token(window));
    assert(next(&ctx, window) == -EAGAIN);

    const uint32_t malformed[] = {5, 0, 0};
    assert(send(pair[1], malformed, sizeof malformed, 0) == (ssize_t)sizeof malformed);
    assert(next(&ctx, window) == -EPROTO);

    const uint32_t events[][3] = {
        {6, 0x800000, 0x7fffff}, {7, 0xffffff, 0}, {8, 1, 0},
        {9, 255, 0}, {10, 0xffffff, 1}, {11, 1, ENOTSUP}};
    for (size_t i = 0; i < sizeof events / sizeof events[0]; ++i) {
        assert(send(pair[1], events[i], sizeof events[i], 0) == (ssize_t)sizeof events[i]);
        assert(next(&ctx, window) == (int64_t)(((uint64_t)events[i][0] << 48) |
                                                ((uint64_t)events[i][1] << 24) | events[i][2]));
    }
    const uint32_t bad_events[][3] = {
        {6, 0x1000000, 0}, {8, 0, 0}, {8, 256, 0}, {9, 1, 1}, {11, 2, 0}, {12, 0, 0}};
    for (size_t i = 0; i < sizeof bad_events / sizeof bad_events[0]; ++i) {
        assert(send(pair[1], bad_events[i], sizeof bad_events[i], 0) == (ssize_t)sizeof bad_events[i]);
        assert(next(&ctx, window) == -EPROTO);
    }
    for (unsigned int enabled = 0; enabled <= 1; ++enabled) {
        uint32_t request[2];
        assert(relative(&ctx, window, enabled != 0) == 0);
        assert(recv(pair[1], request, sizeof request, 0) == (ssize_t)sizeof request);
        assert(request[0] == 7 && request[1] == enabled);
    }

    /* Closing with this client packet unread makes Linux report a reset first. */
    assert(send(pair[0], "x", 1, 0) == 1);
    const uint32_t resize[] = {3, 640, 480};
    const uint32_t failure[] = {5, EPROTO, 0};
    assert(send(pair[1], resize, sizeof resize, 0) == (ssize_t)sizeof resize);
    assert(send(pair[1], failure, sizeof failure, 0) == (ssize_t)sizeof failure);
    assert(close(pair[1]) == 0);

    assert(next(&ctx, window) == ((INT64_C(3) << 48) | (INT64_C(640) << 24) | 480));
    assert(next(&ctx, window) == ((INT64_C(5) << 48) | ((int64_t)EPROTO << 24)));
    assert(next(&ctx, window) == -EPIPE);
    assert(next(&ctx, window) == -EPIPE);
    assert(relative(&ctx, window, true) == -EPIPE);
    assert(zorn_resource_close(&ctx, WINDOW_KIND, window));
    assert(next(&ctx, window) == -EBADF);
    assert(relative(&ctx, window, true) == -EBADF);
    zorn_resources_destroy(&table);
    return 0;
}
#else
int main(void) { return 0; }
#endif
