# Durable checkpoint write/restore and journal replay (`bench/checkpoint/`)

Ticket tk-41ac12. Measures `runtime/src/zornstate.c` (the `ZRSTATE1` codec) and
`runtime/src/store.c` (the durable store, DESIGN.md §7.8) on Linux 1.0 state schemas:
serialization throughput, file size overhead, `fsync` cost, crash-recovery journal replay, and
cold restore latency with peak RSS. Every case checks that the reflected state digest after
restore equals the digest taken before checkpointing, on a tmpfs and on a real filesystem.

```sh
make -C runtime all                                   # libzorn_rt.a + qualification/services.o
cargo build --manifest-path compiler/Cargo.toml --release --locked -p zorn-cli --bin zorn
python3 -I bench/checkpoint/checkpoint_bench.py --quick          # 1 KiB and 1 MiB, table
python3 -I bench/checkpoint/checkpoint_bench.py --out run.json   # all sizes (needs ~0.5 GiB free per mount)
python3 -B -m unittest discover -s bench/checkpoint -p 'test_*.py'
```

Options: `--sizes 1KiB,1MiB,16MiB,100MiB`, `--schemas string,bytes,seq,payload_enum,arena`,
`--tmpfs-dir DIR` (default `$XDG_RUNTIME_DIR`, `/dev/shm` or `/tmp` when on tmpfs),
`--disk-dir DIR` (default `<repo>/build`; refused when on tmpfs/ramfs), `--reps K` (default 3),
`--checkpoints C` (store checkpoints per case, default 3), `--cpu N` (pin the harness and its
children to one CPU), `--zorn PATH`, `--json`, `--out FILE`. The report records the load
average before and after the run: on a shared host, pin to an idle CPU and check it.

The run fails on a build error, a failed checkpoint or restore, a directory on the wrong kind of
filesystem, or a digest mismatch; timings never fail it. Before each case the driver estimates
its peak memory (one harness process holds the live state or one decoded copy, never both, at
about 1.5x the state plus one page per domain block, see the finding below; a tmpfs case also
keeps its checkpoint files in memory). A case whose estimate exceeds 60% of `MemAvailable` is
not run: it is listed under `skipped` with the reason, and the report has `complete: false`.
`--ignore-memory` runs it anyway. At 100 MiB the `payload_enum` case needs about 10 GiB.

## Schemas

`checkpoint_bench.py` generates one cell per schema and size and compiles it with
`zorn build`; its `init` builds the state. The element count makes the `ZRSTATE1` payload
about the nominal size (1 KiB, 1 MiB, 16 MiB, 100 MiB).

| Schema | State (dominant part) | Exercises |
|---|---|---|
| `string` | `S { doc: Doc { title: String, text: Text { lang: String, body: String } } }`, body = a 68-byte chunk with 2-, 3- and 4-byte UTF-8 repeated | UTF-8 validation on decode |
| `bytes` | `S { blob: Blob { header: Bytes, data: Bytes } }`, xorshift data | raw byte copy |
| `seq` | `S { table: Table { rows: Seq<Row { id: u64, x: f64, y: i32, flag: bool }> } }` | per-element struct walk; 21 wire bytes vs. 24 native |
| `payload_enum` | `S { log: Log { events: Seq<Event>, last: Event } }`, `Event { Idle, Count(u64), Move(Pt), Label(String) }` round-robin | tag dispatch, owned payloads in a sequence |
| `arena` | `S { graph: Graph { nodes: Arena<Node { v, w: u64, next: Option<Handle<Node>>, alive: bool }> } }`, every 16th slot freed | slot generations and the free list |

## What one case measures

`checkpoint_bench.c` embeds the runtime the way `zorn-host` does (`zorn_store_open`,
`zorn_host_create`, `zorn_store_attach`), links the production compiler services
(`runtime/qualification/services.c`, the host's own `memcpy`/`memset`) and exports them to the
cell with the host's dynamic list. In a fresh directory on the mount:

1. **Create**: a new store; the root commit runs `init` and binds its result checkpoint.
2. **Digest before**: an independent reflective walk of the verified type table hashes every
   value (scalars, lengths, live contents, slot generations and free links; never pointers,
   capacities, padding or inactive payloads) with SHA-256. It shares no code with the codec.
   Up to 4 MiB of native state, the SHA-256 of the runtime's unpaged reflection JSON
   (`zorn_reflect_write`, the `state` method's encoding) is recorded too.
3. **Serialize**: `zorn_zornstate_encode` into a counting sink: encoder and CRC, no I/O.
4. **Durable write**, exactly as `checkpoint_file` in `store.c`: temporary file, encode through the
   store's unbuffered fd sink, `fsync`, close, `rename`, directory `fsync`. Each step is timed
   alone (`write`, `fsync`, `rename_dirsync`) and together (`durable_write`).
5. **Store checkpoints**: C requests of the host's `checkpoint` method: steps 3-4 plus the journal
   record append, journal `fsync` and retention.
6. **Crash**: the session is closed and the journal truncated to what was durable before shutdown
   began (as after `kill -9`, like `crash_session` in `runtime/tests/test_store.c`). The live
   state is gone from here on.
7. **Warm decode**: `zorn_zornstate_decode` of the benchmark's file from the page cache, in process,
   with the type table of a private load of the cell; the first result's digest must match.
8. **Torn tail and cache drop**: a torn, unterminated journal line is appended. The page cache of every store file and of the
   benchmark's checkpoint is dropped (`fdatasync` + `posix_fadvise(DONTNEED)`); the resident
   fraction is measured with `mincore` and reported.
9. **Cold restore** (`restore` child, a fresh process): `zorn_store_open` with `--restore` (journal
   load, torn-tail repair = **journal replay**), `zorn_host_create` (recovery: newest checkpoint on
   the commit chain, decode, validation), `zorn_store_attach`. Peak RSS is `VmHWM`, reset with
   `clear_refs` before the restore and read after it, plus `ru_maxrss`. Then the digest of the
   recovered state.
10. **Cold decode** (`decode` child, a fresh process): `zorn_zornstate_decode` of the benchmark's
   checkpoint file with the cache dropped: cold read throughput and its peak RSS, then the
   digest and `zorn_reflect_validate`.

Verification, all required for `digest_verified`:

- both children's walker digests equal the digest of step 2 (`restore_digest_match`,
  `decode_digest_match`);
- up to the JSON limit, both children's reflection JSON digests equal the one of step 2
  (`reflect_json_match`);
- the decode child re-encodes the restored state under the same anchor; its SHA-256 equals the
  SHA-256 of the checkpoint file (`reencode_match`): the round trip is bit-exact.

The case result is one JSON object; the driver adds `mount` (`fs_type`, `mount_point`, `mount_options`, `super_options`, `source`
from `/proc/self/mountinfo`) and a `summary`.

## Reading the numbers

| Field | Meaning |
|---|---|
| `serialize_mib_s` | file bytes / median encode time into a counting sink |
| `write_mib_s` | file bytes / median encode + `write(2)` time (no sync) |
| `fsync.median_ns` | the checkpoint file's `fsync` alone |
| `durable_write_mib_s` | file bytes / median time of the complete durable publication (step 4) |
| `store_checkpoint` | the host `checkpoint` method end to end (step 5) |
| `create.vm_hwm_after_kib`, `create.live_domain_blocks` | peak RSS after `init` built the live state, and its domain block count |
| `warm_read_mib_s`, `cold_read_mib_s` | file bytes / decode time, page cache hot / dropped |
| `restore.store_open_ns` | journal replay: read and validate every record, repair the torn tail |
| `restore.total_ns`, `cold_restore_mib_s` | cold restore latency of the store and its throughput over the checkpoint file |
| `restore.vm_hwm_after_kib` | peak RSS of the restoring process (`*_delta_kib` in the summary: above the pre-restore baseline) |
| `amplification_disk_vs_native` | allocated disk bytes (`st_blocks * 512`) / native live state bytes |
| `amplification_file_vs_native` | file length / native live state bytes |
| `file_overhead_vs_payload` | file length / encoded payload (the fixed 186-byte header and CRC) |

Native live bytes are the root block plus, for every buffer, its length times the element stride
and, for every arena, `high * (stride + 4)`; capacity slack is reported separately
(`native_alloc_bytes`). On tmpfs the page cache *is* the storage, so `fsync` is nearly free and a
"cold" read still hits memory (resident fraction 1.0): compare the two mounts to separate codec
cost from device cost. On a real filesystem `posix_fadvise(DONTNEED)` drops clean pages without
privileges; the reported resident fraction says whether it did. On btrfs with transparent
compression, `st_blocks` reports uncompressed extents, so the disk amplification there is an
upper bound.

## Finding: one mapping per domain block

`runtime/src/domain.c` gives every allocation its own anonymous `mmap`, so every block, however
small, occupies at least one page of RSS (plus the mapping's syscall on allocation). States made
of many small owned values pay this per value. The `payload_enum` schema, about 2.4 million
8-byte `Label(String)` payloads per 100 MiB of checkpoint, needs about 9.3 GiB peak RSS (about
4 KiB per string) to restore, and the restore took 7-9 s in one contended run against about 1 s
for the other schemas. The live state that `init` built pays the same: `create.vm_hwm_after_kib`
and `create.live_domain_blocks` show it (1 MiB of checkpoint: 23,304 blocks, about 94 MiB RSS,
live and restored alike), so this cost belongs to the allocator, not the codec. Schemas with few
large buffers (`string`, `bytes`, `seq`, `arena`) restore at about 1.0-1.3x the checkpoint
size. Adjacent anonymous mappings merge, so `vm.max_map_count` (recorded in the
report) is not reached on this host, but a state that interleaves mappings with other pages
could reach it.
