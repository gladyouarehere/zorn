#ifndef ZORN_CAPTURE_H
#define ZORN_CAPTURE_H

#include "zorn_rt.h"

/* Private host/window handshake, armed only around an ordinary step. */
enum { ZORN_CAPTURE_PLANE_MAX = 16 * 1024 * 1024, ZORN_CAPTURE_META_MAX = 32768,
       ZORN_CAPTURE_VALUE_MAX = 4096, ZORN_CAPTURE_TEXT_MAX = 16384 };

typedef struct {
    uint32_t offset, size, type;
} zorn_capture_field_t;

typedef struct {
    zorn_capture_field_t mesh, material, override;
} zorn_capture_object_plan_t;

typedef struct {
    unsigned char *root;
    zorn_capture_field_t frame, rgba, ids, width, height, names, models, model_names;
    zorn_capture_field_t model_id, model_material, materials;
    zorn_capture_object_plan_t objects[9];
    uint32_t model_stride;
    uint32_t material_type, mesh_type, override_type, materials_type;
    const zorn_type_desc_t *types;
    zorn_handle_t window;
    void *resources;
} zorn_capture_plan_t;

typedef struct {
    uint32_t start, len;
} zorn_capture_text_t;

typedef struct {
    uint32_t id;
    zorn_capture_text_t name;
    _Alignas(8) unsigned char material[ZORN_CAPTURE_VALUE_MAX];
} zorn_capture_model_t;

typedef struct {
    zorn_capture_plan_t plan;
    uint64_t sequence;
    uint32_t width, height, bytes, model_count, text_len;
    zorn_capture_text_t names[10];
    uint32_t mesh[9], material[9];
    _Alignas(8) unsigned char overrides[9][ZORN_CAPTURE_VALUE_MAX];
    _Alignas(8) unsigned char materials[ZORN_CAPTURE_VALUE_MAX];
    zorn_capture_model_t models[32];
    unsigned char text[ZORN_CAPTURE_TEXT_MAX];
    unsigned char planes[ZORN_CAPTURE_PLANE_MAX];
} zorn_capture_t;

extern _Thread_local zorn_capture_t *zorn_capture_active;
void zorn_capture_begin(const zorn_cell_descriptor_t *d, void *state, void *resources, zorn_capture_t **storage);
void zorn_capture_end(bool success, uint64_t generation, const char *ir_hash);
int zorn_window_capture_fd(void);
void zorn_window_capture_forget(void *resources);
bool zorn_window_capture_matches(void *resources, zorn_handle_t window);
/* Cell-thread lookup of the opted-in live window's last successfully queued frame. */
bool zorn_window_observation_watermark(void *resources, uint64_t *sequence);

#endif
