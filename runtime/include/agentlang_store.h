#ifndef AGENTLANG_STORE_H
#define AGENTLANG_STORE_H

/* Durable generation store, journal and state checkpoints (DESIGN.md §7.8).
 * Runtime-internal. Every function runs on the cell thread unless noted.
 *
 *   src/alstate.c  digests (SHA-256, CRC-32) and the ALSTATE1 checkpoint codec
 *   src/store.c    store directory, journal, publication, recovery and the
 *                  agentlang-host extension (--store, --restore, --checkpoint-every) */

#include "agentlang_host.h"
#include "agentlang_json.h"
#include "agentlang_mem.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* ---- Digests ---------------------------------------------------------------- */

/* SHA-256 (FIPS 180-4), portable C17, no external library. */
typedef struct al_sha256 {
    uint32_t h[8];
    uint64_t bytes;          /* message bytes absorbed so far */
    unsigned char block[64];
    size_t fill;             /* bytes buffered in block */
} al_sha256_t;

void al_sha256_init(al_sha256_t *s);
void al_sha256_update(al_sha256_t *s, const void *data, size_t len);
void al_sha256_final(al_sha256_t *s, unsigned char digest[32]);
/* Full lowercase hex of a digest, NUL-terminated (65 bytes). */
void al_sha256_hex(const unsigned char digest[32], char hex[65]);

/* CRC-32/ISO-HDLC (reflected polynomial 0xedb88320, initial and final XOR
 * 0xffffffff). Streaming: crc = al_crc32_update(0, a, n); crc = al_crc32_update(crc, b, m);
 * gives the CRC of a||b. al_crc32_update(0, "123456789", 9) == 0xcbf43926. */
uint32_t al_crc32_update(uint32_t crc, const void *data, size_t len);

/* ---- ALSTATE1 checkpoint codec (DESIGN.md §7.8 "Checkpoint wire format") ---- */

#define AL_ALSTATE_MAGIC "ALSTATE1"
#define AL_ALSTATE_MAGIC_LEN 8

/* The state anchor bound by the journal. Hashes are the full 64-character
 * lowercase hex strings; target is the manifest's target.triple. */
typedef struct al_alstate_anchor {
    const char *target;
    uint64_t commit_id, gen, tick;
    const char *ir_hash;
    const char *state_type_hash;
} al_alstate_anchor_t;

/* Static description of a codec failure. code is one of E_CHECKPOINT_INVALID
 * (malformed, checksum, anchor mismatch), E_CHECKPOINT_TARGET (other target),
 * E_OOM (quota or allocation), E_STATE_INVALID (the encoder found a state that
 * is not structurally valid) or E_IO (the reader or sink failed). offset is the
 * file offset of the problem when known, else 0. */
typedef struct al_alstate_error {
    const char *code;
    const char *reason;
    uint64_t offset;
} al_alstate_error_t;

/* Receives the encoding in order; false aborts the encoding (E_IO). */
typedef bool (*al_alstate_sink_fn)(void *user, const void *bytes, size_t len);

/* Exact payload length m of the root value types[type] at state. False (with
 * E_STATE_INVALID) when the value is not structurally valid (for example a zero
 * generation below high or an invalid option tag). */
bool al_alstate_payload_size(const al_type_desc_t *types, uint32_t type, const void *state,
                             uint64_t *size_out, al_alstate_error_t *err);

/* Writes the complete file (magic, target, anchor, hashes, m, payload, CRC)
 * through sink. Never writes pointers, spare slots, free-slot tails, padding or
 * inactive payloads: equal values give identical bytes. *bytes_out (optional)
 * receives the file length. */
bool al_alstate_encode(const al_type_desc_t *types, uint32_t type, const void *state,
                       const al_alstate_anchor_t *anchor, al_alstate_sink_fn sink, void *user,
                       uint64_t *bytes_out, al_alstate_error_t *err);

/* Random-access input of known size (the journal-bound immutable file). */
typedef struct al_alstate_reader {
    /* Reads exactly len bytes at offset; false on an I/O error or a short read. */
    bool (*read_at)(void *user, uint64_t offset, void *buf, size_t len);
    void *user;
    uint64_t size; /* total bytes */
} al_alstate_reader_t;

typedef struct al_alstate_decode_opts {
    size_t mem_limit; /* quota of the fresh domain; 0: unlimited */
    /* Test hook (NULL in production): consulted before each native allocation,
     * in encoding order: index 0 the root block, then two per arena with nonzero
     * capacity (slots, then gens) and one per nonempty byte buffer, string or sequence;
     * sequence elements are visited after the sequence allocation. Returning
     * false makes that allocation fail with E_OOM. */
    bool (*may_alloc)(void *user, uint32_t index, size_t bytes);
    void *user;
} al_alstate_decode_opts_t;

/* Decodes a checkpoint in the order of DESIGN.md §7.8: (1) bounded reads,
 * exact payload length and EOF, streamed CRC; (2) magic, target (against
 * expect->target), every anchor field against expect, then the payload with the
 * trusted type table; (3) checked native sizes, quota before allocation,
 * zero-initialized aligned domain storage, free lists followed through
 * exactly the reusable slots. On success *state_out is the root block (size
 * and alignment of types[type]) in *domain_out, a fresh domain owned by the
 * caller. On failure nothing remains allocated and both outputs are
 * NULL. Cell code never runs here. */
bool al_alstate_decode(const al_alstate_reader_t *reader, const al_alstate_anchor_t *expect,
                       const al_type_desc_t *types, uint32_t type,
                       const al_alstate_decode_opts_t *opts, void **state_out,
                       al_domain_t **domain_out, al_alstate_error_t *err);

/* Reader over a file descriptor (pread); size from fstat. False if fd is not a
 * regular file. The reader does not own fd. */
bool al_alstate_fd_reader(int fd, al_alstate_reader_t *out);

/* The target triple this host was built for ("x86_64-unknown-linux-gnu"), or
 * NULL on a target without a qualified profile. */
const char *al_alstate_host_target(void);

/* ---- The store ------------------------------------------------------------- */

typedef struct al_store al_store_t;

#define AL_STORE_DEFAULT_KEEP 3 /* optional checkpoints retained */

/* Test-only failure injection (NULL in production). Called before each
 * durable I/O step with a static point name such as "journal.append",
 * "journal.sync", "checkpoint.rename", "head.dirsync", "store.mkdir.dirsync"
 * (the parent of each store directory created) or "store.subdir.dirsync" (the
 * store after creating artifacts/ or checkpoints/), "store.entry.dirsync" (the
 * store and its owned ancestors' parents, at an open before the root commit).
 * Return 0 to proceed,
 * AL_STORE_FAIL to make the step fail without effect, or AL_STORE_FAIL_AFTER to
 * perform the step and then report failure (an uncertain outcome for journal
 * writes). "journal.torn" receives AL_STORE_FAIL to write only part of the line. */
enum { AL_STORE_PROCEED = 0, AL_STORE_FAIL = 1, AL_STORE_FAIL_AFTER = 2 };
typedef int (*al_store_fault_fn)(void *user, const char *point);

typedef struct al_store_options {
    /* The cell's store directory itself (the one containing HEAD). NULL: the
     * default $XDG_STATE_HOME/agentlang/cells/<cell_name>/ (or
     * ~/.local/state/agentlang/cells/<cell_name>/), which needs the cell name. */
    const char *dir;
    /* --expect-cell NAME: the cell name the stored head must have (agentlang
     * run <cell-name> --store). Checked against the head artifact's verified
     * descriptor under the lock, before any write (E_STORE_MISMATCH); without
     * dir it also names the default directory. Excludes a given cell .so. NULL:
     * unchecked. */
    const char *cell;
    bool restore;              /* --restore */
    uint64_t checkpoint_every; /* --checkpoint-every N ticks; 0: off */
    uint32_t keep;             /* optional checkpoints kept; 0: AL_STORE_DEFAULT_KEEP */
    /* Failure-injection hook installed before any directory is created (tests;
     * NULL in production). al_store_set_fault_hook can replace it later. */
    al_store_fault_fn fault_fn;
    void *fault_user;
} al_store_options_t;

/* Before al_host_create: resolves the directory (probing cfg->so_path in
 * cfg->gen_dir when the default directory needs the cell name), creates it
 * (0700), takes the lock (E_STORE_LOCKED), reads the journal (E_STORE_CORRUPT),
 * checks a given cell, the expected cell name and launch grants against the
 * active record (E_STORE_MISMATCH), only then repairs the journal tail and the
 * HEAD cache, and configures cfg: the stored artifact as
 * so_path, the stored grants, store_dir, the terminal store participant and
 * its observer. cfg->so_path may be NULL when the store is not empty. */
al_store_t *al_store_open(const al_store_options_t *opts, al_host_config_t *cfg,
                          al_host_error_t *err);
/* Installs a failure-injection hook (tests). */
void al_store_set_fault_hook(al_store_t *store, al_store_fault_fn fn, void *user);
/* After al_host_create: registers the checkpoint method and the journal-backed
 * history method, and publishes the start-up checkpoint when one is due. */
bool al_store_attach(al_store_t *store, al_host_t *host, al_host_error_t *err);
/* Writes the members of the start-up report ("store": {...}) into an open
 * JSON object (the host's ready line). */
bool al_store_report(const al_store_t *store, al_json_t *json);
/* The store directory in use (absolute). */
const char *al_store_dir(const al_store_t *store);
/* The commit id of the active commit; false before the root commit. */
bool al_store_head_commit(const al_store_t *store, uint64_t *commit_id);
/* Learns the cell name (malloc'ed) and ir_hash of a cell .so from a private
 * copy in gen_dir, as al_store_open does before creating a store. */
bool al_store_probe(const char *so_path, const char *gen_dir, char **name, char ir_hash[65],
                    al_host_error_t *err);
/* After al_host_destroy (or when creation failed): releases the lock and frees. */
void al_store_close(al_store_t *store);

/* The agentlang-host extension (runtime/src/main.c). */
extern const al_host_ext_t al_ext_store;
/* The extension's store once its pre_create opened one, else NULL. */
al_store_t *al_store_ext_instance(void);
/* The directory given with --store DIR (or --store=DIR), else NULL. */
const char *al_store_ext_dir(void);

#endif
