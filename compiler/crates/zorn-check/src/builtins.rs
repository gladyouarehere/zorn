//! The built-in functions the checker types specially (DESIGN.md §4.7, §10.6.18): their names,
//! the call-site mode of each parameter, and their documented signatures.
use zorn_syntax::Mode::{self, In, InOut, Value};

/// One accepted call form of a built-in.
pub struct Form {
    /// Call-site mode of each parameter, as the checker enforces it.
    pub modes: &'static [Mode],
    /// Documented parameter (name, type) pairs, one per mode. Types use concrete spellings
    /// (`usize`, `u8`, `str`, `Bytes`, `String`, `bool`, `u32`, `i32`) or the placeholders
    /// `T` (element/payload type, inferred from an argument or the expected type) and `I`
    /// (one integer type shared by both operands and the result), inside constructors such as
    /// `Arena<T>`, `Handle<T>`, `Option<T>`, `Seq<T>`.
    pub params: &'static [(&'static str, &'static str)],
    /// Documented result type, `void` for none.
    pub result: &'static str,
}

/// A built-in function name and its accepted call forms; the first form is the default.
pub struct Builtin {
    pub name: &'static str,
    pub forms: &'static [Form],
}

const fn one(modes: &'static [Mode], params: &'static [(&'static str, &'static str)], result: &'static str) -> Form {
    Form { modes, params, result }
}

/// Every built-in, in the order of the former BUILTINS list.
pub const BUILTINS: &[Builtin] = &[
    Builtin { name: "arena_new", forms: &[one(&[], &[], "Arena<T>")] },
    Builtin { name: "arena_alloc", forms: &[one(&[InOut, Value], &[("a", "Arena<T>"), ("v", "T")], "Handle<T>")] },
    Builtin { name: "arena_free", forms: &[one(&[InOut, Value], &[("a", "Arena<T>"), ("h", "Handle<T>")], "bool")] },
    Builtin { name: "arena_contains", forms: &[one(&[In, Value], &[("a", "Arena<T>"), ("h", "Handle<T>")], "bool")] },
    Builtin { name: "arena_get", forms: &[one(&[In, Value], &[("a", "Arena<T>"), ("h", "Handle<T>")], "Option<T>")] },
    Builtin { name: "arena_len", forms: &[one(&[In], &[("a", "Arena<T>")], "usize")] },
    Builtin { name: "is_some", forms: &[one(&[Value], &[("o", "Option<T>")], "bool")] },
    Builtin { name: "is_none", forms: &[one(&[Value], &[("o", "Option<T>")], "bool")] },
    Builtin { name: "unwrap", forms: &[one(&[Value], &[("o", "Option<T>")], "T")] },
    Builtin { name: "unwrap_or", forms: &[one(&[Value, Value], &[("o", "Option<T>"), ("d", "T")], "T")] },
    Builtin { name: "wrapping_add", forms: &[one(&[Value, Value], &[("a", "I"), ("b", "I")], "I")] },
    Builtin { name: "wrapping_sub", forms: &[one(&[Value, Value], &[("a", "I"), ("b", "I")], "I")] },
    Builtin { name: "wrapping_mul", forms: &[one(&[Value, Value], &[("a", "I"), ("b", "I")], "I")] },
    Builtin { name: "swap", forms: &[one(&[InOut, InOut], &[("p", "T"), ("q", "T")], "void")] },
    Builtin { name: "println", forms: &[one(&[Value], &[("s", "str")], "void"), one(&[In], &[("t", "String")], "void")] },
    Builtin { name: "bytes_new", forms: &[one(&[], &[], "Bytes")] },
    Builtin { name: "bytes_push", forms: &[one(&[InOut, Value], &[("b", "Bytes"), ("v", "u8")], "void")] },
    Builtin { name: "bytes_len", forms: &[one(&[In], &[("b", "Bytes")], "usize")] },
    Builtin { name: "bytes_get", forms: &[one(&[In, Value], &[("b", "Bytes"), ("i", "usize")], "u8")] },
    Builtin {
        name: "bytes_set",
        forms: &[one(&[InOut, Value, Value], &[("b", "Bytes"), ("i", "usize"), ("v", "u8")], "void")],
    },
    Builtin { name: "bytes_clear", forms: &[one(&[InOut], &[("b", "Bytes")], "void")] },
    Builtin { name: "seq_new", forms: &[one(&[], &[], "Seq<T>")] },
    Builtin { name: "seq_push", forms: &[one(&[InOut, Value], &[("s", "Seq<T>"), ("v", "T")], "void")] },
    Builtin { name: "seq_len", forms: &[one(&[In], &[("s", "Seq<T>")], "usize")] },
    Builtin { name: "seq_get", forms: &[one(&[In, Value], &[("s", "Seq<T>"), ("i", "usize")], "T")] },
    Builtin { name: "seq_remove", forms: &[one(&[InOut, Value], &[("s", "Seq<T>"), ("i", "usize")], "T")] },
    Builtin { name: "arg_count", forms: &[one(&[], &[], "usize")] },
    Builtin { name: "arg", forms: &[one(&[Value], &[("i", "usize")], "Bytes")] },
    Builtin { name: "exit", forms: &[one(&[Value], &[("code", "u8")], "void")] },
    Builtin { name: "string_new", forms: &[one(&[], &[], "String")] },
    Builtin { name: "string_from", forms: &[one(&[Value], &[("s", "str")], "String")] },
    Builtin { name: "string_len", forms: &[one(&[In], &[("t", "String")], "usize")] },
    Builtin { name: "string_char_count", forms: &[one(&[In], &[("t", "String")], "usize")] },
    Builtin { name: "string_byte", forms: &[one(&[In, Value], &[("t", "String"), ("i", "usize")], "u8")] },
    Builtin { name: "string_char_at", forms: &[one(&[In, Value], &[("t", "String"), ("i", "usize")], "u32")] },
    Builtin { name: "string_next", forms: &[one(&[In, Value], &[("t", "String"), ("i", "usize")], "usize")] },
    Builtin { name: "string_push_str", forms: &[one(&[InOut, Value], &[("t", "String"), ("s", "str")], "void")] },
    Builtin { name: "string_append", forms: &[one(&[InOut, In], &[("t", "String"), ("u", "String")], "void")] },
    Builtin { name: "string_push_char", forms: &[one(&[InOut, Value], &[("t", "String"), ("c", "u32")], "void")] },
    Builtin {
        name: "string_slice",
        forms: &[one(&[In, Value, Value], &[("t", "String"), ("start", "usize"), ("end", "usize")], "String")],
    },
    Builtin {
        name: "string_find",
        forms: &[one(&[In, In, Value], &[("t", "String"), ("p", "String"), ("from", "usize")], "Option<usize>")],
    },
    Builtin { name: "string_eq", forms: &[one(&[In, In], &[("a", "String"), ("b", "String")], "bool")] },
    Builtin { name: "string_cmp", forms: &[one(&[In, In], &[("a", "String"), ("b", "String")], "i32")] },
    Builtin { name: "string_clear", forms: &[one(&[InOut], &[("t", "String")], "void")] },
    Builtin { name: "string_push_utf8", forms: &[one(&[InOut, In], &[("t", "String"), ("b", "Bytes")], "bool")] },
    Builtin {
        name: "string_push_utf8_lossy",
        forms: &[one(&[InOut, In], &[("t", "String"), ("b", "Bytes")], "usize")],
    },
    Builtin { name: "string_to_bytes", forms: &[one(&[In], &[("t", "String")], "Bytes")] },
];

/// The built-in called `name`, if any.
pub fn lookup(name: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|b| b.name == name)
}
