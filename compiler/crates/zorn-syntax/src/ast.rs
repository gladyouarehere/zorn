use serde::{Deserialize, Serialize};

use crate::diag::Span;

/// The two mutually exclusive source-file kinds. `trivia.end` on the file
/// carries comments that have no following declaration.
pub type Program = Node<FileKind>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    Program(Vec<Item>),
    Patch(Patch),
}

/// Equality is structural; locations refer to the spelling that was parsed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node<T> {
    pub kind: T,
    #[serde(skip, default = "wire_span")]
    pub span: Span,
    /// Declaration name, array count, grouped projection name, or the name bound by a `let`,
    /// `for` or `Some(…)` arm, when a diagnostic must identify that token.
    #[serde(skip)]
    pub focus: Option<Box<Span>>,
    /// Source-only edit anchors on function signatures and cell capability lists.
    #[serde(skip)]
    pub cap_locations: Option<Box<CapLocations>>,
    /// Source-only token anchors: parameter names, argument starts and callee, struct-literal
    /// fields and `..`, patch and migration hashes, or variant type, variant and path spans.
    #[serde(skip)]
    pub parts: Option<Box<Vec<Span>>>,
    #[serde(default, skip_serializing_if = "Trivia::is_empty")]
    pub trivia: Trivia,
}

#[derive(Debug, Clone)]
pub struct CapLocations {
    pub names: Vec<Span>,
    /// After `[` in a clause, or after `)` when a function has no clause.
    pub insert: Span,
}

fn wire_span() -> Span {
    Span { file: Default::default(), start: 0, end: 0, line: 1, col: 1, end_line: 1, end_col: 1 }
}

impl<T: PartialEq> PartialEq for Node<T> {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind && self.trivia == other.trivia
    }
}

impl<T: Eq> Eq for Node<T> {}

impl<T> Node<T> {
    pub(crate) fn new(kind: T, span: Span) -> Self {
        Self { kind, span, focus: None, cap_locations: None, parts: None, trivia: Trivia::default() }
    }

    pub fn diagnostic_span(&self) -> &Span { self.focus.as_deref().unwrap_or(&self.span) }

    pub fn part(&self, index: usize) -> Option<&Span> { self.parts.as_deref()?.get(index) }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trivia {
    pub leading: Vec<Comment>,
    pub trailing: Option<Comment>,
    pub end: Vec<Comment>,
}

impl Trivia {
    fn is_empty(&self) -> bool {
        self.leading.is_empty() && self.trailing.is_none() && self.end.is_empty()
    }
}

/// The exact text after the marker, with documentation explicitly tagged so
/// trivia retains both its kind and its original order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Comment {
    Line(#[serde(deserialize_with = "comment_body")] String),
    Doc(#[serde(deserialize_with = "comment_body")] String),
}

fn comment_body<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let body = String::deserialize(d)?;
    if body.contains(['\0', '\n']) {
        return Err(serde::de::Error::custom("comment contains a NUL or line feed"));
    }
    Ok(body)
}

pub type Item = Node<ItemKind>;
pub type Field = Node<(String, Type)>;
pub type Variant = Node<VariantKind>;
pub type CellMember = Node<CellMemberKind>;
pub type Patch = Node<PatchDecl>;
pub type PatchItem = Node<PatchItemKind>;
pub type Type = Node<TypeKind>;
pub type Block = Node<Vec<Stmt>>;
pub type Stmt = Node<StmtKind>;
pub type MatchArm = Node<(Pattern, Box<Block>)>;
pub type Expr = Node<ExprKind>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ItemKind {
    Struct(StructDecl),
    Enum(EnumDecl),
    Cell { name: String, members: Vec<CellMember> },
    Function(Function),
    Extern(Extern),
    /// Top-level statements: the main block of a run-once program (DESIGN.md §10.6.1).
    Main(Block),
    /// `import name;` in a project member: brings library `name` into scope (DESIGN.md §10.6.6).
    /// Composition removes it; it never reaches a checked program.
    Import(String),
}

fn is_false(value: &bool) -> bool { !*value }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructDecl {
    /// `pub` (DESIGN.md §10.6.6): visible outside its module. Absent from `ir/v1` when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub public: bool,
    pub name: String,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnumDecl {
    #[serde(default, skip_serializing_if = "is_false")]
    pub public: bool,
    pub name: String,
    pub variants: Vec<Variant>,
}

/// An enum variant declaration. A unit variant keeps the plain string node of `ir/v1`; a payload
/// variant is `{"name": V, "payload": <type>}` (DESIGN.md §10.6.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum VariantKind {
    Unit(String),
    Payload(Box<PayloadVariant>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayloadVariant {
    pub name: String,
    pub payload: Type,
}

impl VariantKind {
    pub fn name(&self) -> &str {
        match self { Self::Unit(name) => name, Self::Payload(p) => &p.name }
    }

    pub fn payload(&self) -> Option<&Type> {
        match self { Self::Unit(_) => None, Self::Payload(p) => Some(&p.payload) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellMemberKind {
    State(String),
    Caps(Vec<String>),
    Invariant(Expr),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QName {
    pub name: String,
    pub member: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signature {
    pub name: QName,
    pub params: Vec<Param>,
    pub caps: Option<Vec<String>>,
    pub ret: Option<Type>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Function {
    #[serde(default, skip_serializing_if = "is_false")]
    pub public: bool,
    pub signature: Signature,
    pub body: Box<Block>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Extern {
    pub abi: String,
    pub signature: Signature,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Value,
    In,
    InOut,
    Move,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Param {
    pub mode: Mode,
    pub name: String,
    pub ty: Type,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchDecl {
    pub name: String,
    pub base: String,
    pub items: Vec<PatchItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PatchItemKind {
    Struct(StructDecl),
    Enum(EnumDecl),
    Function(Function),
    Extern(Extern),
    Member(CellMemberKind),
    Migrate { old: NamedType, new: String, binding: String, body: Box<Block> },
    Remove(Removal),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Removal {
    Function(QName),
    Struct(String),
    Enum(String),
    Extern(String),
    Invariants,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Primitive {
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    Usize,
    F32,
    F64,
}

impl Primitive {
    /// Every primitive type, in declaration order.
    pub const ALL: [Primitive; 12] = [
        Primitive::Bool, Primitive::I8, Primitive::I16, Primitive::I32, Primitive::I64, Primitive::U8,
        Primitive::U16, Primitive::U32, Primitive::U64, Primitive::Usize, Primitive::F32, Primitive::F64,
    ];

    /// The storage width in bits (`bool` is one byte, `usize` 64 bits).
    pub fn bits(self) -> u32 {
        use Primitive::*;
        match self {
            Bool | I8 | U8 => 8,
            I16 | U16 => 16,
            I32 | U32 | F32 => 32,
            I64 | U64 | Usize | F64 => 64,
        }
    }

    /// A signed integer type.
    pub fn is_signed(self) -> bool {
        matches!(self, Primitive::I8 | Primitive::I16 | Primitive::I32 | Primitive::I64)
    }

    /// A floating-point type.
    pub fn is_float(self) -> bool {
        matches!(self, Primitive::F32 | Primitive::F64)
    }

    /// An integer type, signed or unsigned.
    pub fn is_integer(self) -> bool {
        !matches!(self, Primitive::Bool | Primitive::F32 | Primitive::F64)
    }

    pub fn spelling(self) -> &'static str {
        use Primitive::*;
        match self {
            Bool => "bool", I8 => "i8", I16 => "i16", I32 => "i32", I64 => "i64",
            U8 => "u8", U16 => "u16", U32 => "u32", U64 => "u64", Usize => "usize",
            F32 => "f32", F64 => "f64",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedType {
    pub name: String,
    /// A lowercase prefix without `#`.
    pub hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type_kind", content = "value", rename_all = "snake_case", deny_unknown_fields)]
pub enum TypeKind {
    Primitive(Primitive),
    Str,
    Named(NamedType),
    Array(Box<Type>, IntegerLiteral),
    Arena(Box<Type>),
    Seq(Box<Type>),
    /// The owned growable byte buffer (Linux 1.0, A62).
    Bytes,
    /// Owned, always well-formed UTF-8 text (A79).
    String,
    Handle(Box<Type>),
    Option(Box<Type>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Radix {
    Binary,
    Decimal,
    Hex,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntegerLiteral {
    /// Normalized digits with neither prefix, suffix nor separators. No size
    /// limit is imposed by syntax; the selected type sets the valid range.
    pub digits: String,
    pub radix: Radix,
    pub suffix: Option<Primitive>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FloatLiteral {
    /// Normalized decimal without suffix, including a decimal point or exponent.
    pub decimal: String,
    pub suffix: Option<Primitive>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum StmtKind {
    Let { mutable: bool, name: String, ty: Option<Box<Type>>, value: Box<Expr> },
    Assign { place: Box<Expr>, op: AssignOp, value: Box<Expr> },
    If { cond: Box<Expr>, then: Box<Block>, otherwise: Option<Else> },
    While { cond: Box<Expr>, body: Box<Block> },
    For { name: String, iter: ForIter, body: Box<Block> },
    Match { value: Box<Expr>, arms: Box<Node<Vec<MatchArm>>> },
    Return(Option<Box<Expr>>),
    Break,
    Continue,
    Assert(Box<Expr>),
    Call(Box<Expr>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Else {
    If(Box<Stmt>),
    Block(Box<Block>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForIter {
    Range(Box<Expr>, Box<Expr>),
    Handles(Box<Expr>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "pattern", content = "value", rename_all = "snake_case", deny_unknown_fields)]
pub enum Pattern {
    Variant(NamedType, String),
    /// `Name::V(x)` binds the payload; `Name::V(_)` (`None`) binds nothing (§10.6.3).
    VariantPayload(NamedType, String, Option<String>),
    Some(String),
    None,
    Wildcard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssignOp {
    Set,
    Compound(BinaryOp),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnaryOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinaryOp {
    Or, And, Eq, Ne, Lt, Le, Gt, Ge, BitOr, BitXor, BitAnd, Shl, Shr,
    Add, Sub, Mul, Div, Rem,
}

impl BinaryOp {
    pub(crate) fn precedence(self) -> u8 {
        use BinaryOp::*;
        match self {
            Or => 1, And => 2, Eq | Ne | Lt | Le | Gt | Ge => 3,
            BitOr => 4, BitXor => 5, BitAnd => 6, Shl | Shr => 7,
            Add | Sub => 8, Mul | Div | Rem => 9,
        }
    }

    pub(crate) fn is_comparison(self) -> bool { self.precedence() == 3 }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "expr", content = "value", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExprKind {
    Integer(IntegerLiteral),
    Float(FloatLiteral),
    String(String),
    Bool(bool),
    Name(String),
    Call(QName, Vec<Arg>),
    Variant(NamedType, String),
    /// `Name::V(e)`: a payload variant construction (§10.6.3).
    VariantPayload(NamedType, String, Box<Expr>),
    Struct { name: String, fields: Vec<(String, Expr)>, rest: Option<String> },
    Array(Vec<Expr>),
    Repeat(Box<Expr>, IntegerLiteral),
    /// `[e; _]`: the count is the extent of the concrete array type expected here (§10.3).
    ContextRepeat(Box<Expr>),
    Cast { truncate: bool, ty: Box<Type>, value: Box<Expr> },
    Some(Box<Expr>),
    None,
    Migrate(Box<Expr>),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Move(Box<Expr>),
    Unary(UnaryOp, Box<Expr>),
    Binary(BinaryOp, Box<Expr>, Box<Expr>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arg {
    pub mode: Mode,
    pub value: Box<Expr>,
}
