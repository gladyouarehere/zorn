//! Access paths and the law of exclusivity (§5.3).

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    Field(String),
    /// An array index or arena handle; every index overlaps every other on the same container.
    Index,
}

/// A root binding followed by projections.
#[derive(Debug, Clone)]
pub(crate) struct Path {
    pub root: usize,
    pub steps: Vec<Step>,
    /// The place as written, for diagnostics.
    pub text: String,
}

/// Two paths overlap when one is a prefix of the other, comparing index projections as equal.
/// Different fields stay disjoint below overlapping indices: `a[i].x` and `a[j].y` never alias.
pub(crate) fn overlap(a: &Path, b: &Path) -> bool {
    a.root == b.root && a.steps.iter().zip(&b.steps).all(|(x, y)| match (x, y) {
        (Step::Field(x), Step::Field(y)) => x == y,
        _ => true,
    })
}
