//! `zorn`: the single tool through which an agent checks, builds, runs, inspects, reads,
//! patches and recovers living programs (DESIGN.md §8.3).

mod args;
mod commands;
mod launcher;
use zorn_cli::{client, navigation_index, navigation_resolver, navigation_workspace, output, package, pipeline, project_input, target};
mod runtime_codes;
mod store;

use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;

use zorn_syntax::diag::DiagCodeInfo;
use output::{Ctx, EXIT_USAGE, Failure, emit};
use serde_json::json;

macro_rules! codes {
    ($(($code:ident, $title:literal, $explanation:literal, $example:literal, $fix:literal)),+ $(,)?) => {
        /// The codes the CLI itself reports (besides the runtime codes of `runtime_codes`).
        pub const DIAG_CODES: &[DiagCodeInfo] = &[$(DiagCodeInfo { code: stringify!($code), title: $title,
            explanation: $explanation, example: $example, fix_hint: $fix }),+];
    };
}
codes![
    (E_CALL_ARG, "Invalid entry argument",
        "The entry name, argument count, or JSON value does not match the live signature.",
        "zorn call counter add '\"five\"'", "Use an entry of the live cell and pass one typed JSON value per non-state parameter."),
    (E_CALL_ARG_UNSUPPORTED, "Entry argument cannot be constructed from JSON",
        "Handles and arena slots cannot be reconstructed from their inspection representation.",
        "zorn call particles remove '{\"index\":0,\"gen\":1}'", "Read the handle or arena from live state inside exec."),
    (E_FMT_DIFF, "Not canonically formatted",
        "`zorn fmt --check` found that the file differs from its canonical formatting. Exit code 1; the file is unchanged.",
        "zorn fmt --check counter.zorn", "Run `zorn fmt --write <file.zorn>`."),
    (E_HOST_EXIT, "Host exited with a failure",
        "The `zorn-host` started by `zorn run` became ready and later exited with a non-zero status without a structured error (for example `--on-fault exit` or a signal). details.host_exit has the status; details.stderr the last lines of its log.",
        "zorn run counter.zorn --on-fault exit", "Read the host log, fix the fault, and start the cell again."),
    (E_INPUT_RESOURCE, "Project input exceeds a resource limit",
        "The local project exceeded an input representation, available resource, or operator quota. ZORN_PROJECT_INPUT_BYTES sets an optional decimal byte quota for checkout manifests and source members read by one command, including both project operands of diff and prepare.",
        "ZORN_PROJECT_INPUT_BYTES=1048576 zorn check app.zornproj",
        "Use details.kind and details.reason to identify the resource and adjust the invocation or input."),
    (E_LIBRARY_VERSION, "Library version does not satisfy a requirement",
        "A project's `requires` entry names a library that this program input does not list, that declares no `version`, or whose declared version is not compatible with the required one (DESIGN.md §10.6.9). details has the requiring manifest, the library name, the required and the found version, and the reason.",
        "zorn pack wc/wc.zornproj", "Install a version of the library with the same major and no older than the required one, or update the requirement."),
    (E_NATIVE_BINDING, "Invalid native Zorn binding",
        "A trusted binding module could not be lowered to a header-backed adapter. No adapter was loaded.",
        "callback(\"poll\", \"on_poll\", \"fn()->i32\");",
        "Supply the callback's failure result as its fourth argument. For a header error, check the header name, types and target C compiler diagnostics."),
    (E_PACKAGE, "Package cannot be used",
        "A package descriptor or its recorded inputs are invalid, or the recorded hashes do not match the program or bundle. details.reason is `schema`, `graph`, `input` or `hash`; a mismatched program or bundle hash also reports `field`, `expected` and `actual`.",
        "zorn build wc.zornpkg", "Package the project again with `zorn package`; changed inputs or artifacts are not the recorded package."),
];

fn main() -> ExitCode {
    // A panic is reported as E_INTERNAL in the envelope; its message goes to stderr only.
    panic::set_hook(Box::new(|info| eprintln!("zorn: internal error: {info}")));
    let argv: Vec<_> = std::env::args_os().skip(1).collect();
    let option_end = argv.iter().position(|a| a == "--").unwrap_or(argv.len());
    let json_flag = argv[..option_end].iter().any(|a| a == "--json");
    let mut ctx = Ctx::new(json_flag, None);
    ctx.operands = argv.get(option_end + 1..).unwrap_or_default().to_vec();
    let mut command_name = String::new();
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
        let global = args::global(argv, option_end)?;
        ctx.socket_dir = global.socket_dir;
        let Some(name) = global.command else {
            return Err(Failure::usage("missing command; `zorn help` lists them", "zorn [--json] <command> ..."));
        };
        command_name = name.clone();
        let Some(command) = commands::find(&name) else {
            return Err(Failure::new(EXIT_USAGE, "E_USAGE", format!("unknown command {name:?}; `zorn help` lists them"),
                json!({"commands": commands::COMMANDS.iter().map(|c| c.name).collect::<Vec<_>>()})));
        };
        let parsed = command.spec.parse(&global.rest)?;
        (command.run)(&mut ctx, &parsed)
    }));
    let outcome = outcome.unwrap_or_else(|payload| {
        let message = payload.downcast_ref::<&str>().map(|s| s.to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned()).unwrap_or_else(|| "panic".into());
        Err(Failure::internal(format!("internal error: {message}")))
    });
    ExitCode::from(emit(&ctx, &command_name, &outcome))
}
