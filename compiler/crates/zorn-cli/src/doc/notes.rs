//! Hand-written prose for the built-in functions, keyed by name: what a call does, its traps and
//! restrictions, and the guide topic that teaches it. Names, modes, parameter and result types
//! come from `zorn_check::builtins`, capabilities from `zorn_ir::EFFECT_BUILTINS`; a test keeps
//! this table and the checker's table aligned.

/// Prose for one built-in.
pub struct Note {
    pub name: &'static str,
    pub summary: &'static str,
    pub restrictions: &'static [&'static str],
    pub topic: &'static str,
}

const fn note(name: &'static str, summary: &'static str, restrictions: &'static [&'static str], topic: &'static str) -> Note {
    Note { name, summary, restrictions, topic }
}

const OOB_BYTES: &str = "`TRAP_INDEX_OOB` if `i >= bytes_len(in b)`.";
const OOB_STRING: &str = "`TRAP_INDEX_OOB` if `i >= string_len(in t)` or `i` is not the start of a code point.";
const ARGS_CAP: &str = "Needs capability `args`: a function that calls it declares `caps [args]` (`E_CAP_MISSING`).";

pub const NOTES: &[Note] = &[
    note("arena_new", "An empty arena; allocates nothing.",
        &["`T` comes from the expected type: `let mut a: Arena<Node> = arena_new();` (`E_TYPE_ANNOTATION_NEEDED`).",
          "The element type must be copyable (`E_ARENA_ELEM_NOT_COPY`)."], "arena"),
    note("arena_alloc", "Stores `v` in a free slot and returns its handle.", &["`TRAP_OOM` when the arena cannot grow."], "arena"),
    note("arena_free", "Frees the slot of `h`; `false` if the handle was already dead.",
        &["Every copy of `h` becomes stale; `a[h]` then traps with `TRAP_STALE_HANDLE`."], "arena"),
    note("arena_contains", "Whether `h` names a live slot of `a`.", &[], "arena"),
    note("arena_get", "A copy of the element of `h`, or `None` if the handle is dead.",
        &["Read or write the element in place with `a[h]` (`TRAP_STALE_HANDLE` if dead)."], "arena"),
    note("arena_len", "The number of occupied slots.", &[], "arena"),
    note("is_some", "Whether `o` holds a value.", &[], "option"),
    note("is_none", "Whether `o` is `None`.", &[], "option"),
    note("unwrap", "The value inside `o`.", &["`TRAP_UNWRAP_NONE` if `o` is `None`; prefer `match` or `unwrap_or`."], "option"),
    note("unwrap_or", "The value inside `o`, or `d` if `o` is `None`.", &[], "option"),
    note("wrapping_add", "`a + b` modulo 2^bits (two's complement); never traps.", &[], "operators"),
    note("wrapping_sub", "`a - b` modulo 2^bits (two's complement); never traps.", &[], "operators"),
    note("wrapping_mul", "`a * b` modulo 2^bits (two's complement); never traps.", &[], "operators"),
    note("swap", "Exchanges the values of two places of the same type, owned values included.",
        &["The two places must not overlap (`E_ALIAS_CONFLICT`)."], "ownership"),
    note("println", "Writes the text and one line feed to standard output.",
        &["Pass a string literal (`println(\"hi\")`) or borrow a `String` (`println(in t)`); there are no format strings, so build a `String` first.",
          "Needs capability `stdout`: a function that calls it declares `caps [stdout]` (`E_CAP_MISSING`)."], "io"),
    note("bytes_new", "An empty byte buffer; allocates nothing.", &[], "bytes"),
    note("bytes_push", "Appends one byte.", &["`TRAP_OOM` when the buffer cannot grow; the buffer is then unchanged."], "bytes"),
    note("bytes_len", "The number of bytes.", &[], "bytes"),
    note("bytes_get", "The byte at index `i`.", &[OOB_BYTES], "bytes"),
    note("bytes_set", "Replaces the byte at index `i`.", &[OOB_BYTES], "bytes"),
    note("bytes_clear", "Sets the length to 0 and keeps the capacity.", &[], "bytes"),
    note("seq_new", "An empty sequence; allocates nothing.",
        &["`T` comes from the expected type: `let mut s: Seq<i64> = seq_new();` (`E_TYPE_ANNOTATION_NEEDED`)."], "seq"),
    note("seq_push", "Appends `v`; an owned `v` is moved into the sequence.", &["`TRAP_OOM` when the sequence cannot grow."], "seq"),
    note("seq_len", "The number of elements.", &[], "seq"),
    note("seq_get", "A copy of element `i`.",
        &["Only for copyable elements (`E_PARTIAL_MOVE` otherwise); use an owned element in place as `s[i]`, e.g. `bytes_len(in s[i])`.",
          "`TRAP_INDEX_OOB` if `i >= seq_len(in s)`."], "seq"),
    note("seq_remove", "Removes element `i` and returns it; later elements shift left.",
        &["`TRAP_INDEX_OOB` if `i >= seq_len(in s)`."], "seq"),
    note("arg_count", "The number of program arguments; the program path is not one of them.", &[ARGS_CAP], "io"),
    note("arg", "A new buffer with the bytes of program argument `i` (0 is the first argument after `--`).",
        &["`TRAP_INDEX_OOB` if `i >= arg_count()`.", ARGS_CAP], "io"),
    note("exit", "Ends the run-once program with exit status `code`.",
        &["Only in the main block, the top-level statements (`E_EXIT_OUTSIDE_MAIN`)."], "program"),
    note("string_new", "An empty `String`; allocates nothing.", &[], "string"),
    note("string_from", "A `String` holding a copy of a literal: `string_from(\"text\")`.", &[], "string"),
    note("string_len", "The length in bytes of the UTF-8 encoding.", &[], "string"),
    note("string_char_count", "The number of code points.", &[], "string"),
    note("string_byte", "The byte at byte offset `i`.", &["`TRAP_INDEX_OOB` if `i >= string_len(in t)`."], "string"),
    note("string_char_at", "The code point that starts at byte offset `i`, as a `u32`.", &[OOB_STRING], "string"),
    note("string_next", "The byte offset of the code point after the one starting at `i`.", &[OOB_STRING], "string"),
    note("string_push_str", "Appends a literal.", &[], "string"),
    note("string_append", "Appends a copy of `u`.", &["`t` and `u` must be different places (`E_ALIAS_CONFLICT`)."], "string"),
    note("string_push_char", "Appends the UTF-8 encoding of code point `c`.",
        &["`TRAP_CAST_RANGE` if `c` is a surrogate (`0xD800`-`0xDFFF`) or above `0x10FFFF`."], "string"),
    note("string_slice", "A copy of the bytes `[start, end)`.",
        &["`TRAP_INDEX_OOB` unless `start <= end <= string_len(in t)` and both offsets start a code point."], "string"),
    note("string_find", "The first byte offset `>= from` at which `p` occurs, or `None`.", &[], "string"),
    note("string_eq", "Whether `a` and `b` hold the same bytes.", &[], "string"),
    note("string_cmp", "`-1`, `0` or `1` in byte order, which is code point order; a proper prefix sorts first.", &[], "string"),
    note("string_clear", "Sets the length to 0 and keeps the capacity.", &[], "string"),
    note("string_push_utf8", "Appends `b` and returns `true` if it is valid UTF-8; otherwise returns `false` and leaves `t` unchanged.", &[], "string"),
    note("string_push_utf8_lossy", "Appends `b`, replacing each invalid sequence with U+FFFD; returns the number of replacements.", &[], "string"),
    note("string_to_bytes", "A `Bytes` copy of the UTF-8 encoding.", &[], "string"),
];

/// The note for a built-in.
pub fn note_for(name: &str) -> Option<&'static Note> {
    NOTES.iter().find(|n| n.name == name)
}
