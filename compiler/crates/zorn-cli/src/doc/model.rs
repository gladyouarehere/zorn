//! The hand-written part of the `zorn doc` catalog: guide topics and their checked examples.
//!
//! Rules and examples are authored here; API facts (built-ins, platform imports, stdlib
//! declarations, types) are derived from compiler definitions in `api` and `types`. Every
//! example is a complete input that `tests/doc.rs` checks, runs or patches with the shipped
//! compiler according to its [`Expect`].

/// What one file of an example is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// A complete run-once program (top-level statements) or a member of one.
    Program,
    /// A cell program (state, `init`, `step`) or a member of one.
    Cell,
    /// A live patch against a running cell.
    Patch,
    /// A trusted native binding source (`native.sources` of a `.zornproj`).
    Binding,
    /// A `.zornproj` project manifest.
    Manifest,
    /// A member of a named library project.
    Library,
}

impl Role {
    pub fn id(self) -> &'static str {
        match self {
            Role::Program => "program",
            Role::Cell => "cell",
            Role::Patch => "patch",
            Role::Binding => "binding",
            Role::Manifest => "manifest",
            Role::Library => "library",
        }
    }

    /// The label shown next to the file.
    pub fn label(self) -> &'static str {
        match self {
            Role::Program => "ordinary program",
            Role::Cell => "cell",
            Role::Patch => "patch",
            Role::Binding => "trusted binding",
            Role::Manifest => "project manifest",
            Role::Library => "library",
        }
    }
}

/// One file of an example, written into the example's directory under `name`.
#[derive(Debug)]
pub struct File {
    pub name: &'static str,
    pub role: Role,
    pub text: &'static str,
}

/// The kind of an example as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An ordinary verified program (run-once or project), no native code.
    Program,
    /// A live cell.
    Cell,
    /// A patch applied to the running cell of another example.
    Patch,
    /// A project with trusted native binding sources; needs `--allow-native`.
    Binding,
}

impl Kind {
    pub fn id(self) -> &'static str {
        match self {
            Kind::Program => "program",
            Kind::Cell => "cell",
            Kind::Patch => "patch",
            Kind::Binding => "binding",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Program => "ordinary program",
            Kind::Cell => "cell",
            Kind::Patch => "patch",
            Kind::Binding => "trusted binding",
        }
    }
}

/// How an example is verified. The displayed commands are derived from it.
#[derive(Debug)]
pub enum Expect {
    /// `zorn check <entry>` succeeds.
    Check,
    /// `zorn run <entry>` (with `--allow-native` for a binding) prints exactly `stdout` and
    /// exits with `status`.
    Output { stdout: &'static str, status: u8 },
    /// An intentionally invalid contrast: `zorn check <entry>` fails and its first error has
    /// this code.
    Diagnostic(&'static str),
    /// A cell: started paused, after `ticks` steps `zorn state <cell> --path <path>` returns
    /// the JSON `value`.
    State { cell: &'static str, ticks: u64, path: &'static str, value: &'static str },
    /// A patch for the running cell of example `base` (an example with [`Expect::State`], native
    /// or not): after `ticks` steps the state at `path`
    /// is `before`; `zorn verify` and `zorn patch` (one probation step) succeed; after `ticks`
    /// more steps it is `after`.
    Patch { base: &'static str, cell: &'static str, ticks: u64, path: &'static str, before: &'static str, after: &'static str },
}

/// A complete, checked example.
#[derive(Debug)]
pub struct Example {
    /// Stable identifier, unique across the catalog.
    pub id: &'static str,
    pub kind: Kind,
    pub title: &'static str,
    /// The files, written into one directory.
    pub files: &'static [File],
    /// The file passed to `zorn`: a `.zorn` program, a `.zornproj` or a patch file.
    pub entry: &'static str,
    pub expect: Expect,
    /// Directories of the installed standard library (`<prefix>/share/zorn/stdlib/<dir>`) the
    /// example copies next to its files before running, e.g. `["textmap"]`; its manifest then
    /// lists `"libraries":["textmap/counts.zornproj"]`.
    pub stdlib: &'static [&'static str],
    /// Further topics that list this example (it is shown once, under its own topic).
    pub also: &'static [&'static str],
}

/// A guide topic: the rule, the smallest useful examples and cross-references.
#[derive(Debug)]
pub struct Topic {
    /// Stable identifier, also the primary lookup word (`zorn doc <id>`).
    pub id: &'static str,
    pub title: &'static str,
    /// One sentence.
    pub summary: &'static str,
    /// Other lookup words, including common terms that are not Zorn keywords.
    pub aliases: &'static [&'static str],
    /// The rules, one statement each.
    pub rules: &'static [&'static str],
    pub examples: &'static [Example],
    /// Related topic ids.
    pub see: &'static [&'static str],
    /// Diagnostic codes whose explanation and reports point to this topic.
    pub codes: &'static [&'static str],
}
