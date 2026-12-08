//! Named libraries and module-qualified names (DESIGN.md §10.6.6).
//!
//! A library is a project with a name. Composition copies each imported library into the program
//! as one module: its declarations are renamed `name::item`, its own references to them are
//! qualified the same way, and its `import` declarations are removed. The composed program is an
//! ordinary single-file program, so packing, hashing, lowering and patching see only qualified
//! names and `pub` flags; library paths and file names never reach it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::mem::take;

mod commands;

use serde_json::json;

use crate::ast::*;
use crate::diag::{Diagnostic, Span};
use crate::parser::parse_member;

/// One project of a library graph: the root program (`name: None`) or a named library. Members
/// are `(diagnostic label, raw bytes)` in manifest order; `libraries` indexes the projects its
/// manifest lists, whose names are distinct.
#[derive(Debug, Clone)]
pub struct ProjectUnit {
    pub name: Option<String>,
    pub members: Vec<(String, Vec<u8>)>,
    pub libraries: Vec<usize>,
    pub commands: bool,
    /// Concrete atomic type bound to `Element` in this library's type annotations.
    pub element_type: Option<TypeKind>,
}

/// A mutable reference site visited by [`walk_item`].
pub(crate) enum Site<'a> {
    /// A named type, struct literal or enum name in a type, literal or variant expression.
    Type(&'a mut String, &'a Span, Reference),
    /// An expression, after its children.
    Expr(&'a mut Expr),
}

pub(crate) fn walk_item(item: &mut Item, f: &mut impl FnMut(Site<'_>)) {
    match &mut item.kind {
        ItemKind::Struct(decl) => for field in &mut decl.fields { walk_type(&mut field.kind.1, f) },
        ItemKind::Enum(decl) => for variant in &mut decl.variants {
            if let VariantKind::Payload(payload) = &mut variant.kind { walk_type(&mut payload.payload, f); }
        },
        ItemKind::Cell { members, .. } => for member in members {
            match &mut member.kind {
                CellMemberKind::State(name) => {
                    let span = member.parts.as_deref().and_then(|parts| parts.first()).unwrap_or(&member.span);
                    f(Site::Type(name, span, Reference::Type));
                }
                CellMemberKind::Invariant(expr) => walk_expr(expr, f),
                CellMemberKind::Caps(_) => {}
            }
        },
        ItemKind::Function(function) => {
            walk_signature(&mut function.signature, f);
            walk_block(&mut function.body, f);
        }
        ItemKind::Extern(decl) => walk_signature(&mut decl.signature, f),
        ItemKind::Main(block) => walk_block(block, f),
        ItemKind::Import(_) => {}
    }
}

fn walk_signature(signature: &mut Signature, f: &mut impl FnMut(Site<'_>)) {
    for param in &mut signature.params { walk_type(&mut param.ty, f); }
    if let Some(ret) = &mut signature.ret { walk_type(ret, f); }
}

fn walk_type(ty: &mut Type, f: &mut impl FnMut(Site<'_>)) {
    match &mut ty.kind {
        TypeKind::Named(named) => f(Site::Type(&mut named.name, &ty.span, Reference::ty(named.hash.is_some()))),
        TypeKind::Array(inner, _) | TypeKind::Arena(inner) | TypeKind::Seq(inner) | TypeKind::Handle(inner) | TypeKind::Option(inner) =>
            walk_type(inner, f),
        TypeKind::Primitive(_) | TypeKind::Str | TypeKind::Bytes | TypeKind::String => {}
    }
}

fn walk_block(block: &mut Block, f: &mut impl FnMut(Site<'_>)) {
    for stmt in &mut block.kind { walk_stmt(stmt, f); }
}

fn walk_stmt(stmt: &mut Stmt, f: &mut impl FnMut(Site<'_>)) {
    match &mut stmt.kind {
        StmtKind::Let { ty, value, .. } => {
            if let Some(ty) = ty { walk_type(ty, f); }
            walk_expr(value, f);
        }
        StmtKind::Assign { place, value, .. } => { walk_expr(place, f); walk_expr(value, f); }
        StmtKind::If { cond, then, otherwise } => {
            walk_expr(cond, f);
            walk_block(then, f);
            match otherwise {
                Some(Else::If(stmt)) => walk_stmt(stmt, f),
                Some(Else::Block(block)) => walk_block(block, f),
                None => {}
            }
        }
        StmtKind::While { cond, body } => { walk_expr(cond, f); walk_block(body, f); }
        StmtKind::For { iter, body, .. } => {
            match iter {
                ForIter::Range(low, high) => { walk_expr(low, f); walk_expr(high, f); }
                ForIter::Handles(place) => walk_expr(place, f),
            }
            walk_block(body, f);
        }
        StmtKind::Match { value, arms } => {
            walk_expr(value, f);
            for arm in &mut arms.kind {
                let (pattern, body) = &mut arm.kind;
                if let Pattern::Variant(named, _) | Pattern::VariantPayload(named, _, _) = pattern {
                    f(Site::Type(&mut named.name, &arm.span, Reference::ty(named.hash.is_some())));
                }
                walk_block(body, f);
            }
        }
        StmtKind::Return(value) => if let Some(value) = value { walk_expr(value, f) },
        StmtKind::Assert(value) | StmtKind::Call(value) => walk_expr(value, f),
        StmtKind::Break | StmtKind::Continue => {}
    }
}

fn walk_expr(expr: &mut Expr, f: &mut impl FnMut(Site<'_>)) {
    match &mut expr.kind {
        ExprKind::Call(_, args) => for arg in args { walk_expr(&mut arg.value, f) },
        ExprKind::VariantPayload(_, _, value) | ExprKind::Some(value) | ExprKind::Migrate(value)
        | ExprKind::Field(value, _) | ExprKind::Move(value) | ExprKind::Unary(_, value)
        | ExprKind::Repeat(value, _) | ExprKind::ContextRepeat(value) => walk_expr(value, f),
        ExprKind::Struct { fields, .. } => for (_, value) in fields { walk_expr(value, f) },
        ExprKind::Array(values) => for value in values { walk_expr(value, f) },
        ExprKind::Cast { ty, value, .. } => { walk_type(ty, f); walk_expr(value, f); }
        ExprKind::Index(base, index) | ExprKind::Binary(_, base, index) => { walk_expr(base, f); walk_expr(index, f); }
        ExprKind::Integer(_) | ExprKind::Float(_) | ExprKind::String(_) | ExprKind::Bool(_) | ExprKind::Name(_)
        | ExprKind::Variant(..) | ExprKind::None => {}
    }
    f(Site::Expr(expr));
}

/// The module of a qualified name: `text` for `text::helper`, `None` for a root name.
pub fn module_of(name: &str) -> Option<&str> { name.split_once("::").map(|(module, _)| module) }

/// `a::b(e)` parses as the payload variant `b` of enum `a`. When the program declares a function
/// `a::b` and no enum `a`, it is that function's call. Lowering applies this to every program, so
/// the canonical surface of a module call reparses to the same tree.
pub fn resolve_module_calls(program: &mut Program) {
    let FileKind::Program(items) = &mut program.kind else { return };
    let mut functions = HashSet::new();
    let mut enums = HashSet::new();
    for item in items.iter() {
        match &item.kind {
            ItemKind::Function(f) if f.signature.name.member.is_none() && f.signature.name.name.contains("::") =>
                { functions.insert(f.signature.name.name.clone()); }
            ItemKind::Enum(e) => { enums.insert(e.name.clone()); }
            _ => {}
        }
    }
    if functions.is_empty() { return; }
    let is_function = |prefix: &str, name: &str| !enums.contains(prefix) && functions.contains(name);
    for item in items { walk_item(item, &mut |site| resolve_call(site, &is_function)); }
}

fn resolve_call(site: Site<'_>, is_function: &impl Fn(&str, &str) -> bool) {
    let Site::Expr(expr) = site else { return };
    let ExprKind::VariantPayload(named, variant, _) = &expr.kind else { return };
    if named.hash.is_some() { return; }
    let name = format!("{}::{variant}", named.name);
    if is_function(&named.name, &name) { to_call(expr, name); }
}

/// Disambiguate calls in a separately parsed live unit or migration against its program.
pub fn resolve_block_module_calls(block: &mut Block, is_function: impl Fn(&str, &str) -> bool) {
    walk_block(block, &mut |site| resolve_call(site, &is_function));
}

/// Rewrite the payload-variant reading `a::b(e)` as the call `name(e)`.
pub(crate) fn to_call(expr: &mut Expr, name: String) {
    let ExprKind::VariantPayload(_, _, value) = std::mem::replace(&mut expr.kind, ExprKind::None) else {
        unreachable!("only a payload variant is rewritten")
    };
    let callee = expr.part(2).unwrap_or(&expr.span).clone();
    expr.parts = Some(Box::new(vec![value.span.clone(), callee]));
    expr.kind = ExprKind::Call(QName { name, member: None }, vec![Arg { mode: Mode::Value, value }]);
}

fn diagnostic(code: &'static str, span: &Span, message: String, details: serde_json::Value) -> Diagnostic {
    let mut d = Diagnostic::error(code, span.clone(), message);
    d.details = details;
    d
}

#[derive(Clone)]
struct Parsed {
    fragments: Vec<Program>,
    /// Imported library name → project index, in first declaration order.
    imports: Vec<(String, usize)>,
}

/// Parse and compose the root project `root` of `units` with every library it imports, directly
/// or transitively (DESIGN.md §10.6.6).
///
/// Modules come first, each once, in depth-first post-order of the import declarations in member
/// order; the root's own declarations follow. An erroneous graph yields diagnostics but no tree.
pub fn parse_modules(units: &[ProjectUnit], root: usize) -> (Option<Program>, Vec<Diagnostic>) {
    let mut graph = Graph { units, parsed: vec![None; units.len()], active: Vec::new(),
        active_position: vec![None; units.len()], order: Vec::new(),
        diagnostics: Vec::new() };
    graph.visit(root);
    if !graph.diagnostics.is_empty() { return (None, graph.diagnostics); }
    let known: BTreeSet<&str> = units.iter().filter_map(|u| u.name.as_deref()).collect();
    let mut composer = Composer::default();
    let mut diagnostics = Vec::new();
    for unit in graph.order.iter().copied().chain([root]) {
        let Parsed { fragments, imports } = graph.parsed[unit].take().expect("visited project is parsed");
        let module = units[unit].name.as_deref();
        let imported: HashSet<&str> = imports.iter().map(|(name, _)| name.as_str()).chain(module).collect();
        let mut fragments = fragments;
        qualify(module, &imported, &known, &mut fragments, units[unit].element_type.is_some(), &mut diagnostics);
        if units[unit].commands && let Some(module) = module && diagnostics.is_empty() {
            match commands::dispatcher(module, &fragments) {
                Ok(dispatch) => fragments.push(dispatch),
                Err(errors) => diagnostics.extend(errors),
            }
        }
        for fragment in fragments { composer.append(fragment); }
    }
    if !diagnostics.is_empty() { return (None, diagnostics); }
    match composer.finish() {
        Some(program) => (Some(program), diagnostics),
        None => (None, diagnostics),
    }
}

struct Graph<'u> {
    units: &'u [ProjectUnit],
    parsed: Vec<Option<Parsed>>,
    active: Vec<(usize, usize)>,
    active_position: Vec<Option<usize>>,
    order: Vec<usize>,
    diagnostics: Vec<Diagnostic>,
}

impl Graph<'_> {
    fn visit(&mut self, root: usize) {
        self.push(root);
        while let Some((unit, next_import)) = self.active.last_mut() {
            let unit = *unit;
            let imports = &self.parsed[unit].as_ref().expect("active project is parsed").imports;
            if let Some(&(_, library)) = imports.get(*next_import) {
                *next_import += 1;
                if self.parsed[library].is_none() {
                    self.push(library);
                }
            } else {
                self.active.pop();
                self.active_position[unit] = None;
                if unit != root { self.order.push(unit); }
            }
        }
    }

    fn push(&mut self, unit: usize) {
        self.active_position[unit] = Some(self.active.len());
        self.active.push((unit, 0));
        let mut fragments = Vec::new();
        let mut errors = false;
        for (label, bytes) in &self.units[unit].members {
            match parse_member(bytes, label, self.units[unit].element_type.as_ref()) {
                (Some(Node { kind: FileKind::Patch(patch), .. }), _) => {
                    self.diagnostics.push(crate::project::patch_member(&patch));
                    errors = true;
                }
                (Some(fragment), _) => fragments.push(fragment),
                (None, diagnostics) => { self.diagnostics.extend(diagnostics); errors = true; }
            }
        }
        let mut imports: Vec<(String, usize)> = Vec::new();
        if !errors {
            let available: Vec<(&str, usize)> = self.units[unit].libraries.iter()
                .filter_map(|&lib| Some((self.units[lib].name.as_deref()?, lib))).collect();
            let mut by_name = HashMap::with_capacity(available.len());
            for &(name, lib) in &available { by_name.entry(name).or_insert(lib); }
            let mut seen = HashSet::new();
            for fragment in &fragments {
                let FileKind::Program(items) = &fragment.kind else { continue };
                for item in items {
                    let ItemKind::Import(name) = &item.kind else { continue };
                    let span = item.diagnostic_span();
                    let Some(&lib) = by_name.get(name.as_str()) else {
                        let names: Vec<&str> = available.iter().map(|(n, _)| *n).collect();
                        self.diagnostics.push(diagnostic("E_IMPORT_MISSING", span,
                            format!("No library named {name} is listed by this project"),
                            json!({"module": name, "available": names})));
                        continue;
                    };
                    if let Some(position) = self.active_position[lib] {
                        let mut cycle: Vec<&str> = self.active[position..].iter()
                            .map(|&(u, _)| self.units[u].name.as_deref().unwrap_or("")).collect();
                        cycle.push(name);
                        self.diagnostics.push(diagnostic("E_IMPORT_CYCLE", span,
                            format!("Importing {name} forms a cycle: {}", cycle.join(" -> ")), json!({"cycle": cycle})));
                        continue;
                    }
                    if seen.insert(lib) { imports.push((name.clone(), lib)); }
                }
            }
        }
        self.parsed[unit] = Some(Parsed { fragments, imports });
    }
}

/// Check the member rules of one module or of the root and qualify a library's names in place.
fn qualify(module: Option<&str>, imported: &HashSet<&str>, known: &BTreeSet<&str>, fragments: &mut [Program],
    specialized: bool, diagnostics: &mut Vec<Diagnostic>)
{
    let mut types = HashSet::new();
    let mut functions = HashSet::new();
    for fragment in fragments.iter() {
        let FileKind::Program(items) = &fragment.kind else { continue };
        for item in items {
            match &item.kind {
                ItemKind::Struct(s) => { types.insert(s.name.clone()); }
                ItemKind::Enum(e) => { types.insert(e.name.clone()); }
                ItemKind::Function(f) if f.signature.name.member.is_none() => { functions.insert(f.signature.name.name.clone()); }
                _ => {}
            }
        }
    }
    let library = module.is_some();
    let in_scope = |name: &str| imported.contains(name);
    let rename = |name: &mut String, local: &HashSet<String>| {
        if let Some(module) = module && local.contains(name.as_str()) { *name = format!("{module}::{name}"); }
    };
    for fragment in fragments.iter_mut() {
        let FileKind::Program(items) = &mut fragment.kind else { continue };
        for item in items.iter_mut() {
            let declared = match &item.kind {
                ItemKind::Struct(s) => Some(("struct", &s.name)),
                ItemKind::Enum(e) => Some(("enum", &e.name)),
                ItemKind::Function(f) => Some(("fn", &f.signature.name.name)),
                _ => None,
            };
            if specialized && matches!(declared, Some(("struct" | "enum", name)) if name == "Element") {
                diagnostics.push(diagnostic("E_DUPLICATE_DEF", item.diagnostic_span(),
                    "Element is the library's type parameter".into(), json!({"module": module, "name": "Element"})));
                continue;
            }
            if let Some((kind, name)) = declared && name.contains("::") {
                diagnostics.push(diagnostic("E_MODULE_ITEM", item.diagnostic_span(),
                    format!("A project member cannot declare the qualified name {name}; a library's name qualifies its declarations"),
                    json!({"module": module, "item": "qualified_name", "kind": kind, "name": name})));
                continue;
            }
            // `m::f(e)` must have one reading: no declaration shares the name of a module in scope.
            if let Some((_, name)) = declared && imported.contains(name.as_str()) {
                diagnostics.push(diagnostic("E_DUPLICATE_DEF", item.diagnostic_span(),
                    format!("{name} is also the name of a module"), json!({"name": name, "module": name})));
                continue;
            }
            if library && let Some(kind) = match &item.kind {
                ItemKind::Cell { .. } => Some("cell"),
                ItemKind::Main(_) => Some("main"),
                ItemKind::Extern(_) => Some("extern"),
                ItemKind::Function(f) if f.signature.name.member.is_some() => Some("cell_function"),
                _ => None,
            } {
                let span = match &item.kind {
                    ItemKind::Main(block) => block.kind.first().map_or(&item.span, |stmt| &stmt.span),
                    _ => item.diagnostic_span(),
                };
                diagnostics.push(diagnostic("E_MODULE_ITEM", span,
                    format!("Library {} cannot contain {}", module.unwrap_or(""), match kind {
                        "cell" => "a cell", "main" => "top-level statements", "extern" => "an extern declaration",
                        _ => "a cell function",
                    }),
                    json!({"module": module, "item": kind})));
                continue;
            }
            match &mut item.kind {
                ItemKind::Struct(s) => rename(&mut s.name, &types),
                ItemKind::Enum(e) => rename(&mut e.name, &types),
                ItemKind::Function(f) if f.signature.name.member.is_none() => rename(&mut f.signature.name.name, &functions),
                _ => {}
            }
            walk_item(item, &mut |site| match site {
                Site::Type(name, span, _) => {
                    if let Some(prefix) = module_of(name) {
                        if !in_scope(prefix) { diagnostics.push(missing(prefix, span, imported)); }
                    } else {
                        rename(name, &types);
                    }
                }
                Site::Expr(expr) => {
                    let span = expr.span.clone();
                    match &mut expr.kind {
                        ExprKind::Call(name, _) if name.member.is_none() => {
                            if let Some(prefix) = module_of(&name.name) {
                                if !in_scope(prefix) { diagnostics.push(missing(prefix, &span, imported)); }
                            } else {
                                rename(&mut name.name, &functions);
                            }
                        }
                        ExprKind::Struct { name, .. } => {
                            if let Some(prefix) = module_of(name) {
                                if !in_scope(prefix) { diagnostics.push(missing(prefix, &span, imported)); }
                            } else {
                                rename(name, &types);
                            }
                        }
                        ExprKind::Variant(named, _) | ExprKind::VariantPayload(named, _, _) => {
                            if let Some(prefix) = module_of(&named.name) {
                                if !in_scope(prefix) { diagnostics.push(missing(prefix, &span, imported)); }
                            } else if types.contains(&named.name) {
                                rename(&mut named.name, &types);
                            } else if named.hash.is_none() && known.contains(named.name.as_str()) {
                                // `module::function(e)`, read as a payload variant by the parser.
                                if !in_scope(&named.name) {
                                    diagnostics.push(missing(&named.name.clone(), &span, imported));
                                } else if let ExprKind::VariantPayload(named, variant, _) = &expr.kind {
                                    let name = format!("{}::{variant}", named.name);
                                    to_call(expr, name);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            });
        }
    }
}

fn missing(module: &str, span: &Span, imported: &HashSet<&str>) -> Diagnostic {
    let mut available: Vec<&str> = imported.iter().copied().collect();
    available.sort_unstable();
    diagnostic("E_IMPORT_MISSING", span, format!("Module {module} is used without import {module};"),
        json!({"module": module, "available": available}))
}

/// Appends fragments in order, carrying unattached comments (end-of-file comments, and those of
/// removed imports) before the next declaration, like [`crate::compose_program`].
#[derive(Default)]
pub(crate) struct Composer {
    items: Vec<Item>,
    carried: Vec<Comment>,
    eof: Option<Span>,
}

impl Composer {
    pub(crate) fn append(&mut self, fragment: Program) {
        self.eof = Some(fragment.span.clone());
        let Node { kind, trivia, .. } = fragment;
        let FileKind::Program(items) = kind else { return };
        for mut item in items {
            if let ItemKind::Import(_) = item.kind {
                self.carried.append(&mut item.trivia.leading);
                self.carried.extend(item.trivia.trailing.take());
                continue;
            }
            if !self.carried.is_empty() {
                self.carried.append(&mut item.trivia.leading);
                item.trivia.leading = take(&mut self.carried);
            }
            self.items.push(item);
        }
        self.carried.extend(trivia.leading);
        self.carried.extend(trivia.end);
    }

    pub(crate) fn finish(self) -> Option<Program> {
        let mut program = Node::new(FileKind::Program(self.items), self.eof?.at_end());
        program.trivia.end = self.carried;
        Some(program)
    }
}

/// Module names of a program: the prefixes of its qualified declarations.
pub fn module_names(items: &[Item]) -> HashMap<String, Span> {
    let mut modules = HashMap::new();
    for item in items {
        let name = match &item.kind {
            ItemKind::Struct(s) => &s.name,
            ItemKind::Enum(e) => &e.name,
            ItemKind::Function(f) => &f.signature.name.name,
            _ => continue,
        };
        if let Some(module) = module_of(name) { modules.entry(module.to_owned()).or_insert_with(|| item.diagnostic_span().clone()); }
    }
    modules
}

/// What a name visited by [`visit_references`] refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reference {
    /// A named type, struct literal, or the enum of a variant expression or pattern.
    Type,
    /// A named type with an explicit base-program hash.
    HistoricalType,
    /// The callee of a function call.
    Function,
}

impl Reference {
    fn ty(historical: bool) -> Self {
        if historical { Self::HistoricalType } else { Self::Type }
    }
}

/// Every type and function name an item refers to, with the span of the referring node.
pub fn visit_references(item: &Item, mut f: impl FnMut(&str, Reference, &Span)) {
    let mut item = item.clone();
    walk_item(&mut item, &mut |site| reference(site, &mut f));
}

/// The same references for the body of a live unit.
pub fn visit_block_references(block: &mut Block, mut f: impl FnMut(&str, Reference, &Span)) {
    walk_block(block, &mut |site| reference(site, &mut f));
}

fn reference(site: Site<'_>, f: &mut impl FnMut(&str, Reference, &Span)) {
    match site {
        Site::Type(name, span, kind) => f(name, kind, span),
        Site::Expr(expr) => match &expr.kind {
            ExprKind::Call(name, _) => match &name.member {
                None => f(&name.name, Reference::Function, &expr.span),
                Some(member) => f(&format!("{}.{member}", name.name), Reference::Function, &expr.span),
            },
            ExprKind::Struct { name, .. } => f(name, Reference::Type, &expr.span),
            ExprKind::Variant(named, _) | ExprKind::VariantPayload(named, _, _) =>
                f(&named.name, Reference::ty(named.hash.is_some()), &expr.span),
            _ => {}
        },
    }
}
