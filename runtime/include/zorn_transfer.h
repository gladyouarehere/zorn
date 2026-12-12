#ifndef ZORN_TRANSFER_H
#define ZORN_TRANSFER_H

/* Private managed wire 3 of zorn-host (DESIGN.md §8.5.1 "Managed wire 3
 * byte transfers (A87)", supervisor <-> host). Runtime-internal.
 *
 * Negotiation. On an inherited --control-fd stream the first frame decides the
 * protocol. {"v":2,"id":ID,"method":"negotiate","params":{"versions":[...]}}
 * offers a nonempty array of at most 64 distinct versions in 1..2^32-1 (else
 * E_BAD_REQUEST, v:2, the stream stays undecided). An offer containing 3
 * selects wire 3: {"v":2,"id":ID,"ok":true,"result":{"version":3}}. Any other
 * offer is E_PROTOCOL_VERSION with details.supported [3] (v:2) and the stream
 * closes. A first ordinary v:1 (or version-less) frame selects legacy wire 1
 * for the stream, unchanged. A v:3 frame before negotiation is
 * E_PROTOCOL_VERSION with supported [2,1] (the frame versions that phase
 * accepts; [2] for --await-seed, which has no legacy) and closes the stream.
 * The standalone socket listener never offers wire 3.
 *
 * Framing after selection. Every frame is a JSON object with members v, id,
 * method and optionally params (object) and timeout_ms (u64); a duplicate or
 * other member is E_BAD_REQUEST. v must be the integer 3: any other version,
 * or a second negotiate, is E_PROTOCOL_VERSION with supported [3] and closes
 * the stream. id is 1-128 characters of [A-Za-z0-9._-] (else E_BAD_REQUEST
 * with id null). Replies use the §8.2 envelope with "v":3. Request lines keep
 * the 1 MiB ceiling (ZORN_RPC_MAX_REQUEST); a reply of ZORN_WIRE3_REPLY_MAX bytes
 * or more including its LF is replaced by E_BAD_REQUEST reason "result_limit".
 *
 * Methods on wire 3. ping, inspect (also brief), state, checkpoint, resume and
 * shutdown keep their host forms; checkpoint omits the private "path". The
 * wire 1 whole-text source, path-based patch and every other method are
 * E_UNKNOWN_METHOD. Integers are exact u64 JSON integer tokens (a wire 3 or
 * negotiate frame with any fraction or exponent token is E_BAD_REQUEST, field
 * "number" or "versions"); every listed
 * parameter is required and no other member is accepted (E_BAD_REQUEST with
 * details.reason "unknown_field", "duplicate_field", "missing_field" or
 * "invalid_field" and details.field).
 *
 *   source_open {} or {"format":"ir"} -> {transfer_id,
 *       artifact:{length,sha256}, commit_id, ir_hash, granted}. At the update
 *       point the cell thread copies the active generation's canonical .zorn
 *       text or IR with the store head commit id, ir_hash and sorted grants;
 *       the RPC thread writes it to a private read-only file and hashes it.
 *       The IR digest equals ir_hash for a valid descriptor; the supervisor
 *       checks both against its sampled generation. A later commit cannot
 *       change the handle's bytes or metadata. E_NO_STORE without a store.
 *   code_open {artifact:{length,sha256}} -> {transfer_id}: a binary upload
 *       (no UTF-8 requirement); the declared length is charged to the storage
 *       budget before the handle exists.
 *   get_chunk {transfer_id,offset,length} -> {offset,length,sha256,data}
 *       (1 <= length <= 65536, else E_BAD_REQUEST reason "chunk_length").
 *   put_chunk {transfer_id,chunk:{offset,length,sha256,data}} -> {next_offset}
 *   put_status {transfer_id} -> {next_offset,sealed}
 *   put_seal {transfer_id} -> {artifact}
 *   transfer_close {transfer_id} -> {} (idempotent for any well-formed ID)
 *   patch {transfer_id,proposal_id,base_commit,base_ir_hash,ir_hash,added_caps}
 *       -> {old_gen,new_gen,migrated,probation_ticks,commit_id}. The transfer
 *       is a sealed code upload of this stream. At the update point base_commit
 *       must be the store head and base_ir_hash the active program, else
 *       E_PATCH_STALE_BASE with base_commit, base_ir_hash, commit_id, ir_hash
 *       and no candidate code is loaded. Then the §7.3 patch of the sealed
 *       bytes (copied privately by the loader) with note "managed:"+proposal_id,
 *       probation_ticks 1, deadline_ms 200, snapshot full and grant added_caps
 *       (sorted, unique). A successful patch consumes the transfer; a refused
 *       or rolled-back one leaves it open.
 *
 * Chunks: exactly {offset,length,sha256,data}; data is RFC 4648 base64 with
 * padding, canonical zero pad bits and no whitespace. Base64, decoded length
 * and digest are checked before anything is written (E_TRANSFER_INVALID
 * reason "encoding", "length", "digest"). An upload range starts at the
 * accepted prefix (an extension) or lies within it byte-identical (accepted
 * without writing); anything else is E_TRANSFER_STATE "range" (gaps,
 * overlapping extensions, beyond the declared length) or "conflict" (a
 * nonidentical duplicate), both with next_offset. A seal before the whole
 * prefix is "incomplete" with next_offset and keeps progress; a whole-object
 * digest mismatch discards the upload (E_TRANSFER_INVALID "digest"). A repeated
 * seal returns the descriptor; a later write is "sealed". A verb of the other
 * direction is "wrong_direction"; an unknown, expired, closed or foreign ID is
 * "unknown_transfer" (scope is checked before state). A malformed transfer_id
 * (not 32 lowercase hex digits) is E_BAD_REQUEST. Transfer IDs are 128 random
 * bits from /dev/urandom. Every handle dies with the process.
 *
 * Budgets (managed only; flags valid only with --control-fd):
 *   --transfer-storage BYTES  declared uploads plus pinned source copies
 *                             (default ZORN_TRANSFER_DEFAULT_STORAGE)
 *   --transfer-handles N      live handles (default ZORN_TRANSFER_DEFAULT_HANDLES)
 *   --transfer-idle-ms MS     idle lifetime (default ZORN_TRANSFER_DEFAULT_IDLE_MS)
 * Exhaustion is E_TRANSFER_LIMIT with resource "storage" or "in_flight" and the
 * configured limit. An idle handle expires (afterwards "unknown_transfer") and
 * its file is removed. A file I/O failure is E_STORE_WRITE and keeps the
 * previous prefix (or discards a pin being written). No transfer error starts
 * a build, changes cell state or grants. Shared verbs run on the RPC thread;
 * a mutex serializes every operation on the handle table.
 *
 * Seed bootstrap (--await-seed, which needs --control-fd and --store DIR, takes
 * no cell .so and refuses a store whose journal is not empty with
 * E_STORE_MISMATCH reason "not_empty"). Before any cell exists the host serves
 * negotiate (first, else E_PROTOCOL_VERSION supported [2] and close), ping
 * (status "awaiting_seed", cell_name null), code_open, get_chunk, put_chunk,
 * put_status, put_seal, transfer_close and install_seed
 * {transfer_id,ir_hash,granted}. The other host methods are E_CELL_BUSY with
 * details.reason "awaiting_seed"; unknown methods E_UNKNOWN_METHOD. granted
 * must equal the sorted --grant set (no --grant: the empty set; else
 * E_BAD_REQUEST reason "granted_mismatch") and the probed cell's ir_hash must
 * equal ir_hash (E_BUNDLE_MISMATCH) before the store is created: a refusal
 * writes nothing and the seed phase continues. On success the sealed file
 * becomes the cell argument, the store is bootstrapped as usual, the reply
 * {commit_id,generation,ir_hash} is written on the control stream and only
 * then the ready line on stdout, and the same negotiated stream continues on
 * wire 3. A failed bootstrap answers install_seed with the start-up error and
 * exits 1. EOF, SIGINT/SIGTERM or a refusal that closes the stream before
 * install_seed exits 0 without creating the store. */

#include "zorn_host.h"
#include "zorn_json.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define ZORN_TRANSFER_CHUNK_MAX 65536
#define ZORN_WIRE3_REPLY_MAX ((size_t)16 << 20) /* bytes including the LF */
#define ZORN_TRANSFER_DEFAULT_STORAGE ((uint64_t)1 << 30)
#define ZORN_TRANSFER_DEFAULT_HANDLES 16u
#define ZORN_TRANSFER_DEFAULT_IDLE_MS 60000u
#define ZORN_TRANSFER_SCOPE_CONTROL 1 /* the scope of the single managed control stream */

/* Canonical padded RFC 4648, shared with private desktop trials. Decode
 * returns -1 for malformed/empty input or -2 for insufficient space.
 * Encoding writes 4 * ceil(n/3) bytes without a terminating NUL. */
long zorn_b64_decode(const char *s, size_t len, unsigned char *out, size_t cap);
size_t zorn_b64_encode(const unsigned char *p, size_t n, char *out);

typedef struct zorn_transfer zorn_transfer_t;

typedef struct zorn_transfer_limits {
    uint64_t storage;
    uint32_t handles, idle_ms;
} zorn_transfer_limits_t;

/* Staging files live in gen_dir (removed with it). Thread-safe after creation. */
zorn_transfer_t *zorn_transfer_create(const char *gen_dir, const zorn_transfer_limits_t *limits);
void zorn_transfer_destroy(zorn_transfer_t *t);
/* Expires idle handles; the next expiry (CLOCK_MONOTONIC ns), 0 when none. */
void zorn_transfer_sweep(zorn_transfer_t *t);
uint64_t zorn_transfer_next_expiry(zorn_transfer_t *t);

/* ---- Framing ---------------------------------------------------------------- */

enum { ZORN_WIRE_UNDECIDED, ZORN_WIRE_LEGACY, ZORN_WIRE_3 };

typedef enum {
    ZORN_FRAME_LEGACY, /* serve as wire 1 (the phase may now be ZORN_WIRE_LEGACY) */
    ZORN_FRAME_REPLY,  /* reply written; continue */
    ZORN_FRAME_CLOSE,  /* reply written; close the stream after it */
    ZORN_FRAME_WIRE3,  /* a valid wire 3 frame; info describes it */
} zorn_frame_t;

typedef struct zorn_frame_info {
    const char *method;
    const zorn_json_value_t *id, *params; /* params NULL when absent */
    bool has_timeout;
    uint64_t timeout_ms;
} zorn_frame_info_t;

/* Classifies one frame (line, len) parsed into doc of a managed stream in
 * phase *phase (updated). legacy: wire 1 may still be selected. */
zorn_frame_t zorn_wire_frame(int *phase, bool legacy, const char *line, size_t len, const zorn_json_doc_t *doc,
                         zorn_json_t *reply, zorn_frame_info_t *info);
/* An error reply {"v":v,"id","ok":false,"error":{code,message,details:{}}};
 * id is echoed when it is a string or integer, else null. */
void zorn_wire_error(zorn_json_t *reply, uint32_t v, const zorn_json_doc_t *doc, const zorn_json_value_t *id,
                   const char *code, const char *message);

/* ---- Transfers -------------------------------------------------------------- */

/* code_open, get_chunk, put_chunk, put_status, put_seal or transfer_close of a
 * wire 3 frame (any thread but the cell thread); false for another method.
 * scope identifies the stream. Writes a complete v:3 reply. */
bool zorn_transfer_verb(zorn_transfer_t *t, uint64_t scope, const zorn_json_doc_t *doc,
                      const zorn_json_value_t *root, const char *method, zorn_json_t *reply);

typedef struct zorn_transfer_pin zorn_transfer_pin_t;

/* The ctx of zorn_host_request_ex for a wire 3 request. source_open leaves a
 * captured source or IR in pin; the RPC thread completes it with
 * zorn_transfer_pin_finish, which replaces the provisional reply (deliver
 * false: the client is gone, the pin is discarded). */
typedef struct zorn_transfer_call {
    zorn_transfer_t *table;
    uint64_t scope;
    zorn_transfer_pin_t *pin;
} zorn_transfer_call_t;

void zorn_transfer_pin_finish(zorn_transfer_call_t *call, const zorn_json_doc_t *doc, const zorn_json_value_t *id,
                            bool deliver, zorn_json_t *reply);

/* ---- zorn-host extension (runtime/src/main.c) --------------------------- */

struct zorn_rpc_config;
extern const zorn_host_ext_t zorn_ext_transfer;
/* Before the extensions' pre_create: the prepared control stream, or -1. */
void zorn_transfer_ext_bind(int control_fd);
/* Fills the wire 3 members of a managed rpc configuration (no-op otherwise). */
void zorn_transfer_ext_rpc_config(struct zorn_rpc_config *cfg);
/* A start-up error object {"ok":false,"error":{...}} after install_seed was
 * accepted and before its reply: answers install_seed with it. */
void zorn_transfer_seed_failed(const char *startup_error_json);

#endif
