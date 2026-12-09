//! Guide topics: core statements and expressions.

use crate::doc::model::*;

pub const TOPICS: &[Topic] = &[
    Topic {
        id: "let",
        title: "Variables: let and let mut",
        summary: "Every local is a binding initialized where it is declared: `let` is immutable, `let mut` is mutable.",
        aliases: &["variable", "variables", "var", "mut", "mutable", "immutable", "const", "constant", "local", "locals",
            "declaration", "declare", "assign", "assignment", "shadowing", "shadow", "global", "globals"],
        rules: &[
            "Four forms: `let x = 1;` (immutable, type inferred), `let x: i32 = 1;` (immutable, explicit type), `let mut x = 1;` and `let mut x: i32 = 1;` (mutable). An initializer is always required (`E_PARSE_LET_NEEDS_INIT`).",
            "An unsuffixed literal takes the type its context expects; with no expectation it is `i64` or `f64`, so `let x = 1;` is an `i64`.",
            "Assignment `x = e;` and compound assignment `x += e;` (also `-= *= /= %= &= |= ^= <<= >>=`) need a `let mut` binding or an `inout` or `move` parameter; anything else is `E_MUTATE_IN`. There is no `x++` (`E_PARSE_NO_INCREMENT`).",
            "A name cannot be bound again while a binding of it is in scope (no shadowing, `E_SHADOW`); sibling blocks may reuse a name.",
            "`None`, `arena_new()` and `seq_new()` need an expected type, so annotate the binding: `let mut xs: Seq<i64> = seq_new();` (`E_TYPE_ANNOTATION_NEEDED`).",
            "There are no global variables; a value that must outlive one call belongs in a cell's state (`zorn doc cell`).",
        ],
        examples: &[Example {
            id: "let-forms",
            kind: Kind::Program,
            title: "The four declaration forms, assignment and compound assignment",
            files: &[File { name: "main.zorn", role: Role::Program, text: include_str!("../examples/let-forms/main.zorn") }],
            entry: "main.zorn",
            expect: Expect::Output { stdout: "ok\n", status: 0 },
            stdlib: &[],
            also: &[],
        }],
        see: &["scalars", "operators", "ownership", "cell"],
        codes: &["E_SHADOW", "E_PARSE_LET_NEEDS_INIT", "E_TYPE_ANNOTATION_NEEDED"],
    },
];
