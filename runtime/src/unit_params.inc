enum { MAX_PREPARED_UNITS = 64 };
typedef struct prepared_unit {
    char id[33];
    zorn_host_image_t *image;
    uint64_t generation;
    uint64_t age;
} prepared_unit_t;
typedef struct unit_store { prepared_unit_t units[MAX_PREPARED_UNITS]; uint64_t next_age; } unit_store_t;

static void destroy_units(zorn_host_t *host, void *data)
{
    unit_store_t *s = data;
    for (size_t i = 0; i < MAX_PREPARED_UNITS; i++)
        if (s->units[i].image) zorn_host_image_unload(host, s->units[i].image);
    free(s);
}

static bool request_fields(const zorn_host_req_t *req, zorn_host_reply_t *reply, const zorn_json_value_t *obj,
                           const char *const *allowed, size_t count)
{
    for (const zorn_json_value_t *a = zorn_json_first(obj); a; a = zorn_json_next(obj, a)) {
        size_t n;
        const char *key = zorn_json_get_key(req->doc, a, &n);
        size_t i;
        for (i = 0; i < count; i++)
            if (strlen(allowed[i]) == n && !memcmp(key, allowed[i], n)) break;
        if (i == count) return bad_param(reply, "params", "known fields only");
        for (const zorn_json_value_t *b = zorn_json_next(obj, a); b; b = zorn_json_next(obj, b)) {
            size_t bn;
            const char *bk = zorn_json_get_key(req->doc, b, &bn);
            if (n == bn && !memcmp(key, bk, n)) return bad_param(reply, "params", "unique fields");
        }
    }
    return true;
}

static bool generation(const zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply)
{
    uint64_t n;
    if (!zorn_json_get_u64(zorn_json_get(req->doc, req->params, "base_generation"), &n))
        return bad_param(reply, "base_generation", "an unsigned integer");
    return zorn_host_check_base_generation(host, req, reply, "E_UNIT_STALE_BASE");
}

static bool new_id(char out[33])
{
    unsigned char bytes[16];
    int fd;
    do { fd = open("/dev/urandom", O_RDONLY | O_CLOEXEC); } while (fd < 0 && errno == EINTR);
    if (fd < 0) return false;
    size_t off = 0;
    while (off < sizeof(bytes)) {
        ssize_t n = read(fd, bytes + off, sizeof(bytes) - off);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) { close(fd); return false; }
        off += (size_t)n;
    }
    if (close(fd) != 0) return false;
    static const char hex[] = "0123456789abcdef";
    for (size_t i = 0; i < sizeof(bytes); i++) {
        out[2*i] = hex[bytes[i] >> 4];
        out[2*i+1] = hex[bytes[i] & 15];
    }
    out[32] = 0;
    return true;
}

static prepared_unit_t *find_unit(unit_store_t *s, const char *id)
{
    for (size_t i = 0; i < MAX_PREPARED_UNITS; i++)
        if (s->units[i].image && !strcmp(s->units[i].id, id)) return &s->units[i];
    return NULL;
}

static void project_text(char *dst, size_t cap, const char *src, size_t len,
                         const zorn_param_unit_descriptor_t *d, const zorn_unit_arg_t *args)
{
    size_t used = 0;
    const char *open = memchr(src, '(', len);
    for (size_t i = 0; i < len && used + 1 < cap;) {
        if (open && src + i > open && (i == 0 || !(isalnum((unsigned char)src[i-1]) || src[i-1] == '_')) &&
            i + 3 < len && !memcmp(src + i, "arg", 3) && isdigit((unsigned char)src[i+3])) {
            size_t j = i + 3;
            unsigned index = 0;
            while (j < len && isdigit((unsigned char)src[j]) && index <= 128)
                index = index * 10 + (unsigned)(src[j++] - '0');
            if (index < d->param_count && (j == len || !(isalnum((unsigned char)src[j]) || src[j] == '_'))) {
                char literal[32];
                int n = d->param_types[index] == ZORN_UNIT_ARG_U64
                    ? snprintf(literal, sizeof(literal), "%" PRIu64 "u64", args[index].u64)
                    : snprintf(literal, sizeof(literal), "%" PRId64 "i64", args[index].i64);
                size_t copy = (size_t)n < cap - used - 1 ? (size_t)n : cap - used - 1;
                memcpy(dst + used, literal, copy);
                used += copy;
                i = j;
                continue;
            }
        }
        dst[used++] = src[i++];
    }
    dst[used] = 0;
}

static void project_fault(zorn_host_fault_t *f, const zorn_param_unit_descriptor_t *d,
                          const zorn_unit_arg_t *args)
{
    if (!f->has_site || strcmp(f->function, "<eval>") || !strcmp(f->expr, "<eval>")) return;
    char text[sizeof(f->expr)];
    project_text(text, 121, d->base.source, strlen(d->base.source), d, args);
    size_t n = strlen(text);
    if (n == 120) {
        while (n && ((unsigned char)text[n-1] & 0xc0) == 0x80) n--;
        if (n && ((unsigned char)text[n-1] & 0x80)) {
            unsigned char lead = (unsigned char)text[n-1];
            size_t width = lead < 0xe0 ? 2 : lead < 0xf0 ? 3 : 4;
            if (120 - (n - 1) < width) text[n-1] = 0;
        }
    }
    memcpy(f->expr, text, strlen(text) + 1);
    if (f->line == 1 && f->column > 1) {
        size_t n = f->column - 1, len = strlen(d->base.source);
        if (n <= len) {
            char prefix[4096];
            project_text(prefix, sizeof(prefix), d->base.source, n, d, args);
            f->column = (uint32_t)strlen(prefix) + 1;
        }
    }
}

static void m_prepared(zorn_host_t *host, const zorn_host_req_t *req, zorn_host_reply_t *reply, void *user)
{
    unit_store_t *s = user;
    bool prepare = !strcmp(req->method, "eval_prepare");
    bool release = !strcmp(req->method, "eval_release");
    static const char *const prep_fields[] = {"so_path", "base_ir_hash", "base_generation"};
    static const char *const run_fields[] = {"unit_id", "base_ir_hash", "base_generation", "args", "deadline_ms"};
    static const char *const release_fields[] = {"unit_id"};
    static const char *const root_fields[] = {"v", "id", "method", "params", "timeout_ms"};
    if (req->wire != 1) {
        zorn_host_reply_error(reply, "E_UNKNOWN_METHOD", "unknown method");
        return;
    }
    if (!request_fields(req, reply, zorn_json_root(req->doc), root_fields, 5) ||
        !request_fields(req, reply, req->params, prepare ? prep_fields : release ? release_fields : run_fields,
                        prepare ? 3 : release ? 1 : 5)) return;
    const char *base = NULL, *id = NULL, *path = NULL;
    uint64_t deadline = 200;
    if (prepare) {
        if (!required_string(req, reply, "so_path", &path)) return;
    } else if (!required_string(req, reply, "unit_id", &id)) return;
    if (!release && (!required_string(req, reply, "base_ir_hash", &base) ||
                     !generation(host, req, reply))) return;
    if (!prepare && !release) {
        if (!zorn_host_param_u64(req, reply, "deadline_ms", 200, &deadline)) return;
        if (deadline > UINT32_MAX) { bad_param(reply, "deadline_ms", "an integer below 2^32"); return; }
    }
    prepared_unit_t *slot = NULL;
    if (prepare) {
        for (size_t i = 0; i < MAX_PREPARED_UNITS; i++)
            if (!s->units[i].image) { slot = &s->units[i]; break; }
        if (!slot) {
            slot = &s->units[0];
            for (size_t i = 1; i < MAX_PREPARED_UNITS; i++)
                if (s->units[i].age < slot->age) slot = &s->units[i];
        }
    } else if (!(slot = find_unit(s, id))) {
        zorn_json_t *j = zorn_host_reply_error(reply, "E_BAD_REQUEST", "unknown prepared unit");
        (void)(zorn_json_key(j, "param") && zorn_json_string(j, "unit_id") &&
               zorn_json_key(j, "reason") && zorn_json_string(j, "unknown"));
        return;
    }
    if (release) {
        zorn_host_image_unload(host, slot->image);
        memset(slot, 0, sizeof(*slot));
        zorn_host_reply_result(reply);
        return;
    }
    zorn_host_error_t err;
    zorn_host_error_init(&err);
    zorn_domain_t *scratch = NULL;
    zorn_fnptr_t *imports = NULL;
    zorn_host_image_t *image = prepare ? zorn_host_image_load(host, path, ZORN_UNIT_DESCRIBE_SYMBOL, &err)
                                       : slot->image;
    if (!image) goto done_prepared;
    const zorn_param_unit_descriptor_t *d = zorn_host_image_descriptor(image);
    if (!prepare && slot->generation != zorn_host_generation(host)) {
        zorn_host_error_set(&err, "E_UNIT_STALE_BASE", "the prepared unit belongs to another generation");
        goto done_prepared;
    }
    if (!unit_gates(&d->base, zorn_host_active_descriptor(host), base, false, true, &err)) goto done_prepared;
    if (d->base.import_count) {
        imports = malloc((size_t)d->base.import_count * sizeof(*imports));
        if (!imports) goto prepared_oom;
        if (!resolve_imports(host, &d->base, false, imports, &err)) goto done_prepared;
    }
    if (prepare) {
        char idbuf[33];
        do {
            if (!new_id(idbuf)) {
                zorn_host_error_set(&err, "E_INTERNAL", "cannot generate a unit id");
                goto done_prepared;
            }
        } while (find_unit(s, idbuf));
        if (slot->image) zorn_host_image_unload(host, slot->image);
        memcpy(slot->id, idbuf, sizeof(slot->id));
        slot->generation = zorn_host_generation(host);
        slot->age = ++s->next_age;
        slot->image = image;
        zorn_json_t *j = zorn_host_reply_result(reply);
        (void)(zorn_json_key(j, "unit_id") && zorn_json_string(j, slot->id));
        goto done_prepared;
    }
    const zorn_json_value_t *array = zorn_json_get(req->doc, req->params, "args");
    if (zorn_json_kind(array) != ZORN_JSON_ARRAY) { bad_param(reply, "args", "an array"); goto done_prepared; }
    zorn_unit_arg_t args[128];
    const zorn_json_value_t *v = zorn_json_first(array);
    for (uint32_t i = 0; i < d->param_count; i++) {
        if (!v || !zorn_json_is_integer_literal(v) ||
            !(d->param_types[i] == ZORN_UNIT_ARG_U64 ? zorn_json_get_u64(v, &args[i].u64)
                                                           : zorn_json_get_i64(v, &args[i].i64))) {
            bad_param(reply, "args", "exactly the declared integer types and ranges");
            goto done_prepared;
        }
        v = zorn_json_next(array, v);
    }
    if (v) { bad_param(reply, "args", "exactly the declared number of arguments"); goto done_prepared; }
    const zorn_type_desc_t *t = &d->base.types[d->base.result_type];
    scratch = zorn_domain_create(zorn_domain_quota(zorn_host_live_domain(host)));
    unit_call_t c = {.unit = &d->base, .state = zorn_host_live_state(host), .args = args};
    if (!scratch || !(c.result = zorn_domain_alloc(scratch, t->size, t->align))) goto prepared_oom;
    zorn_guard_result_t r;
    zorn_host_run_guarded(host, scratch, imports, call_eval, &c, (uint32_t)deadline, &r);
    if (r.kind != ZORN_GUARD_OK) {
        zorn_host_fault_describe(host, d->base.trap_sites, d->base.trap_site_count, &r, "eval", &err.fault);
        project_fault(&err.fault, d, args);
        zorn_host_after_unit_trap(host, &r, false, &err.fault);
        zorn_host_error_set(&err, zorn_host_fault_is_timeout(&err.fault) ? "E_EVAL_TIMEOUT" : "E_EVAL_TRAP",
                            "eval trapped or exceeded its deadline");
        goto done_prepared;
    }
    (void)write_result(reply, &d->base, c.result, &err);
    goto done_prepared;
prepared_oom:
    zorn_host_error_set(&err, "E_OOM", "cannot allocate unit resources");
done_prepared:
    if (scratch) zorn_domain_destroy(scratch);
    free(imports);
    if (prepare && image && slot->image != image) zorn_host_image_unload(host, image);
    if (err.code) zorn_host_reply_host_error(reply, &err);
}
