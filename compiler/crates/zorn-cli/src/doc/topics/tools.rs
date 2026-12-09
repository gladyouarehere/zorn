//! Guide topics: tools group.

use crate::doc::model::*;

pub const TOPICS: &[Topic] = &[Topic {
    id: "diagnostics",
    title: "Diagnostics, JSON output, exit codes and zorn doc",
    summary: "Every error has a stable code that `zorn explain` explains, `--json` reports it in one structured envelope, and `zorn doc` is the language guide.",
    aliases: &["diagnostic", "error", "errors", "warning", "warnings", "explain", "json", "fix", "fixes", "exit-code",
        "exit-codes", "help", "doc", "docs", "guide", "reference"],
    rules: &[
        "Human output goes to stderr: `error[CODE]: message`, `--> file:line:col`, the source line with `^` under the span, and a `= fix: ...` line per suggested edit. Warnings (`W_...`) do not fail a command.",
        "A diagnostic whose code has a guide topic adds `= doc: zorn doc <topic>`; in JSON it has `\"doc\": {\"topic\": \"<topic>\", \"command\": \"zorn doc <topic>\"}`. `zorn explain CODE` names the topic too.",
        "`zorn --json <command>` prints one object on stdout: `{\"ok\": true, \"command\", \"result\", \"diagnostics\"}` or `{\"ok\": false, \"command\", \"error\": {\"code\", \"message\", \"details\"}, \"diagnostics\"}`.",
        "A diagnostic has `code`, `severity`, `message`, `span` (`file`, 1-based `line`, `col`, `end_line`, `end_col`), `details` and, when the fix is unambiguous, `fixes` (`span`, `replacement`, `description`).",
        "Exit codes: 0 success; 1 compile or verification errors; 2 usage error; 3 not found, I/O or transport failure; 4 refused or rolled back, including a trap in a run-once program. A completed run-once program makes `zorn run` exit with its own status (JSON: `ok: true`, `result.exit_status`).",
        "`zorn explain CODE` gives the meaning, an example and the fix of any `E_`, `W_` or `TRAP_` code; `zorn explain --list` lists them.",
        "`zorn doc` prints the whole guide; `zorn doc WORD` a topic by id or alias, or a built-in (`zorn doc loop`, `zorn doc seq_push`); `zorn doc topics` the topic list; `zorn doc types [filter]`, `zorn doc functions [filter]` and `zorn doc examples [topic]` the inventories. All accept `--json`.",
    ],
    examples: &[],
    see: &["syntax", "traps", "program"],
    codes: &[],
}];
