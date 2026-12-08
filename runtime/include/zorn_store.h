#ifndef ZORN_STORE_H
#define ZORN_STORE_H

/* Durable generation store, journal and state checkpoints (DESIGN.md §7.8).
 * Runtime-internal. Every function runs on the cell thread unless noted.
 *
 *   src/sha256.c   SHA-256 digest
 *   src/zornstate.c  CRC-32 and the ZRSTATE1 checkpoint codec
 *   src/store.c    store directory, journal, publication, recovery and the
 *                  zorn-host extension (--store, --restore, --checkpoint-every) */

#include "zorn_host.h"
#include "zorn_json.h"
#include "zorn_mem.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* ---- Digests ---------------------------------------------------------------- */

/* SHA-256 (FIPS 180-4), portable C17, no external library. */
typedef struct zorn_sha256 {
    uint32_t h[8];
    uint64_t bytes;          /* message bytes absorbed so far */
    unsigned char block[64];
    size_t fill;             /* bytes buffered in block */
} zorn_sha256_t;

void zorn_sha256_init(zorn_sha256_t *s);
void zorn_sha256_update(zorn_sha256_t *s, const void *data, size_t len);
void zorn_sha256_final(zorn_sha256_t *s, unsigned char digest[32]);
/* Full lowercase hex of a digest, NUL-terminated (65 bytes). */
void zorn_sha256_hex(const unsigned char digest[32], char hex[65]);

/* CRC-32/ISO-HDLC (reflected polynomial 0xedb88320, initial and final XOR
 * 0xffffffff). Streaming: crc = zorn_crc32_update(0, a, n); crc = zorn_crc32_update(crc, b, m);
 * gives the CRC of a||b. zorn_crc32_update(0, "123456789", 9) == 0xcbf43926. */
uint32_t zorn_crc32_update(uint32_t crc, const void *data, size_t len);

/* ---- ZRSTATE1 checkpoint codec (DESIGN.md §7.8 "Checkpoint wire format") ---- */

#define ZORN_ZORNSTATE_MAGIC "ZRSTATE1"
#define ZORN_ZORNSTATE_MAGIC_LEN 8

/* The state anchor bound by the journal. Hashes are the full 64-character
 * lowercase hex strings; target is the manifest's target.triple. */
typedef struct zorn_zornstate_anchor {
    const char *target;
    uint64_t commit_id, gen, tick;
    const char *ir_hash;
    const char *state_type_hash;
} zorn_zornstate_anchor_t;

/* Static description of a codec failure. code is one of E_CHECKPOINT_INVALID
 * (malformed, checksum, anchor mismatch), E_CHECKPOINT_TARGET (other target),
 * E_OOM (quota or allocation), E_STATE_INVALID (the encoder found a state that
 * is not structurally valid) or E_IO (the reader or sink failed). offset is the
 * file offset of the problem when known, else 0. */
typedef struct zorn_zornstate_error {
    const char *code;
    const char *reason;
    uint64_t offset;
} zorn_zornstate_error_t;

/* Receives the encoding in order; false aborts the encoding (E_IO). */
typedef bool (*zorn_zornstate_sink_fn)(void *user, const void *bytes, size_t len);

/* Exact payload length m of the root value types[type] at state. False (with
 * E_STATE_INVALID) when the value is not structurally valid (for example a zero
 * generation below high or an invalid option tag). */
bool zorn_zornstate_payload_size(const zorn_type_desc_t *types, uint32_t type, const void *state,
                             uint64_t *size_out, zorn_zornstate_error_t *err);

/* Writes the complete file (magic, target, anchor, hashes, m, payload, CRC)
 * through sink. Never writes pointers, spare slots, free-slot tails, padding or
 * inactive payloads: equal values give identical bytes. *bytes_out (optional)
 * receives the file length. */
bool zorn_zornstate_encode(const zorn_type_desc_t *types, uint32_t type, const void *state,
                       const zorn_zornstate_anchor_t *anchor, zorn_zornstate_sink_fn sink, void *user,
                       uint64_t *bytes_out, zorn_zornstate_error_t *err);

/* Random-access input of known size (the journal-bound immutable file). */
typedef struct zorn_zornstate_reader {
    /* Reads exactly len bytes at offset; false on an I/O error or a short read. */
    bool (*read_at)(void *user, uint64_t offset, void *buf, size_t len);
    void *user;
    uint64_t size; /* total bytes */
} zorn_zornstate_reader_t;

typedef struct zorn_zornstate_decode_opts {
    size_t mem_limit; /* quota of the fresh domain; 0: unlimited */
    /* Test hook (NULL in production): consulted before each native allocation,
     * in encoding order: index 0 the root block, then two per arena with nonzero
     * capacity (slots, then gens) and one per nonempty byte buffer, string or sequence;
     * sequence elements are visited after the sequence allocation. Returning
     * false makes that allocation fail with E_OOM. */
    bool (*may_alloc)(void *user, uint32_t index, size_t bytes);
    void *user;
} zorn_zornstate_decode_opts_t;

/* Decodes a checkpoint in the order of DESIGN.md §7.8: (1) bounded reads,
 * exact payload length and EOF, streamed CRC; (2) magic, target (against
 * expect->target), every anchor field against expect, then the payload with the
 * trusted type table; (3) checked native sizes, quota before allocation,
 * zero-initialized aligned domain storage, free lists followed through
 * exactly the reusable slots. On success *state_out is the root block (size
 * and alignment of types[type]) in *domain_out, a fresh domain owned by the
 * caller. On failure nothing remains allocated and both outputs are
 * NULL. Cell code never runs here. */
bool zorn_zornstate_decode(const zorn_zornstate_reader_t *reader, const zorn_zornstate_anchor_t *expect,
                       const zorn_type_desc_t *types, uint32_t type,
                       const zorn_zornstate_decode_opts_t *opts, void **state_out,
                       zorn_domain_t **domain_out, zorn_zornstate_error_t *err);

/* Reader over a file descriptor (pread); size from fstat. False if fd is not a
 * regular file. The reader does not own fd. */
bool zorn_zornstate_fd_reader(int fd, zorn_zornstate_reader_t *out);

/* The target triple this host was built for ("x86_64-unknown-linux-gnu"), or
 * NULL on a target without a qualified profile. */
const char *zorn_zornstate_host_target(void);

/* ---- The store ------------------------------------------------------------- */

typedef struct zorn_store zorn_store_t;

#define ZORN_STORE_DEFAULT_KEEP 3 /* optional checkpoints retained */

/* Test-only failure injection (NULL in production). Called before each
 * durable I/O step with a static point name such as "journal.append",
 * "journal.sync", "checkpoint.rename", "head.dirsync", "store.mkdir.dirsync"
 * (the parent of each store directory created) or "store.subdir.dirsync" (the
 * store after creating artifacts/ or checkpoints/), "store.entry.dirsync" (the
 * store and its owned ancestors' parents, at an open before the root commit).
 * Return 0 to proceed,
 * ZORN_STORE_FAIL to make the step fail without effect, or ZORN_STORE_FAIL_AFTER to
 * perform the step and then report failure (an uncertain outcome for journal
 * writes). "journal.torn" receives ZORN_STORE_FAIL to write only part of the line. */
enum { ZORN_STORE_PROCEED = 0, ZORN_STORE_FAIL = 1, ZORN_STORE_FAIL_AFTER = 2 };
typedef int (*zorn_store_fault_fn)(void *user, const char *point);

typedef struct zorn_store_options {
    /* The cell's store directory itself (the one containing HEAD). NULL: the
     * default $XDG_STATE_HOME/zorn/cells/<cell_name>/ (or
     * ~/.local/state/zorn/cells/<cell_name>/), which needs the cell name. */
    const char *dir;
    /* --expect-cell NAME: the cell name the stored head must have (zorn
     * run <cell-name> --store). Checked against the head artifact's verified
     * descriptor under the lock, before any write (E_STORE_MISMATCH); without
     * dir it also names the default directory. Excludes a given cell .so. NULL:
     * unchecked. */
    const char *cell;
    bool restore;              /* --restore */
    uint64_t checkpoint_every; /* --checkpoint-every N ticks; 0: off */
    uint32_t keep;             /* optional checkpoints kept; 0: ZORN_STORE_DEFAULT_KEEP */
    /* Failure-injection hook installed before any directory is created (tests;
     * NULL in production). zorn_store_set_fault_hook can replace it later. */
    zorn_store_fault_fn fault_fn;
    void *fault_user;
} zorn_store_options_t;

/* Before zorn_host_create: resolves the directory (probing cfg->so_path in
 * cfg->gen_dir when the default directory needs the cell name), creates it
 * (0700), takes the lock (E_STORE_LOCKED), reads the journal (E_STORE_CORRUPT),
 * checks a given cell, the expected cell name and launch grants against the
 * active record (E_STORE_MISMATCH), only then repairs the journal tail and the
 * HEAD cache, and configures cfg: the stored artifact as
 * so_path, the stored grants, store_dir, the terminal store participant and
 * its observer. cfg->so_path may be NULL when the store is not empty. */
zorn_store_t *zorn_store_open(const zorn_store_options_t *opts, zorn_host_config_t *cfg,
                          zorn_host_error_t *err);
/* Installs a failure-injection hook (tests). */
void zorn_store_set_fault_hook(zorn_store_t *store, zorn_store_fault_fn fn, void *user);
/* After zorn_host_create: registers the checkpoint method and the journal-backed
 * history method, and publishes the start-up checkpoint when one is due. */
bool zorn_store_attach(zorn_store_t *store, zorn_host_t *host, zorn_host_error_t *err);
/* Writes the members of the start-up report ("store": {...}) into an open
 * JSON object (the host's ready line). */
bool zorn_store_report(const zorn_store_t *store, zorn_json_t *json);
/* The store directory in use (absolute). */
const char *zorn_store_dir(const zorn_store_t *store);
/* The commit id of the active commit; false before the root commit. */
bool zorn_store_head_commit(const zorn_store_t *store, uint64_t *commit_id);
/* Learns the cell name (malloc'ed) and ir_hash of a cell .so from a private
 * copy in gen_dir, as zorn_store_open does before creating a store. */
bool zorn_store_probe(const char *so_path, const char *gen_dir, char **name, char ir_hash[65],
                    zorn_host_error_t *err);
/* After zorn_host_destroy (or when creation failed): releases the lock and frees. */
void zorn_store_close(zorn_store_t *store);

/* The zorn-host extension (runtime/src/main.c). */
extern const zorn_host_ext_t zorn_ext_store;
/* The extension's store once its pre_create opened one, else NULL. */
zorn_store_t *zorn_store_ext_instance(void);
/* The directory given with --store DIR (or --store=DIR), else NULL. */
const char *zorn_store_ext_dir(void);

#endif
