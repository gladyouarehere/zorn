#ifndef SANDBOX_SCENE_H
#define SANDBOX_SCENE_H

#include <stddef.h>
#include <stdint.h>

typedef struct sandbox_scene sandbox_scene;
sandbox_scene *sandbox_scene_create(size_t width, size_t height);
void sandbox_scene_step(sandbox_scene *scene);
uint64_t sandbox_scene_checksum(const sandbox_scene *scene);
void sandbox_scene_destroy(sandbox_scene *scene);

#endif
