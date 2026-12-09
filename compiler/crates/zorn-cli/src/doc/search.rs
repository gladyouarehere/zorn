//! Resolving a `zorn doc` word: topic id, alias, exact function name, diagnostic code, type
//! spelling, a unique topic prefix, then partial function names; and the nearest candidates when
//! nothing matches.

use super::{api, types, Topic};

/// What a looked-up word resolved to.
pub enum Hit {
    Topic { topic: &'static Topic, by: &'static str },
    Function(&'static api::Function),
    Types(Vec<&'static types::TypeRow>),
    Functions(Vec<&'static api::Function>),
}

/// Lowercase, trimmed; `None` when empty.
pub fn normalize(word: &str) -> Option<String> {
    let w = word.trim().to_ascii_lowercase();
    (!w.is_empty()).then_some(w)
}

/// The topic a word names exactly: id, alias, diagnostic code or a unique prefix of at least
/// three characters.
pub fn topic_word(word: &str) -> Option<(&'static Topic, &'static str)> {
    let w = normalize(word)?;
    if let Some(t) = topics().find(|t| t.id == w) { return Some((t, "id")); }
    if let Some(t) = topics().find(|t| t.aliases.contains(&w.as_str())) { return Some((t, "alias")); }
    let code = word.trim().to_ascii_uppercase();
    if let Some(t) = topics().find(|t| t.codes.contains(&code.as_str())) { return Some((t, "code")); }
    if w.len() >= 3 {
        let mut prefixed: Vec<&Topic> = topics().filter(|t| t.id.starts_with(&w) || t.aliases.iter().any(|a| a.starts_with(&w))).collect();
        prefixed.dedup_by_key(|t| t.id);
        if prefixed.len() == 1 { return Some((prefixed[0], "prefix")); }
    }
    None
}

/// Resolve one word of `zorn doc <word>`.
pub fn resolve_word(word: &str) -> Option<Hit> {
    let w = normalize(word)?;
    if let Some(t) = topics().find(|t| t.id == w) { return Some(Hit::Topic { topic: t, by: "id" }); }
    if let Some(t) = topics().find(|t| t.aliases.contains(&w.as_str())) { return Some(Hit::Topic { topic: t, by: "alias" }); }
    if let Some(f) = api::functions().iter().find(|f| f.name.to_ascii_lowercase() == w) { return Some(Hit::Function(f)); }
    if let Some((t, by)) = topic_word(word) { return Some(Hit::Topic { topic: t, by }); }
    let rows: Vec<_> = types::matching(Some(&w));
    if rows.first().is_some_and(|r| {
        let s = r.spelling.to_ascii_lowercase();
        s == w || s.split(['<', ' ', '[']).next() == Some(w.as_str())
    }) {
        return Some(Hit::Types(rows));
    }
    let functions = api::matching(Some(&w));
    if !functions.is_empty() && w.len() >= 3 { return Some(Hit::Functions(functions)); }
    None
}

/// Resolve a query of one or more words: the whole query first, then each word in order.
pub fn resolve(query: &str) -> Option<Hit> {
    resolve_word(query).or_else(|| query.split_whitespace().find_map(resolve_word))
}

fn topics() -> impl Iterator<Item = &'static Topic> { super::topics() }

/// Levenshtein distance, for suggestions only.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// How close `word` is to `query` (lower is closer), `None` if not close at all.
fn closeness(query: &str, word: &str) -> Option<usize> {
    if query.len() >= 3 && (word.starts_with(query) || query.starts_with(word) && word.len() >= 3) { return Some(1); }
    if query.len() >= 3 && (word.contains(query) || query.contains(word) && word.len() >= 3) { return Some(2); }
    let d = distance(query, word);
    let limit = if query.len() <= 4 { 1 } else { 2 };
    (d <= limit).then_some(2 + d)
}

/// The nearest topics to a query: at most `n`, closest first, ties in guide order.
pub fn near_topics(query: &str, n: usize) -> Vec<&'static Topic> {
    let words: Vec<String> = std::iter::once(query.to_ascii_lowercase())
        .chain(query.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() >= 3).map(str::to_ascii_lowercase))
        .collect();
    let mut scored: Vec<(usize, usize, &Topic)> = topics().enumerate().filter_map(|(i, t)| {
        let best = words.iter().flat_map(|q| std::iter::once(t.id).chain(t.aliases.iter().copied()).filter_map(|w| closeness(q, w))).min()
            .or_else(|| {
                let q = &words[0];
                (q.len() >= 4 && (t.title.to_ascii_lowercase().contains(q.as_str()) || t.summary.to_ascii_lowercase().contains(q.as_str()))).then_some(6)
            })?;
        Some((best, i, t))
    }).collect();
    scored.sort_by_key(|(score, i, _)| (*score, *i));
    scored.into_iter().take(n).map(|(_, _, t)| t).collect()
}

/// The nearest function names: partial matches first, then names within a small edit distance.
pub fn near_functions(query: &str, n: usize) -> Vec<&'static str> {
    let q = query.trim().to_ascii_lowercase();
    let mut out: Vec<&str> = api::matching(Some(&q)).into_iter().map(|f| f.name.as_str()).take(n).collect();
    if out.is_empty() {
        let mut scored: Vec<(usize, &str)> = api::functions().iter().filter_map(|f| {
            let last = f.name.rsplit("::").next().unwrap_or(&f.name);
            let d = distance(&q, last).min(distance(&q, &f.name));
            (d <= 2.max(q.len() / 4)).then_some((d, f.name.as_str()))
        }).collect();
        scored.sort();
        out = scored.into_iter().take(n).map(|(_, name)| name).collect();
    }
    out
}

/// The nearest type spellings.
pub fn near_types(query: &str, n: usize) -> Vec<&'static str> {
    let q = query.trim().to_ascii_lowercase();
    let mut out: Vec<&str> = types::matching(Some(&q)).into_iter().map(|r| r.spelling.as_str()).take(n).collect();
    if out.is_empty() {
        let mut scored: Vec<(usize, &str)> = types::rows().iter().filter_map(|r| {
            let head = r.spelling.split(['<', ' ', '[']).next().unwrap_or(&r.spelling).to_ascii_lowercase();
            let d = distance(&q, &head);
            (d <= 1 || q.len() > 4 && d <= 2).then_some((d, r.spelling.as_str()))
        }).collect();
        scored.sort();
        out = scored.into_iter().take(n).map(|(_, s)| s).collect();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_counts_edits() {
        assert_eq!(distance("loop", "lop"), 1);
        assert_eq!(distance("struct", "strcut"), 2);
        assert_eq!(distance("", "abc"), 3);
    }
}
