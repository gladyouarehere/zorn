//! Pages of `zorn doc`: the same catalog rendered as JSON (`--json`) and as plain Markdown-style
//! text, without colors, paging or terminal queries.

use serde_json::{Value, json};

use super::{Example, Expect, File, Topic, api, examples, notes, topics, types};

/// A rendered answer.
pub struct Page {
    pub json: Value,
    pub human: String,
}

fn fence(name: &str) -> &'static str {
    match name.rsplit('.').next() {
        Some("zorn") => "zorn",
        Some("zornproj" | "json") => "json",
        Some("c" | "h") => "c",
        _ => "text",
    }
}

/// The command that copies a standard library directory from the installed toolchain.
pub fn stdlib_copy(dir: &str) -> String {
    format!("cp -r \"$(dirname \"$(command -v zorn)\")/../share/zorn/stdlib/{dir}\" .")
}

fn native(e: &Example) -> &'static str {
    if e.files.iter().any(|f| f.role == super::Role::Binding) { " --allow-native" } else { "" }
}

fn base_of(e: &Example) -> Option<&'static Example> {
    let Expect::Patch { base, .. } = e.expect else { return None };
    examples().map(|(_, b)| b).find(|b| b.id == base)
}

/// What `zorn state CELL --path P` prints: the value's type and type hash, then the value.
fn state_shown(value: &str) -> String { format!("<type> #<type-hash>\n{value}\n") }

/// The commands that reproduce an example, each with the output it must show (if any).
pub fn commands(e: &Example) -> Vec<(String, Option<String>)> {
    let mut out: Vec<(String, Option<String>)> = e.stdlib.iter().map(|d| (stdlib_copy(d), None)).collect();
    match &e.expect {
        Expect::Output { stdout, status } => {
            let mut shown = stdout.to_string();
            if *status != 0 { shown.push_str(&format!("(exit status {status})\n")); }
            out.push((format!("zorn run {}{}", e.entry, native(e)), Some(shown)));
        }
        Expect::Check => out.push((format!("zorn check {}", e.entry), Some("ok\n".into()))),
        Expect::Diagnostic(code) => out.push((format!("zorn check {}", e.entry), Some(format!("error[{code}]: ... (exit status 1)\n")))),
        Expect::State { cell, ticks, path, value } => {
            out.push((format!("zorn run {} --detach --paused{}", e.entry, native(e)), None));
            out.push((format!("zorn tick {cell} {ticks}"), None));
            out.push((format!("zorn state {cell} --path {path}"), Some(state_shown(value))));
            out.push((format!("zorn stop {cell}"), None));
        }
        Expect::Patch { base, cell, ticks, path, before, after } => {
            let (entry, flag) = base_of(e).map_or((base.to_string(), ""), |b| (b.entry.to_string(), native(b)));
            out.push((format!("zorn run {entry} --detach --paused{flag}"), None));
            out.push((format!("zorn tick {cell} {ticks}"), None));
            out.push((format!("zorn state {cell} --path {path}"), Some(state_shown(before))));
            out.push((format!("zorn verify {cell} {}", e.entry), None));
            out.push((format!("zorn patch {cell} {} --probation-ticks 1", e.entry), None));
            out.push((format!("zorn tick {cell} {ticks}"), None));
            out.push((format!("zorn state {cell} --path {path}"), Some(state_shown(after))));
            out.push((format!("zorn stop {cell}"), None));
        }
    }
    out
}

fn parsed(text: &str) -> Value { serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.into())) }

fn expect_json(e: &Example) -> Value {
    match &e.expect {
        Expect::Output { stdout, status } => json!({"type": "output", "stdout": stdout, "status": status}),
        Expect::Check => json!({"type": "check"}),
        Expect::Diagnostic(code) => json!({"type": "diagnostic", "code": code}),
        Expect::State { cell, ticks, path, value } => json!({"type": "state", "cell": cell, "ticks": ticks, "path": path, "value": parsed(value)}),
        Expect::Patch { base, cell, ticks, path, before, after } => json!({"type": "patch", "base": base, "cell": cell, "ticks": ticks,
            "path": path, "before": parsed(before), "after": parsed(after)}),
    }
}

fn file_json(f: &File) -> Value { json!({"name": f.name, "role": f.role.id(), "label": f.role.label(), "text": f.text}) }

pub fn example_json(t: &Topic, e: &Example) -> Value {
    json!({
        "id": e.id, "topic": t.id, "kind": e.kind.id(), "label": e.kind.label(), "title": e.title,
        "entry": e.entry, "stdlib": e.stdlib, "also": e.also,
        "files": e.files.iter().map(file_json).collect::<Vec<_>>(),
        "expect": expect_json(e),
        "commands": commands(e).into_iter().map(|(c, o)| json!({"command": c, "output": o})).collect::<Vec<_>>(),
    })
}

pub fn example_text(e: &Example) -> String {
    let mut s = format!("### Example `{}` ({}): {}\n\n", e.id, e.kind.label(), e.title);
    if let Some(b) = base_of(e) { s.push_str(&format!("Patches the running cell of example `{}` (`zorn doc examples {}`).\n\n", b.id, owner(b.id))); }
    for f in e.files {
        s.push_str(&format!("`{}` ({}):\n```{}\n{}```\n\n", f.name, f.role.label(), fence(f.name), f.text));
    }
    s.push_str("```sh\n");
    for (command, output) in commands(e) {
        s.push_str(&format!("$ {command}\n"));
        if let Some(o) = output { s.push_str(&o); }
    }
    s.push_str("```\n\n");
    s
}

fn owner(example: &str) -> &'static str {
    examples().find(|(_, e)| e.id == example).map_or("", |(t, _)| t.id)
}

/// The built-ins whose note names this topic.
fn builtins_of(t: &Topic) -> Vec<&'static str> {
    notes::NOTES.iter().filter(|n| n.topic == t.id).map(|n| n.name).collect()
}

/// Examples of other topics that list this one in `also`.
fn related(t: &Topic) -> Vec<(&'static Topic, &'static Example)> {
    examples().filter(|(_, e)| e.also.contains(&t.id)).collect()
}

pub fn topic_json(t: &Topic) -> Value {
    json!({
        "id": t.id, "title": t.title, "summary": t.summary, "aliases": t.aliases, "rules": t.rules,
        "examples": t.examples.iter().map(|e| example_json(t, e)).collect::<Vec<_>>(),
        "related_examples": related(t).into_iter().map(|(o, e)| json!({"id": e.id, "topic": o.id, "command": format!("zorn doc examples {}", t.id)})).collect::<Vec<_>>(),
        "functions": builtins_of(t),
        "see": t.see, "codes": t.codes, "command": format!("zorn doc {}", t.id),
    })
}

pub fn topic_text(t: &Topic, focused: bool) -> String {
    let mut s = format!("## `{}`: {}\n\n{}\n\n", t.id, t.title, t.summary);
    for rule in t.rules { s.push_str(&format!("- {rule}\n")); }
    s.push('\n');
    for e in t.examples { s.push_str(&example_text(e)); }
    let rel = related(t);
    if !rel.is_empty() {
        let ids: Vec<String> = rel.iter().map(|(o, e)| format!("`{}` (topic {})", e.id, o.id)).collect();
        s.push_str(&format!("More examples: {}; `zorn doc examples {}` shows them.\n", ids.join(", "), t.id));
    }
    let builtins = builtins_of(t);
    if !builtins.is_empty() {
        s.push_str(&format!("Built-ins: {} (`zorn doc functions <name>`).\n", builtins.iter().map(|b| format!("`{b}`")).collect::<Vec<_>>().join(", ")));
    }
    if !t.codes.is_empty() {
        s.push_str(&format!("Diagnostics: {} (`zorn explain <CODE>`).\n", t.codes.iter().map(|c| format!("`{c}`")).collect::<Vec<_>>().join(", ")));
    }
    if !t.see.is_empty() {
        s.push_str(&format!("See also: {}.\n", t.see.iter().map(|x| format!("`zorn doc {x}`")).collect::<Vec<_>>().join(", ")));
    }
    if focused && !t.aliases.is_empty() {
        s.push_str(&format!("Found by: {}.\n", t.aliases.join(", ")));
    }
    s.push('\n');
    s
}

const HOW: &str = "Look up one topic with `zorn doc <topic>` (a keyword, a common term like `loop` or `ffi`, a built-in name or a diagnostic code). \
`zorn doc topics` lists the topics; `zorn doc types [filter]`, `zorn doc functions [filter]` and `zorn doc examples [topic]` list types, functions and examples. Add `--json` for typed output.";

/// `zorn doc`: every topic in guide order.
pub fn guide() -> Page {
    let mut body = format!("# The Zorn language by example\n\n{HOW}\n\nTopics: {}.\n\n",
        topics().map(|t| t.id).collect::<Vec<_>>().join(", "));
    for t in topics() { body.push_str(&topic_text(t, false)); }
    let bytes = body.len();
    let words = body.split_whitespace().count();
    let json = json!({
        "kind": "guide", "version": env!("CARGO_PKG_VERSION"), "size": {"bytes": bytes, "words": words},
        "topics": topics().map(topic_json).collect::<Vec<_>>(),
    });
    Page { json, human: body }
}

/// `zorn doc topics`.
pub fn topic_list() -> Page {
    let list: Vec<Value> = topics().map(|t| json!({"id": t.id, "title": t.title, "summary": t.summary, "aliases": t.aliases,
        "command": format!("zorn doc {}", t.id)})).collect();
    let width = topics().map(|t| t.id.len()).max().unwrap_or(0);
    let mut human = String::from("Topics, in guide order (`zorn doc <topic>`):\n\n");
    for t in topics() { human.push_str(&format!("  {:<width$}  {}\n", t.id, t.title)); }
    human.push_str(&format!("\n{HOW}\n"));
    Page { json: json!({"kind": "topics", "topics": list}), human }
}

/// `zorn doc <word>` that named a topic.
pub fn topic(t: &Topic, query: &str, by: &str) -> Page {
    let json = json!({"kind": "topic", "query": query, "matched": {"by": by, "id": t.id}, "topic": topic_json(t)});
    let mut human = String::new();
    if by != "id" { human.push_str(&format!("(`{query}` matches topic `{}` by {by})\n\n", t.id)); }
    human.push_str(&topic_text(t, true));
    Page { json, human }
}

fn function_text(f: &api::Function) -> String {
    let mut s = String::new();
    for form in &f.forms { s.push_str(&format!("{}\n", form.signature(&f.name))); }
    let mut tags = vec![f.origin.id().to_string()];
    if let Some(lib) = &f.library { tags.push(format!("library {lib}")); }
    if !f.caps.is_empty() { tags.push(format!("caps [{}]", f.caps.join(", "))); }
    if let Some(t) = f.topic { tags.push(format!("`zorn doc {t}`")); }
    s.push_str(&format!("    {}\n", tags.join(" · ")));
    if !f.summary.is_empty() { s.push_str(&format!("    {}\n", f.summary)); }
    if let Some(d) = &f.declaration { s.push_str(&format!("    declare: {d}\n")); }
    for r in &f.restrictions { s.push_str(&format!("    - {r}\n")); }
    s
}

/// `zorn doc functions [filter]`, or a word that named functions.
pub fn functions(list: &[&api::Function], filter: Option<&str>, by: &str) -> Page {
    let json = json!({"kind": "functions", "filter": filter, "matched": {"by": by}, "count": list.len(),
        "entries": list.iter().map(|f| f.json()).collect::<Vec<_>>()});
    let mut human = match filter {
        Some(q) => format!("Functions matching `{q}` ({}), best match first:\n\n", list.len()),
        None => format!("All {} functions: built-ins, standard library, platform imports.\n\n", list.len()),
    };
    for f in list { human.push_str(&function_text(f)); human.push('\n'); }
    human.push_str("Built-ins need no declaration. Standard library functions need their library (`zorn doc map`); platform imports need the shown `extern` declaration (`zorn doc extern`). `T` and `I` are placeholders, explained per entry.\n");
    Page { json, human }
}

/// `zorn doc types [filter]`.
pub fn types_page(rows: &[&types::TypeRow], filter: Option<&str>) -> Page {
    let groups: Vec<Value> = types::GROUPS.iter().filter_map(|(id, title)| {
        let entries: Vec<Value> = rows.iter().filter(|r| r.group == *id).map(|r| r.json()).collect();
        (!entries.is_empty()).then(|| json!({"group": id, "title": title, "entries": entries}))
    }).collect();
    let json = json!({"kind": "types", "filter": filter, "count": rows.len(), "groups": groups, "rules": types::GENERAL});
    let mut human = match filter {
        Some(q) => format!("Types matching `{q}` ({}):\n\n", rows.len()),
        None => "Types, grouped. Size and alignment are in bytes; ownership `copy` passes by value, `owned` needs `in`, `inout` or `move`.\n\n".into(),
    };
    for (id, title) in types::GROUPS {
        let group: Vec<&&types::TypeRow> = rows.iter().filter(|r| r.group == *id).collect();
        if group.is_empty() { continue; }
        human.push_str(&format!("## {title}\n\n"));
        // Restrictions shared by every row of the group are stated once.
        let shared: Vec<&String> = if group.len() > 1 {
            group[0].restrictions.iter().filter(|r| group.iter().all(|g| g.restrictions.contains(r))).collect()
        } else { Vec::new() };
        for r in &shared { human.push_str(&format!("- {r}\n")); }
        if !shared.is_empty() { human.push('\n'); }
        for row in group {
            let size = match (row.size, row.align) { (Some(s), Some(a)) => format!("size {s}, align {a}"), _ => "size varies".into() };
            let range = if row.range.is_empty() { String::new() } else { format!(" · {}", row.range) };
            human.push_str(&format!("{}  ({} · {size}{range})\n    {}\n", row.spelling, row.ownership, row.summary));
            for r in row.restrictions.iter().filter(|r| !shared.contains(r)) { human.push_str(&format!("    - {r}\n")); }
            human.push_str(&format!("    `zorn doc {}`\n", row.topic));
        }
        human.push('\n');
    }
    human.push_str("For every type:\n");
    for r in types::GENERAL { human.push_str(&format!("- {r}\n")); }
    Page { json, human }
}

/// `zorn doc examples [topic]`: a topic's own examples and those that list it, or all.
pub fn examples_page(topic: Option<&Topic>) -> Page {
    let list: Vec<(&Topic, &Example)> = match topic {
        Some(t) => t.examples.iter().map(|e| (t, e)).chain(related(t)).collect(),
        None => examples().collect(),
    };
    let json = json!({"kind": "examples", "topic": topic.map(|t| t.id), "count": list.len(),
        "examples": list.iter().map(|(t, e)| example_json(t, e)).collect::<Vec<_>>()});
    let mut human = match topic {
        Some(t) => format!("Examples for `{}` ({}). Each is complete; the commands reproduce it in an empty directory.\n\n", t.id, list.len()),
        None => format!("All {} examples, by topic. Each is complete; the commands reproduce it in an empty directory.\n\n", list.len()),
    };
    for (t, e) in &list {
        if topic.is_none_or(|x| x.id != t.id) { human.push_str(&format!("(topic `{}`)\n", t.id)); }
        human.push_str(&example_text(e));
    }
    Page { json, human }
}
