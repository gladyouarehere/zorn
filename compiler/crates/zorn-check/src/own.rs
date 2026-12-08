//! Move states of bindings along structured control flow (§4.7, §5.2).
use zorn_syntax::Span;

/// The ownership state of one binding at a program point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Life {
    Live,
    Moved(Span),
    /// An ownership error was reported; later uses are not reported again.
    Poisoned,
}

impl Life {
    pub(crate) fn is_live(&self) -> bool { matches!(self, Life::Live) }
}

/// Join the states of the paths that reach a merge point. Bindings declared before the
/// branching statement (`outer`) must agree on whether they were moved; disagreeing bindings
/// are returned and poisoned.
pub(crate) fn join(paths: Vec<Vec<Life>>, outer: usize) -> (Vec<Life>, Vec<usize>) {
    let mut paths = paths.into_iter();
    let mut joined = paths.next().expect("join needs a path");
    let mut conflicts = Vec::new();
    for path in paths {
        for (id, life) in path.into_iter().enumerate().take(outer) {
            match (&joined[id], life) {
                (Life::Poisoned, _) => {}
                (_, Life::Poisoned) => joined[id] = Life::Poisoned,
                (Life::Live, Life::Live) | (Life::Moved(_), Life::Moved(_)) => {}
                _ => {
                    joined[id] = Life::Poisoned;
                    conflicts.push(id);
                }
            }
        }
    }
    conflicts.sort_unstable();
    conflicts.dedup();
    (joined, conflicts)
}
