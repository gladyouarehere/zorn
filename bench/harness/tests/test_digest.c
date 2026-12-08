/* Include the real harness so these checks exercise its private digest and callbacks. */
#define main bench_host_main
#include "../bench_host.c"
#undef main

#include <assert.h>

enum { U64, BYTES, STRING, STRINGS, PAYLOAD };

typedef struct {
    uint32_t tag;
    union { zorn_bytes_t text; uint64_t number; } value;
} payload_t;

static const zorn_field_desc_t variants[] = {
    {"empty", UINT32_MAX, 0}, {"text", STRING, 0}, {"number", U64, 0},
};
static const zorn_type_desc_t types[] = {
    [U64] = {.kind = ZORN_K_U64, .size = sizeof(uint64_t)},
    [BYTES] = {.kind = ZORN_K_BYTES, .size = sizeof(zorn_bytes_t)},
    [STRING] = {.kind = ZORN_K_STRING, .size = sizeof(zorn_bytes_t)},
    [STRINGS] = {.kind = ZORN_K_SEQ, .size = sizeof(zorn_seq_t), .elem = STRING},
    [PAYLOAD] = {.kind = ZORN_K_PAYLOAD_ENUM, .size = sizeof(payload_t),
                 .count = 3, .payload_offset = offsetof(payload_t, value), .fields = variants},
};

static uint64_t value_digest(uint32_t type, const void *value)
{
    return digest(UINT64_C(14695981039346656037), types, type, value);
}

static void check_digest(void)
{
    uint8_t bytes_a[16] = {0, 127, 255}, bytes_b[32] = {0, 127, 255};
    zorn_bytes_t a = {bytes_a, 3, sizeof bytes_a}, b = {bytes_b, 3, sizeof bytes_b};
    uint64_t golden = value_digest(BYTES, &a);
    assert(golden == value_digest(BYTES, &b)); /* addresses and capacity are not values */
    bytes_b[1]++;
    assert(golden != value_digest(BYTES, &b));
    bytes_b[1]--;
    b.len--;
    assert(golden != value_digest(BYTES, &b));
    b.len++;

    uint8_t alpha_a[8] = {0xce, 0xb1, 0}, alpha_b[16] = {0xce, 0xb1, 0};
    uint8_t beta_a[8] = {'b', 'e', 't', 'a'}, beta_b[16] = {'b', 'e', 't', 'a'};
    zorn_bytes_t rows_a[2] = {{alpha_a, 3, sizeof alpha_a}, {beta_a, 4, sizeof beta_a}};
    zorn_bytes_t rows_b[2] = {{alpha_b, 3, sizeof alpha_b}, {beta_b, 4, sizeof beta_b}};
    zorn_seq_t seq_a = {(uint8_t *)rows_a, 2, 2}, seq_b = {(uint8_t *)rows_b, 2, 2};
    assert(value_digest(STRING, &rows_a[0]) == value_digest(STRING, &rows_b[0]));
    golden = value_digest(STRINGS, &seq_a);
    assert(golden == value_digest(STRINGS, &seq_b));
    beta_b[2] = 'x';
    assert(golden != value_digest(STRINGS, &seq_b));
    beta_b[2] = 't';
    seq_b.len = 1;
    assert(golden != value_digest(STRINGS, &seq_b));

    payload_t left = {.tag = 1, .value.text = rows_a[0]};
    payload_t right = {.tag = 1, .value.text = rows_b[0]};
    golden = value_digest(PAYLOAD, &left);
    assert(golden == value_digest(PAYLOAD, &right));
    alpha_b[2] = '!';
    assert(golden != value_digest(PAYLOAD, &right));
    alpha_b[2] = 0;
    right.tag = 2;
    right.value.number = 42;
    assert(golden != value_digest(PAYLOAD, &right));
    left.tag = right.tag = 0;
    assert(value_digest(PAYLOAD, &left) == value_digest(PAYLOAD, &right));
    left.tag = right.tag = 2;
    left.value.number = right.value.number = 42;
    assert(value_digest(PAYLOAD, &left) == value_digest(PAYLOAD, &right));
    right.value.number++;
    assert(value_digest(PAYLOAD, &left) != value_digest(PAYLOAD, &right));
}

static void check_bytes_clone_service(void)
{
    zorn_domain_t *domain = zorn_domain_create(0);
    assert(domain);
    zorn_ctx_host_t host = {.domain = domain};
    zorn_ctx_t ctx = {.host = &host};
    zorn_bytes_t source = {0}, clone = {0};
    api_bytes_grow(&ctx, &source, 0);
    source.data[0] = 0;
    source.data[1] = 42;
    source.len = 2;
    api_bytes_clone(&ctx, &source, &clone, 0);
    assert(clone.len == 2 && clone.data != source.data);
    assert(memcmp(source.data, clone.data, source.len) == 0);
    clone.data[1]++;
    assert(source.data[1] == 42);
    api_bytes_destroy(&ctx, &clone);
    api_bytes_destroy(&ctx, &source);
    assert(zorn_domain_bytes(domain) == 0);
    zorn_domain_destroy(domain);
}

int main(void)
{
    check_digest();
    check_bytes_clone_service();
    puts("bench_host digest and clone-service checks passed");
    return 0;
}
