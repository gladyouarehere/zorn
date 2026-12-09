//! The installed language reference behind `zorn doc` (DESIGN.md §8.3, A111).
//!
//! Everything is compiled into the CLI: hand-written guide topics with checked examples
//! ([`model`], `topics`), and inventories derived from the compiler's own definitions — the
//! built-in table of `zorn-check`, the base platform catalog it verifies `extern`s against and
//! the public declarations of the shipped `stdlib/` sources. Nothing is read from disk, so an
//! installed `zorn` answers from any directory and never consults a source checkout.

pub mod api;
pub mod model;
mod notes;
pub mod render;
pub mod search;
mod topics;
pub mod types;

use serde_json::{Value, json};

pub use model::*;
pub use render::Page;
use search::Hit;

/// Words that select an inventory instead of a topic (`zorn doc types`, ...).
pub const RESERVED_WORDS: &[&str] = &["topics", "types", "functions", "examples"];

/// Every topic, in guide order.
pub fn topics() -> impl Iterator<Item = &'static Topic> {
    topics::GROUPS.iter().flat_map(|group| group.iter())
}

/// The topic with this exact id.
pub fn topic(id: &str) -> Option<&'static Topic> {
    topics().find(|t| t.id == id)
}

/// Every example with its owning topic, in guide order.
pub fn examples() -> impl Iterator<Item = (&'static Topic, &'static Example)> {
    topics().flat_map(|t| t.examples.iter().map(move |e| (t, e)))
}

/// The topic a diagnostic code points to, if any.
pub fn topic_for_code(code: &str) -> Option<&'static str> {
    topics().find(|t| t.codes.contains(&code)).map(|t| t.id)
}

/// The `doc` member of a diagnostic or explanation whose code has a topic.
pub fn link(code: &str) -> Option<Value> {
    topic_for_code(code).map(|t| json!({"topic": t, "command": format!("zorn doc {t}")}))
}

/// What `zorn doc` was asked for.
pub enum Request<'a> {
    /// `zorn doc`: the whole guide.
    Guide,
    /// `zorn doc topics`.
    Topics,
    /// `zorn doc <word>...`.
    Lookup(&'a str),
    /// `zorn doc types [filter]`.
    Types(Option<&'a str>),
    /// `zorn doc functions [filter]`.
    Functions(Option<&'a str>),
    /// `zorn doc examples [topic]`.
    Examples(Option<&'a str>),
}

/// A query that matched nothing: the message, the nearest candidates and commands to try.
pub struct Miss {
    pub message: String,
    pub query: String,
    pub suggestions: Value,
    pub commands: Vec<String>,
}

fn miss(query: &str, wanted: &str) -> Miss {
    let near_topics = search::near_topics(query, 5);
    let near_functions = search::near_functions(query, 5);
    let near_types = search::near_types(query, 3);
    let mut commands: Vec<String> = near_topics.iter().take(2).map(|t| format!("zorn doc {}", t.id)).collect();
    if let Some(f) = near_functions.first() { commands.push(format!("zorn doc functions {f}")); }
    commands.push("zorn doc topics".into());
    let nearest: Vec<String> = near_topics.iter().map(|t| t.id.to_string())
        .chain(near_functions.iter().map(|f| f.to_string()))
        .chain(near_types.iter().map(|t| t.to_string())).take(6).collect();
    let hint = if nearest.is_empty() { String::new() } else { format!("; nearest: {}", nearest.join(", ")) };
    Miss {
        message: format!("no {wanted} matches {query:?}{hint}; `zorn doc topics` lists every topic"),
        query: query.into(),
        suggestions: json!({
            "topics": near_topics.iter().map(|t| json!({"id": t.id, "title": t.title, "command": format!("zorn doc {}", t.id)})).collect::<Vec<_>>(),
            "functions": near_functions,
            "types": near_types,
        }),
        commands,
    }
}

/// Answer one request from the compiled-in catalog.
pub fn answer(request: &Request) -> Result<Page, Miss> {
    match *request {
        Request::Guide => Ok(render::guide()),
        Request::Topics => Ok(render::topic_list()),
        Request::Lookup(q) => match search::resolve(q) {
            Some(Hit::Topic { topic, by }) => Ok(render::topic(topic, q, by)),
            Some(Hit::Function(f)) => Ok(render::functions(&[f], Some(q), "name")),
            Some(Hit::Types(rows)) => Ok(render::types_page(&rows, Some(q))),
            Some(Hit::Functions(list)) => Ok(render::functions(&list, Some(q), "partial")),
            None => Err(miss(q, "topic, function or type")),
        },
        Request::Types(filter) => {
            let rows = types::matching(filter);
            if rows.is_empty() { Err(miss(filter.unwrap_or_default(), "type")) } else { Ok(render::types_page(&rows, filter)) }
        }
        Request::Functions(filter) => {
            let list = api::matching(filter);
            if list.is_empty() { Err(miss(filter.unwrap_or_default(), "function")) } else { Ok(render::functions(&list, filter, "filter")) }
        }
        Request::Examples(None) => Ok(render::examples_page(None)),
        Request::Examples(Some(q)) => match search::topic_word(q) {
            Some((t, _)) => Ok(render::examples_page(Some(t))),
            None => Err(miss(q, "topic")),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn lookup_word(word: &str) -> bool {
        !word.is_empty() && word == word.trim() && word == word.to_lowercase()
    }

    #[test]
    fn topic_ids_aliases_and_codes_are_unique_lowercase_lookup_words() {
        let mut words = BTreeSet::new();
        let mut codes = BTreeSet::new();
        for t in topics() {
            assert!(lookup_word(t.id) && !t.id.contains(' '), "topic id {:?}", t.id);
            for word in std::iter::once(&t.id).chain(t.aliases) {
                assert!(lookup_word(word), "{}: alias {word:?} must be lowercase and trimmed", t.id);
                assert!(!RESERVED_WORDS.contains(word), "{}: {word:?} selects an inventory", t.id);
                assert!(words.insert(*word), "{}: lookup word {word:?} is used twice", t.id);
            }
            for code in t.codes {
                assert!(codes.insert(*code), "{}: code {code} already points to another topic", t.id);
            }
            assert!(!t.title.is_empty() && !t.summary.is_empty() && !t.rules.is_empty(), "{}: empty field", t.id);
            assert!(!t.examples.is_empty() || t.examples.is_empty() && !t.see.is_empty(), "{}: no example and no reference", t.id);
        }
    }

    #[test]
    fn references_name_existing_topics_and_examples() {
        for t in topics() {
            for see in t.see {
                assert!(topic(see).is_some(), "{}: see {see:?} is not a topic", t.id);
                assert_ne!(*see, t.id, "{}: refers to itself", t.id);
            }
        }
        let mut ids = BTreeSet::new();
        for (t, e) in examples() {
            assert!(ids.insert(e.id), "example id {} is used twice", e.id);
            assert!(e.files.iter().any(|f| f.name == e.entry), "{}: entry {} is not one of its files", e.id, e.entry);
            let mut names = BTreeSet::new();
            for f in e.files {
                assert!(names.insert(f.name), "{}: file {} twice", e.id, f.name);
                assert!(!f.name.starts_with('/') && !f.name.contains(".."), "{}: file name {}", e.id, f.name);
                assert!(f.text.ends_with('\n'), "{}: {} must end with a newline", e.id, f.name);
            }
            for dir in e.stdlib {
                let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../stdlib");
                assert!(std::path::Path::new(root).join(dir).is_dir(), "{}: stdlib directory {dir} does not exist", e.id);
            }
            for also in e.also {
                assert!(topic(also).is_some() && *also != t.id, "{}: also {also:?}", e.id);
            }
        }
        for (_, e) in examples() {
            if let Expect::Patch { base, .. } = e.expect {
                let base = examples().find(|(_, b)| b.id == base).map(|(_, b)| b);
                assert!(base.is_some_and(|b| matches!(b.expect, Expect::State { .. })), "{}: base must be a cell example", e.id);
                assert_eq!(e.kind, Kind::Patch, "{}", e.id);
            }
        }
    }
}
