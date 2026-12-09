/* Reference SDL3 GPU program for the frame probe self-test.
 *
 * The harness builds this program itself and runs it under frame_probe.so on the same display
 * as the authored program. If the reference program shows a frame and the authored one does not,
 * the null result is about the authored program; if neither shows a frame, the display cannot
 * present SDL3 GPU frames and the record says so instead of blaming the program.
 *
 * Never visible to the agent under test. */
#include <SDL3/SDL.h>
#include <stdio.h>

int main(void)
{
    if (!SDL_Init(SDL_INIT_VIDEO)) {
        fprintf(stderr, "probe_ref: SDL_Init: %s\n", SDL_GetError());
        return 2;
    }
    SDL_Window *window = SDL_CreateWindow("probe_ref", 320, 240, 0);
    if (!window) {
        fprintf(stderr, "probe_ref: SDL_CreateWindow: %s\n", SDL_GetError());
        return 3;
    }
    SDL_GPUDevice *device = SDL_CreateGPUDevice(
        SDL_GPU_SHADERFORMAT_SPIRV | SDL_GPU_SHADERFORMAT_DXIL | SDL_GPU_SHADERFORMAT_MSL, false, NULL);
    if (!device) {
        fprintf(stderr, "probe_ref: SDL_CreateGPUDevice: %s\n", SDL_GetError());
        return 4;
    }
    if (!SDL_ClaimWindowForGPUDevice(device, window)) {
        fprintf(stderr, "probe_ref: SDL_ClaimWindowForGPUDevice: %s\n", SDL_GetError());
        return 5;
    }
    int frames = 0;
    for (int i = 0; i < 30; i++) {
        SDL_Event event;
        while (SDL_PollEvent(&event)) {
        }
        SDL_GPUCommandBuffer *cmd = SDL_AcquireGPUCommandBuffer(device);
        if (!cmd) {
            fprintf(stderr, "probe_ref: SDL_AcquireGPUCommandBuffer: %s\n", SDL_GetError());
            return 6;
        }
        SDL_GPUTexture *texture = NULL;
        if (!SDL_WaitAndAcquireGPUSwapchainTexture(cmd, window, &texture, NULL, NULL)) {
            fprintf(stderr, "probe_ref: SDL_WaitAndAcquireGPUSwapchainTexture: %s\n", SDL_GetError());
            return 7;
        }
        if (texture) {
            SDL_GPUColorTargetInfo target = {0};
            target.texture = texture;
            target.clear_color = (SDL_FColor){0.2f, 0.3f, 0.8f, 1.0f};
            target.load_op = SDL_GPU_LOADOP_CLEAR;
            target.store_op = SDL_GPU_STOREOP_STORE;
            SDL_GPURenderPass *pass = SDL_BeginGPURenderPass(cmd, &target, 1, NULL);
            SDL_EndGPURenderPass(pass);
            frames++;
        }
        if (!SDL_SubmitGPUCommandBuffer(cmd)) {
            fprintf(stderr, "probe_ref: SDL_SubmitGPUCommandBuffer: %s\n", SDL_GetError());
            return 8;
        }
    }
    SDL_ReleaseWindowFromGPUDevice(device, window);
    SDL_DestroyGPUDevice(device);
    SDL_DestroyWindow(window);
    SDL_Quit();
    fprintf(stderr, "probe_ref: %d frames\n", frames);
    return frames > 0 ? 0 : 9;
}
