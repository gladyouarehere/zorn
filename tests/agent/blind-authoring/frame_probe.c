/* Probe that observes SDL3 GPU frames without changing them.
 *
 * The harness builds this file as a wrapper library named libSDL3.so.0 (see build_probe in
 * blind_authoring.py): its only dependency is the real SDL3 by absolute path (REAL_SDL), and it
 * carries SDL3's symbol version, so a program that loads libSDL3.so.0 through LD_LIBRARY_PATH gets
 * this wrapper first and every SDL function it does not define from the real library behind it.
 *
 * It is a wrapper and not an LD_PRELOAD object on purpose: zorn-host refuses to start when an
 * object outside its qualified native stack is loaded at admission ("loaded object frame_probe.so
 * is not qualified"), while SDL3 itself is loaded later, when the program first uses it.
 *
 * Each interposed call is forwarded to the real SDL3 and appended to the file named by
 * FRAME_PROBE_LOG as `<pid> <function> <result>`. The harness counts a real GPU frame when one
 * process acquired a non-NULL swapchain texture and a later command-buffer submit succeeded. The
 * probe never draws and never fakes a result. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#ifndef REAL_SDL
#error "build with -DREAL_SDL=\"/path/to/the/real/libSDL3.so.0\""
#endif

typedef struct SDL_GPUDevice SDL_GPUDevice;
typedef struct SDL_GPUCommandBuffer SDL_GPUCommandBuffer;
typedef struct SDL_GPUTexture SDL_GPUTexture;
typedef struct SDL_GPUFence SDL_GPUFence;
typedef struct SDL_Window SDL_Window;
typedef unsigned int Uint32;

typedef SDL_GPUDevice *(*create_device_fn)(Uint32, bool, const char *);
typedef SDL_GPUDevice *(*create_device_props_fn)(Uint32);
typedef bool (*claim_fn)(SDL_GPUDevice *, SDL_Window *);
typedef bool (*acquire_fn)(SDL_GPUCommandBuffer *, SDL_Window *, SDL_GPUTexture **, Uint32 *, Uint32 *);
typedef bool (*submit_fn)(SDL_GPUCommandBuffer *);
typedef SDL_GPUFence *(*submit_fence_fn)(SDL_GPUCommandBuffer *);

static void probe_log(const char *fn, const char *result)
{
    const char *path = getenv("FRAME_PROBE_LOG");
    if (!path || !*path)
        return;
    int fd = open(path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0600);
    if (fd < 0)
        return;
    char line[256];
    int n = snprintf(line, sizeof line, "%ld %s %s\n", (long)getpid(), fn, result);
    if (n > 0) {
        size_t len = (size_t)n < sizeof line ? (size_t)n : sizeof line - 1;
        ssize_t written = write(fd, line, len);
        (void)written;
    }
    close(fd);
}

/* One "loaded <exe>" line per process shows which processes the probe reached, so a missing
 * frame can be told apart from a probe that never got into the program. */
__attribute__((constructor)) static void probe_loaded(void)
{
    char exe[256];
    ssize_t n = readlink("/proc/self/exe", exe, sizeof exe - 1);
    if (n <= 0)
        return;
    exe[n] = '\0';
    const char *base = strrchr(exe, '/');
    probe_log("loaded", base ? base + 1 : exe);
}

static void *real_symbol(const char *name)
{
    void *sym = dlsym(RTLD_NEXT, name);
    if (sym)
        return sym;
    void *lib = dlopen(REAL_SDL, RTLD_LAZY | RTLD_NOLOAD);
    if (lib) {
        sym = dlsym(lib, name);
        dlclose(lib);
        if (sym)
            return sym;
    }
    probe_log(name, "UNRESOLVED");
    return NULL;
}

/* Resolves the real function once into `real_<name>` of type T; returns FAIL if it is missing. */
#define REAL(T, name, FAIL)                                     \
    static T real_##name;                                       \
    if (!real_##name)                                           \
        *(void **)&real_##name = real_symbol(#name);            \
    if (!real_##name)                                           \
        return FAIL;

SDL_GPUDevice *SDL_CreateGPUDevice(Uint32 formats, bool debug, const char *name)
{
    REAL(create_device_fn, SDL_CreateGPUDevice, NULL)
    SDL_GPUDevice *device = real_SDL_CreateGPUDevice(formats, debug, name);
    probe_log("SDL_CreateGPUDevice", device ? "ok" : "NULL");
    return device;
}

SDL_GPUDevice *SDL_CreateGPUDeviceWithProperties(Uint32 props)
{
    REAL(create_device_props_fn, SDL_CreateGPUDeviceWithProperties, NULL)
    SDL_GPUDevice *device = real_SDL_CreateGPUDeviceWithProperties(props);
    probe_log("SDL_CreateGPUDeviceWithProperties", device ? "ok" : "NULL");
    return device;
}

bool SDL_ClaimWindowForGPUDevice(SDL_GPUDevice *device, SDL_Window *window)
{
    REAL(claim_fn, SDL_ClaimWindowForGPUDevice, false)
    bool ok = real_SDL_ClaimWindowForGPUDevice(device, window);
    probe_log("SDL_ClaimWindowForGPUDevice", ok ? "true" : "false");
    return ok;
}

static const char *acquired(bool ok, SDL_GPUTexture **texture)
{
    return !ok ? "false" : (texture && *texture) ? "texture" : "null-texture";
}

bool SDL_AcquireGPUSwapchainTexture(SDL_GPUCommandBuffer *cmd, SDL_Window *window,
                                    SDL_GPUTexture **texture, Uint32 *w, Uint32 *h)
{
    REAL(acquire_fn, SDL_AcquireGPUSwapchainTexture, false)
    bool ok = real_SDL_AcquireGPUSwapchainTexture(cmd, window, texture, w, h);
    probe_log("SDL_AcquireGPUSwapchainTexture", acquired(ok, texture));
    return ok;
}

bool SDL_WaitAndAcquireGPUSwapchainTexture(SDL_GPUCommandBuffer *cmd, SDL_Window *window,
                                           SDL_GPUTexture **texture, Uint32 *w, Uint32 *h)
{
    REAL(acquire_fn, SDL_WaitAndAcquireGPUSwapchainTexture, false)
    bool ok = real_SDL_WaitAndAcquireGPUSwapchainTexture(cmd, window, texture, w, h);
    probe_log("SDL_WaitAndAcquireGPUSwapchainTexture", acquired(ok, texture));
    return ok;
}

bool SDL_SubmitGPUCommandBuffer(SDL_GPUCommandBuffer *cmd)
{
    REAL(submit_fn, SDL_SubmitGPUCommandBuffer, false)
    bool ok = real_SDL_SubmitGPUCommandBuffer(cmd);
    probe_log("SDL_SubmitGPUCommandBuffer", ok ? "true" : "false");
    return ok;
}

SDL_GPUFence *SDL_SubmitGPUCommandBufferAndAcquireFence(SDL_GPUCommandBuffer *cmd)
{
    REAL(submit_fence_fn, SDL_SubmitGPUCommandBufferAndAcquireFence, NULL)
    SDL_GPUFence *fence = real_SDL_SubmitGPUCommandBufferAndAcquireFence(cmd);
    probe_log("SDL_SubmitGPUCommandBufferAndAcquireFence", fence ? "true" : "false");
    return fence;
}
