#define _XOPEN_SOURCE 700
#include "zorn_capture.h"
#include "zorn_json.h"
#include "zorn_reflect.h"

#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

_Thread_local zorn_capture_t *zorn_capture_active;

static bool aligned_type(const zorn_type_desc_t *t)
{
    return t->size && t->align && t->align <= 64 && !(t->align & (t->align - 1)) &&
           t->size % t->align == 0;
}

static bool struct_layout(const zorn_cell_descriptor_t *d, uint32_t type)
{
    if (type >= d->type_count) return false;
    const zorn_type_desc_t *t = &d->types[type];
    if (t->kind != ZORN_K_STRUCT || !aligned_type(t) || !t->fields || !t->count || t->count > 128)
        return false;
    for (uint32_t i = 0; i < t->count; i++) {
        const zorn_field_desc_t *f = &t->fields[i];
        if (!f->name || f->type >= d->type_count) return false;
        const zorn_type_desc_t *v = &d->types[f->type];
        if (!aligned_type(v) || v->align > t->align || f->offset % v->align ||
            f->offset > t->size || v->size > t->size - f->offset) return false;
        for (uint32_t j = 0; j < i; j++) {
            const zorn_field_desc_t *g = &t->fields[j];
            uint32_t end = g->offset + d->types[g->type].size;
            if (!strcmp(f->name, g->name) ||
                (f->offset < end && g->offset < f->offset + v->size)) return false;
        }
    }
    return true;
}

static bool field(const zorn_cell_descriptor_t *d, uint32_t type, uint32_t base,
                  const char *name, zorn_capture_field_t *out)
{
    if (type >= d->type_count) return false;
    const zorn_type_desc_t *t = &d->types[type];
    if (!struct_layout(d, type) || base % t->align) return false;
    for (uint32_t i = 0; i < t->count; i++) {
        const zorn_field_desc_t *f = &t->fields[i];
        if (strcmp(f->name, name)) continue;
        if (f->type >= d->type_count) return false;
        const zorn_type_desc_t *v = &d->types[f->type];
        if (f->offset > t->size || v->size > t->size - f->offset || base > UINT32_MAX - f->offset)
            return false;
        *out = (zorn_capture_field_t){base + f->offset, v->size, f->type};
        return true;
    }
    return false;
}

static bool kind(const zorn_cell_descriptor_t *d, zorn_capture_field_t f, uint32_t k, uint32_t size)
{
    return f.type < d->type_count && d->types[f.type].kind == k && f.size == size;
}

static bool plain(const zorn_cell_descriptor_t *d, uint32_t type, unsigned depth)
{
    if (type >= d->type_count || depth > 16) return false;
    const zorn_type_desc_t *t = &d->types[type];
    if (!aligned_type(t) || t->align > 8 || t->size > ZORN_CAPTURE_VALUE_MAX) return false;
    switch (t->kind) {
    case ZORN_K_BOOL: case ZORN_K_I8: case ZORN_K_U8: return t->size == 1;
    case ZORN_K_I16: case ZORN_K_U16: return t->size == 2;
    case ZORN_K_I32: case ZORN_K_U32: case ZORN_K_F32: return t->size == 4;
    case ZORN_K_I64: case ZORN_K_U64: case ZORN_K_USIZE: case ZORN_K_F64: return t->size == 8;
    case ZORN_K_ENUM:
        if (t->size != 4 || !t->count || t->count > 128 || !t->variants) return false;
        for (uint32_t i = 0; i < t->count; i++) if (!t->variants[i]) return false;
        return true;
    case ZORN_K_OPTION:
        return t->elem < d->type_count && plain(d, t->elem, depth + 1) &&
               t->payload_offset >= 1 && t->payload_offset % d->types[t->elem].align == 0 &&
               t->payload_offset <= t->size && d->types[t->elem].size <= t->size - t->payload_offset;
    case ZORN_K_ARRAY:
        return t->elem < d->type_count && plain(d, t->elem, depth + 1) && t->count &&
               (uint64_t)t->count * d->types[t->elem].size == t->size;
    case ZORN_K_STRUCT:
        if (!struct_layout(d, type)) return false;
        for (uint32_t i = 0; i < t->count; i++)
            if (!plain(d, t->fields[i].type, depth + 1)) return false;
        return true;
    default: return false;
    }
}

static bool plan(const zorn_cell_descriptor_t *d, void *state, void *resources, zorn_capture_plan_t *p)
{
    static const char *const entities[9] = {"terrain", "house", "tree_a_trunk", "tree_a_crown",
        "tree_b_trunk", "tree_b_crown", "car", "person", "sun"};
    zorn_capture_field_t window, world, models, frame, names, model_names, entity;
    if (!d || !state || d->state_type >= d->type_count || strcmp(d->cell_name, "sandbox")) return false;
    if (!field(d, d->state_type, 0, "window", &window) ||
        !kind(d, window, ZORN_K_HANDLE, sizeof(zorn_handle_t)) ||
        !field(d, d->state_type, 0, "pending_image", &frame) ||
        !field(d, frame.type, frame.offset, "rgba", &p->rgba) ||
        !kind(d, p->rgba, ZORN_K_BYTES, sizeof(zorn_bytes_t)) ||
        !field(d, frame.type, frame.offset, "ids", &p->ids) ||
        !kind(d, p->ids, ZORN_K_SEQ, sizeof(zorn_seq_t)) ||
        !field(d, frame.type, frame.offset, "width", &p->width) ||
        !kind(d, p->width, ZORN_K_USIZE, sizeof(uint64_t)) ||
        !field(d, frame.type, frame.offset, "height", &p->height) ||
        !kind(d, p->height, ZORN_K_USIZE, sizeof(uint64_t)) ||
        !field(d, d->state_type, 0, "pending_names", &names) ||
        d->types[names.type].kind != ZORN_K_ARRAY || d->types[names.type].count != 10 ||
        names.size != 10 * sizeof(zorn_bytes_t) || d->types[names.type].elem >= d->type_count ||
        d->types[d->types[names.type].elem].kind != ZORN_K_STRING ||
        d->types[d->types[names.type].elem].size != sizeof(zorn_bytes_t) ||
        !field(d, d->state_type, 0, "world", &world) ||
        !field(d, world.type, world.offset, "materials", &p->materials) ||
        d->types[p->materials.type].kind != ZORN_K_STRUCT || !plain(d, p->materials.type, 0) ||
        !field(d, d->state_type, 0, "models", &models) ||
        !field(d, models.type, models.offset, "entities", &p->models) ||
        !kind(d, p->models, ZORN_K_SEQ, sizeof(zorn_seq_t)) ||
        !field(d, models.type, models.offset, "pending_names", &model_names) ||
        !kind(d, model_names, ZORN_K_SEQ, sizeof(zorn_seq_t))) return false;
    uint32_t ids_elem = d->types[p->ids.type].elem;
    uint32_t model_elem = d->types[p->models.type].elem;
    uint32_t name_elem = d->types[model_names.type].elem;
    if (ids_elem >= d->type_count || d->types[ids_elem].kind != ZORN_K_U32 || d->types[ids_elem].size != 4 ||
        model_elem >= d->type_count || d->types[model_elem].kind != ZORN_K_STRUCT ||
        name_elem >= d->type_count || d->types[name_elem].kind != ZORN_K_STRING ||
        d->types[name_elem].size != sizeof(zorn_bytes_t) ||
        !field(d, model_elem, 0, "id", &p->model_id) || !kind(d, p->model_id, ZORN_K_U32, 4) ||
        !field(d, model_elem, 0, "material", &p->model_material) ||
        d->types[p->model_material.type].kind != ZORN_K_STRUCT || !plain(d, p->model_material.type, 0)) return false;
    p->model_stride = d->types[model_elem].size;
    p->model_names = model_names;
    p->names = names;
    p->materials_type = p->materials.type;
    p->material_type = p->model_material.type;
    for (unsigned i = 0; i < 9; i++) {
        zorn_capture_object_plan_t *o = &p->objects[i];
        if (!field(d, world.type, world.offset, entities[i], &entity) ||
            !field(d, entity.type, entity.offset, "mesh", &o->mesh) || !kind(d, o->mesh, ZORN_K_ENUM, 4) ||
            !plain(d, o->mesh.type, 0) ||
            !field(d, entity.type, entity.offset, "material", &o->material) || !kind(d, o->material, ZORN_K_ENUM, 4) ||
            !plain(d, o->material.type, 0) ||
            !field(d, entity.type, entity.offset, "material_override", &o->override) ||
            d->types[o->override.type].kind != ZORN_K_OPTION ||
            d->types[o->override.type].elem != p->material_type || !plain(d, o->override.type, 0)) return false;
        if (i && (o->mesh.type != p->mesh_type || o->material.type != p->objects[0].material.type ||
                  o->override.type != p->override_type)) return false;
        p->mesh_type = o->mesh.type;
        p->override_type = o->override.type;
    }
    memcpy(&p->window, (const unsigned char *)state + window.offset, sizeof p->window);
    if (!zorn_window_capture_matches(resources, p->window)) return false;
    p->root = state;
    p->resources = resources;
    p->types = d->types;
    return true;
}

void zorn_capture_begin(const zorn_cell_descriptor_t *d, void *state, void *resources, zorn_capture_t **storage)
{
    if (zorn_window_capture_fd() < 0 || zorn_capture_active) return;
    zorn_capture_plan_t p = {0};
    if (!plan(d, state, resources, &p)) return;
    if (!*storage) *storage = malloc(sizeof **storage);
    zorn_capture_t *c = *storage;
    if (!c) return;
    c->plan = p;
    c->sequence = 0;
    zorn_capture_active = c;
}

static bool value(zorn_json_t *j, const zorn_capture_plan_t *p, uint32_t type, const void *ptr)
{
    zorn_reflect_options_t opts = ZORN_REFLECT_UNPAGED;
    zorn_reflect_page_t page = {0};
    return zorn_reflect_write(p->types, type, ptr, &opts, j, &page) && !page.truncated;
}

static bool text(zorn_json_t *j, const zorn_capture_t *c, zorn_capture_text_t t)
{
    return zorn_json_string_n(j, (const char *)c->text + t.start, t.len);
}

/* Saturating upper bounds include JSON quoting and worst-case byte escaping. */
static size_t bound_add(size_t a, size_t b)
{
    const size_t over = ZORN_CAPTURE_META_MAX + 1u;
    return a >= over || b >= over || a > over - b ? over : a + b;
}

static size_t string_bound(size_t len)
{
    const size_t over = ZORN_CAPTURE_META_MAX + 1u;
    return len > (over - 2) / 6 ? over : 2 + len * 6;
}

static size_t value_bound(const zorn_type_desc_t *types, uint32_t type)
{
    const zorn_type_desc_t *t = &types[type];
    size_t n = 2;
    switch (t->kind) {
    case ZORN_K_ENUM:
        for (uint32_t i = 0; i < t->count; i++) {
            size_t len = strnlen(t->variants[i], ZORN_CAPTURE_META_MAX + 1u);
            size_t b = string_bound(len);
            if (b > n) n = b;
        }
        return n;
    case ZORN_K_OPTION:
        return bound_add(10, value_bound(types, t->elem));
    case ZORN_K_ARRAY: {
        size_t elem = bound_add(1, value_bound(types, t->elem));
        if (elem > ZORN_CAPTURE_META_MAX / t->count) return ZORN_CAPTURE_META_MAX + 1u;
        return bound_add(2, elem * t->count);
    }
    case ZORN_K_STRUCT:
        for (uint32_t i = 0; i < t->count; i++) {
            const zorn_field_desc_t *f = &t->fields[i];
            size_t len = strnlen(f->name, ZORN_CAPTURE_META_MAX + 1u);
            n = bound_add(n, bound_add(2, string_bound(len)));
            n = bound_add(n, value_bound(types, f->type));
        }
        return n;
    default:
        return 64;
    }
}

static bool metadata_fits(const zorn_capture_t *c)
{
    const zorn_capture_plan_t *p = &c->plan;
    size_t n = 128;
    for (unsigned i = 0; i < 10; i++) n = bound_add(n, string_bound(c->names[i].len));
    size_t object = 64;
    object = bound_add(object, value_bound(p->types, p->mesh_type));
    object = bound_add(object, value_bound(p->types, p->objects[0].material.type));
    object = bound_add(object, value_bound(p->types, p->override_type));
    for (unsigned i = 0; i < 9; i++) n = bound_add(n, object);
    n = bound_add(n, value_bound(p->types, p->materials_type));
    size_t model = bound_add(64, value_bound(p->types, p->material_type));
    for (uint32_t i = 0; i < c->model_count; i++) {
        n = bound_add(n, model);
        n = bound_add(n, string_bound(c->models[i].name.len));
    }
    return n <= ZORN_CAPTURE_META_MAX;
}

static bool metadata(zorn_capture_t *c, zorn_json_t *j)
{
    const zorn_capture_plan_t *p = &c->plan;
    if (!zorn_json_object_begin(j) || !zorn_json_key(j, "names") || !zorn_json_array_begin(j)) return false;
    for (unsigned i = 0; i < 10; i++) if (!text(j, c, c->names[i])) return false;
    if (!zorn_json_array_end(j) || !zorn_json_key(j, "objects") || !zorn_json_array_begin(j)) return false;
    for (unsigned i = 0; i < 9; i++) {
        if (!zorn_json_object_begin(j) || !zorn_json_key(j, "id") || !zorn_json_u64(j, i + 1) ||
            !zorn_json_key(j, "mesh") || !value(j, p, p->mesh_type, &c->mesh[i]) ||
            !zorn_json_key(j, "material") || !value(j, p, p->objects[i].material.type, &c->material[i]) ||
            !zorn_json_key(j, "override") || !value(j, p, p->override_type, c->overrides[i]) ||
            !zorn_json_object_end(j)) return false;
    }
    if (!zorn_json_array_end(j) || !zorn_json_key(j, "materials") ||
        !value(j, p, p->materials_type, c->materials) || !zorn_json_key(j, "models") ||
        !zorn_json_array_begin(j)) return false;
    for (uint32_t i = 0; i < c->model_count; i++) {
        if (!zorn_json_object_begin(j) || !zorn_json_key(j, "id") || !zorn_json_u64(j, c->models[i].id) ||
            !zorn_json_key(j, "name") || !text(j, c, c->models[i].name) ||
            !zorn_json_key(j, "material") || !value(j, p, p->material_type, c->models[i].material) ||
            !zorn_json_object_end(j)) return false;
    }
    return zorn_json_array_end(j) && zorn_json_object_end(j) && zorn_json_size(j) <= ZORN_CAPTURE_META_MAX;
}

static void put32(unsigned char *p, uint32_t v)
{
    for (unsigned i = 0; i < 4; i++) p[i] = (unsigned char)(v >> (8 * i));
}
static void put64(unsigned char *p, uint64_t v)
{
    for (unsigned i = 0; i < 8; i++) p[i] = (unsigned char)(v >> (8 * i));
}

static bool known_ids(const zorn_capture_t *c)
{
    for (uint32_t i = 0; i < c->model_count; i++) {
        uint32_t id = c->models[i].id;
        if (id <= 9) return false;
        for (uint32_t j = 0; j < i; j++)
            if (c->models[j].id == id) return false;
    }
    for (uint32_t i = 0; i < c->bytes; i += 4) {
        uint32_t id;
        memcpy(&id, c->planes + c->bytes + i, sizeof id);
        if (id <= 9) continue;
        uint32_t j = 0;
        while (j < c->model_count && c->models[j].id != id) j++;
        if (j == c->model_count) return false;
    }
    return true;
}
void zorn_capture_end(bool success, uint64_t generation, const char *ir_hash)
{
    zorn_capture_t *c = zorn_capture_active;
    zorn_capture_active = NULL;
    if (!c) return;
    zorn_json_t j = {0};
    if (!success || !c->sequence || c->sequence == UINT64_MAX || !ir_hash || strlen(ir_hash) != 64 ||
        !zorn_window_capture_matches(c->plan.resources, c->plan.window) ||
        !known_ids(c) || !metadata_fits(c) || !metadata(c, &j)) goto done;
    int fd = zorn_window_capture_fd();
    struct flock lock = {.l_type = F_WRLCK, .l_whence = SEEK_SET};

    if (fd < 0 || fcntl(fd, F_SETLK, &lock) < 0) goto done;
    unsigned char header[128] = {0};
    unsigned char zero[4] = {0};
    memcpy(header, "ZRCAP001", 8);
    put32(header + 8, 1);
    put32(header + 12, c->width);
    put32(header + 16, c->height);
    put32(header + 20, (uint32_t)zorn_json_size(&j));
    put64(header + 24, c->sequence);
    put64(header + 32, generation);
    memcpy(header + 40, ir_hash, 64);
    if (pwrite(fd, zero, sizeof zero, 8) == sizeof zero &&
        pwrite(fd, header, sizeof header, 0) == sizeof header &&
        pwrite(fd, zorn_json_data(&j), zorn_json_size(&j), 128) == (ssize_t)zorn_json_size(&j) &&
        pwrite(fd, c->planes, (size_t)c->bytes * 2, 128 + ZORN_CAPTURE_META_MAX) == (ssize_t)((size_t)c->bytes * 2)) {
        put32(zero, 2);
        (void)pwrite(fd, zero, 1, 8);
    }
    lock.l_type = F_UNLCK;
    (void)fcntl(fd, F_SETLK, &lock);
done:
    zorn_json_destroy(&j);
    memset(&c->plan, 0, sizeof c->plan);
}
