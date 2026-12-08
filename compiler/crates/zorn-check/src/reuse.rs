//! Certificates of successful unit checks and the conditions for reusing them (DESIGN.md §5.6, A90).
//!
//! A unit is a function body, the main block or one cell invariant. Its check reads the unit's
//! own syntax and the program's declarations: struct, enum, cell, import and extern items and
//! every function's visibility and signature (name resolution, callee signatures, layouts and
//! state type all derive from these). A certificate records the result of a check that produced
//! no diagnostic at all: the unit's expression type slots, its destruction schedule and the
//! inferred types it interned. It is reused for a unit of another program only if
//!
//! * the certificate was made by this toolchain with the same warning option,
//! * both programs have identical declarations, in the same order, and
//! * the unit's item is structurally identical (comments included) to the certified one.
//!
//! The destruction schedule is recorded by the preorder position of each block and statement,
//! not by byte offset, and is projected onto the current item's locations. Any unit with a
//! diagnostic is checked again, so every diagnostic, span and fix comes from current inputs.
use std::collections::{BTreeSet, HashMap};

use zorn_ir::{DropPlan, ProgramIr, TOOLCHAIN, TypeTable, intern_type, item_key, type_name};
use zorn_syntax::{Block, Else, Item, ItemKind, Signature, Stmt, StmtKind};
use serde::{Deserialize, Serialize};

use crate::types::parse_type;

/// The certified result of one unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Certificate {
    /// Index of the unit's item in its program.
    pub item: u32,
    /// 0 for a function or the main block; the invariant's position among the cell's invariants.
    pub unit: u32,
    /// The unit's expression type slots in preorder.
    pub slots: Vec<String>,
    /// Inferred types interned while checking the unit.
    pub interned: Vec<String>,
    /// `DropPlan` keyed by the preorder index of blocks (exits) and statements (the others).
    pub block_exits: Vec<(u32, Vec<String>)>,
    pub jumps: Vec<(u32, Vec<String>)>,
    pub assignments: Vec<u32>,
    pub consumed: Vec<u32>,
}

/// The certificates of one completely verified program.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Certificates {
    pub toolchain: String,
    pub warnings: bool,
    pub units: Vec<Certificate>,
}

/// A verified program and its certificates, which a check may reuse.
#[derive(Clone, Copy)]
pub struct CheckBase<'a> {
    pub ir: &'a ProgramIr,
    pub certificates: &'a Certificates,
}

/// Work counts of one program check.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct CheckReport {
    pub units: usize,
    /// Units whose certificate was reused.
    pub units_reused: usize,
    /// Units checked by the verifier (all others).
    pub units_checked: usize,
    /// Whether the declarations matched the base, which is required for any reuse.
    pub declarations_unchanged: bool,
}

#[derive(PartialEq)]
enum Declaration<'a> {
    Function(bool, &'a Signature),
    Main,
    Item(&'a Item),
}

fn declarations(items: &[Item]) -> Vec<Declaration<'_>> {
    items.iter().map(|item| match &item.kind {
        ItemKind::Function(f) => Declaration::Function(f.public, &f.signature),
        ItemKind::Main(_) => Declaration::Main,
        _ => Declaration::Item(item),
    }).collect()
}

/// Finds the certificate that may stand in for a unit of the current program.
pub(crate) struct Matcher<'a> {
    base: &'a [Item],
    index: HashMap<String, usize>,
    certificates: HashMap<(u32, u32), &'a Certificate>,
}

impl<'a> Matcher<'a> {
    /// `None` unless the toolchain, warning option and all declarations match the base.
    pub(crate) fn new(items: &[Item], base: &CheckBase<'a>, warnings: bool) -> Option<Self> {
        let zorn_syntax::FileKind::Program(base_items) = &base.ir.ast.kind else { return None };
        let certified = base.certificates;
        if certified.toolchain != TOOLCHAIN || certified.warnings != warnings { return None; }
        if declarations(items) != declarations(base_items) { return None; }
        let mut index = HashMap::new();
        for (i, item) in base_items.iter().enumerate() {
            if let Some(key) = item_key(item) { index.entry(key).or_insert(i); }
        }
        let certificates = certified.units.iter().map(|c| ((c.item, c.unit), c)).collect();
        Some(Matcher { base: base_items, index, certificates })
    }

    pub(crate) fn find(&self, item: &Item, unit: u32) -> Option<&'a Certificate> {
        let &j = self.index.get(&item_key(item)?)?;
        if self.base[j] != *item { return None; }
        self.certificates.get(&(u32::try_from(j).ok()?, unit)).copied()
    }
}

/// Block and statement start offsets of a body in preorder.
#[derive(Default)]
pub(crate) struct Anchors {
    blocks: Vec<usize>,
    stmts: Vec<usize>,
}

impl Anchors {
    pub(crate) fn of(body: &Block) -> Self {
        let mut anchors = Anchors::default();
        anchors.block(body);
        anchors
    }

    fn block(&mut self, b: &Block) {
        self.blocks.push(b.span.start);
        for s in &b.kind { self.stmt(s); }
    }

    fn stmt(&mut self, s: &Stmt) {
        self.stmts.push(s.span.start);
        match &s.kind {
            StmtKind::If { then, otherwise, .. } => {
                self.block(then);
                match otherwise {
                    Some(Else::If(s)) => self.stmt(s),
                    Some(Else::Block(b)) => self.block(b),
                    None => {}
                }
            }
            StmtKind::While { body, .. } | StmtKind::For { body, .. } => self.block(body),
            StmtKind::Match { arms, .. } => for arm in &arms.kind { self.block(&arm.kind.1); },
            _ => {}
        }
    }
}

/// Offset → preorder index; `None` if two anchors of the same kind share an offset.
fn ordinals(offsets: &[usize]) -> Option<HashMap<usize, u32>> {
    let mut map = HashMap::with_capacity(offsets.len());
    for (i, &offset) in offsets.iter().enumerate() {
        if map.insert(offset, u32::try_from(i).ok()?).is_some() { return None; }
    }
    Some(map)
}

impl Certificate {
    /// Record a unit check that reported nothing. `None` if it cannot be projected exactly.
    pub(crate) fn record(item: usize, unit: u32, slots: &[Option<String>], interned: BTreeSet<String>,
        plan: &DropPlan, anchors: Option<&Anchors>) -> Option<Self>
    {
        let slots = slots.iter().cloned().collect::<Option<Vec<_>>>()?;
        let empty = plan.block_exits.is_empty() && plan.jumps.is_empty() && plan.assignments.is_empty() && plan.consumed.is_empty();
        let mut certificate = Certificate { item: u32::try_from(item).ok()?, unit, slots, interned: interned.into_iter().collect(),
            block_exits: Vec::new(), jumps: Vec::new(), assignments: Vec::new(), consumed: Vec::new() };
        if empty { return Some(certificate); }
        let anchors = anchors?;
        let (blocks, stmts) = (ordinals(&anchors.blocks)?, ordinals(&anchors.stmts)?);
        let named = |map: &HashMap<usize, u32>, (offset, names): (&usize, &Vec<String>)| Some((*map.get(offset)?, names.clone()));
        certificate.block_exits = plan.block_exits.iter().map(|e| named(&blocks, e)).collect::<Option<_>>()?;
        certificate.jumps = plan.jumps.iter().map(|e| named(&stmts, e)).collect::<Option<_>>()?;
        certificate.assignments = plan.assignments.iter().map(|o| stmts.get(o).copied()).collect::<Option<_>>()?;
        certificate.consumed = plan.consumed.iter().map(|o| stmts.get(o).copied()).collect::<Option<_>>()?;
        Some(certificate)
    }

    /// The destruction schedule at the current item's locations, if every anchor exists.
    pub(crate) fn plan(&self, anchors: Option<&Anchors>) -> Option<DropPlan> {
        let mut plan = DropPlan::default();
        if self.block_exits.is_empty() && self.jumps.is_empty() && self.assignments.is_empty() && self.consumed.is_empty() {
            return Some(plan);
        }
        let anchors = anchors?;
        let at = |list: &[usize], i: u32| list.get(usize::try_from(i).ok()?).copied();
        for (i, names) in &self.block_exits { plan.block_exits.insert(at(&anchors.blocks, *i)?, names.clone()); }
        for (i, names) in &self.jumps { plan.jumps.insert(at(&anchors.stmts, *i)?, names.clone()); }
        for i in &self.assignments { plan.assignments.insert(at(&anchors.stmts, *i)?); }
        for i in &self.consumed { plan.consumed.insert(at(&anchors.stmts, *i)?); }
        Some(plan)
    }

    /// Parse the interned types before anything changes; `None` if one is not canonical.
    pub(crate) fn interned_types(&self) -> Option<Vec<zorn_syntax::Type>> {
        self.interned.iter().map(|s| parse_type(s).filter(|t| type_name(t) == *s)).collect()
    }
}

/// Add the types a reused certificate interned; false if one has no layout.
pub(crate) fn intern_all(types: &mut TypeTable, interned: &[zorn_syntax::Type]) -> bool {
    interned.iter().all(|t| types.contains_key(&type_name(t)) || intern_type(types, t).is_ok())
}
