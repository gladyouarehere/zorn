use std::borrow::Cow;

use crate::{ast::*, diag::Span};

const INDENT: usize = 4;
const LINE_WIDTH: usize = 100;

/// The kind of syntax covered by a span mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanKind {
    Item,
    Patch,
    PatchItem,
    Field,
    Variant,
    CellMember,
    Type,
    Block,
    Statement,
    MatchBody,
    MatchArm,
    Expression,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpanMapping {
    pub kind: SpanKind,
    pub source: Span,
    pub output: Span,
}

/// Node locations in the canonical output, in preorder. Spans start at the
/// first token and end immediately after the last, excluding external trivia.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpanMap {
    pub entries: Vec<SpanMapping>,
}

pub fn fmt_program(ast: &Program) -> String {
    let mut formatter = Formatter::new(false);
    formatter.program(ast);
    formatter.render().text
}

pub fn fmt_program_spanned(ast: &Program) -> (String, SpanMap) {
    let mut formatter = Formatter::new(true);
    formatter.program(ast);
    let output = formatter.render();
    (output.text, output.spans)
}

pub fn fmt_expr(expr: &Expr) -> String {
    let mut formatter = Formatter::new(false);
    formatter.comments(&expr.trivia.leading);
    formatter.expr(expr, 0, false);
    formatter.render().text
}

// A flat width belongs to each wrap group; its children only make independent
// wrap decisions when the parent doesn't fit.
enum Piece<'a> {
    Text(Cow<'a, str>, usize),
    Line,
    Indent,
    Dedent,
    Group {
        end: usize,
        width: usize,
    },
    GroupEnd,
    SoftLine {
        inline: &'static str,
        suffix: &'static str,
    },
    Start(&'a Span, SpanKind),
    End,
}

struct Formatter<'a> {
    pieces: Vec<Piece<'a>>,
    flat_width: usize,
    spanned: bool,
}

impl<'a> Formatter<'a> {
    fn new(spanned: bool) -> Self {
        Self {
            pieces: Vec::new(),
            flat_width: 0,
            spanned,
        }
    }

    fn text(&mut self, text: impl Into<Cow<'a, str>>) {
        let text = text.into();
        if !text.is_empty() {
            let width = text.chars().count();
            self.flat_width += width;
            self.pieces.push(Piece::Text(text, width));
        }
    }

    fn line(&mut self) {
        self.pieces.push(Piece::Line);
    }

    fn mark<T>(&mut self, node: &'a Node<T>, kind: SpanKind, body: impl FnOnce(&mut Self)) {
        if self.spanned {
            self.pieces.push(Piece::Start(&node.span, kind));
        }
        body(self);
        if self.spanned {
            self.pieces.push(Piece::End);
        }
    }

    fn comment(&mut self, comment: &'a Comment) {
        let (marker, text) = match comment {
            Comment::Line(text) => ("//", text),
            Comment::Doc(text) => ("///", text),
        };
        self.text(marker);
        self.text(text.as_str());
        if text.ends_with('\r') {
            // Keep the content CR separate from the CRLF line ending.
            self.text("\r");
        }
    }

    fn comments(&mut self, comments: &'a [Comment]) {
        for comment in comments {
            self.comment(comment);
            self.line();
        }
    }

    fn trailing(&mut self, trivia: &'a Trivia) {
        if let Some(comment) = &trivia.trailing {
            self.text(" ");
            self.comment(comment);
        }
    }

    fn decorated<T>(
        &mut self,
        node: &'a Node<T>,
        kind: SpanKind,
        suffix: &'static str,
        body: impl FnOnce(&mut Self),
    ) {
        self.comments(&node.trivia.leading);
        self.mark(node, kind, body);
        self.text(suffix);
        self.trailing(&node.trivia);
        self.line();
    }

    fn braced<T>(
        &mut self,
        values: &'a [T],
        end: &'a [Comment],
        mut element: impl FnMut(&mut Self, &'a T),
    ) {
        self.text("{");
        if !values.is_empty() || !end.is_empty() {
            self.line();
            self.pieces.push(Piece::Indent);
            for value in values {
                element(self, value);
            }
            self.comments(end);
            self.pieces.push(Piece::Dedent);
        }
        self.text("}");
    }

    fn program(&mut self, program: &'a Program) {
        match &program.kind {
            FileKind::Program(items) => {
                for (i, item) in items.iter().enumerate() {
                    if i != 0 {
                        self.line();
                    }
                    if let ItemKind::Main(block) = &item.kind {
                        // Top-level statements at column 1, one per line (DESIGN.md §10.6.1).
                        self.comments(&item.trivia.leading);
                        self.mark(item, SpanKind::Item, |f| f.mark(block, SpanKind::Block, |f| {
                            for stmt in &block.kind {
                                f.decorated(stmt, SpanKind::Statement, "", |f| f.stmt(stmt));
                            }
                            f.comments(&block.trivia.end);
                        }));
                        continue;
                    }
                    self.decorated(item, SpanKind::Item, "", |f| match &item.kind {
                        ItemKind::Struct(decl) => f.struct_decl(decl, &item.trivia.end),
                        ItemKind::Enum(decl) => f.enum_decl(decl, &item.trivia.end),
                        ItemKind::Cell { name, members } => {
                            f.text("cell ");
                            f.text(name.as_str());
                            f.text(" ");
                            f.braced(members, &item.trivia.end, |f, member| {
                                f.decorated(member, SpanKind::CellMember, "", |f| {
                                    f.member(&member.kind);
                                });
                            });
                        }
                        ItemKind::Function(function) => f.function(function),
                        ItemKind::Extern(decl) => f.extern_decl(decl),
                        ItemKind::Import(name) => {
                            f.text("import ");
                            f.text(name.as_str());
                            f.text(";");
                        }
                        ItemKind::Main(_) => {}
                    });
                }
            }
            FileKind::Patch(patch) => self.decorated(patch, SpanKind::Patch, "", |f| {
                f.text("patch ");
                f.text(patch.kind.name.as_str());
                f.text(" base #");
                f.text(patch.kind.base.as_str());
                f.text(" ");
                let mut previous_member: Option<bool> = None;
                f.braced(&patch.kind.items, &patch.trivia.end, |f, item| {
                    let member = matches!(&item.kind, PatchItemKind::Member(_));
                    if let Some(previous) = previous_member {
                        if !previous || !member {
                            f.line();
                        }
                    }
                    previous_member = Some(member);
                    f.decorated(item, SpanKind::PatchItem, "", |f| f.patch_item(item));
                });
            }),
        }
        self.comments(&program.trivia.end);
    }

    fn struct_decl(&mut self, decl: &'a StructDecl, end: &'a [Comment]) {
        if decl.public { self.text("pub "); }
        self.text("struct ");
        self.text(decl.name.as_str());
        self.text(" ");
        self.braced(&decl.fields, end, |f, field| {
            f.decorated(field, SpanKind::Field, ",", |f| {
                f.text(field.kind.0.as_str());
                f.text(": ");
                f.ty(&field.kind.1);
            });
        });
    }

    fn enum_decl(&mut self, decl: &'a EnumDecl, end: &'a [Comment]) {
        if decl.public { self.text("pub "); }
        self.text("enum ");
        self.text(decl.name.as_str());
        self.text(" ");
        self.braced(&decl.variants, end, |f, variant| {
            f.decorated(variant, SpanKind::Variant, ",", |f| {
                f.text(variant.kind.name());
                if let Some(payload) = variant.kind.payload() {
                    f.text("(");
                    f.ty(payload);
                    f.text(")");
                }
            });
        });
    }

    fn member(&mut self, member: &'a CellMemberKind) {
        match member {
            CellMemberKind::State(name) => {
                self.text("state: ");
                self.text(name.as_str());
            }
            CellMemberKind::Caps(caps) => {
                self.text("caps: ");
                self.caps(caps);
            }
            CellMemberKind::Invariant(expr) => {
                self.text("invariant: ");
                self.expr(expr, 0, false);
            }
        }
        self.text(";");
    }

    fn patch_item(&mut self, item: &'a PatchItem) {
        match &item.kind {
            PatchItemKind::Struct(decl) => self.struct_decl(decl, &item.trivia.end),
            PatchItemKind::Enum(decl) => self.enum_decl(decl, &item.trivia.end),
            PatchItemKind::Function(function) => self.function(function),
            PatchItemKind::Extern(decl) => self.extern_decl(decl),
            PatchItemKind::Member(member) => self.member(member),
            PatchItemKind::Migrate {
                old,
                new,
                binding,
                body,
            } => {
                self.text("migrate ");
                self.named_type(old);
                self.text(" -> ");
                self.text(new.as_str());
                self.text(" (");
                self.text(binding.as_str());
                self.text(") ");
                self.block(body);
            }
            PatchItemKind::Remove(removal) => {
                self.text("remove ");
                match removal {
                    Removal::Function(name) => {
                        self.text("fn ");
                        self.qname(name);
                    }
                    Removal::Struct(name) => {
                        self.text("struct ");
                        self.text(name.as_str());
                    }
                    Removal::Enum(name) => {
                        self.text("enum ");
                        self.text(name.as_str());
                    }
                    Removal::Extern(name) => {
                        self.text("extern ");
                        self.text(name.as_str());
                    }
                    Removal::Invariants => self.text("invariants"),
                }
                self.text(";");
            }
        }
    }

    fn function(&mut self, function: &'a Function) {
        if function.public { self.text("pub "); }
        self.signature(&function.signature);
        self.text(" ");
        self.block(&function.body);
    }

    fn extern_decl(&mut self, decl: &'a Extern) {
        self.text("extern ");
        self.string(&decl.abi);
        self.text(" ");
        self.signature(&decl.signature);
        self.text(";");
    }

    fn signature(&mut self, signature: &'a Signature) {
        self.text("fn ");
        self.qname(&signature.name);
        self.text("(");
        for (i, param) in signature.params.iter().enumerate() {
            if i != 0 {
                self.text(", ");
            }
            self.mode(param.mode);
            self.text(param.name.as_str());
            self.text(": ");
            self.ty(&param.ty);
        }
        self.text(")");
        if let Some(caps) = &signature.caps {
            self.text(" caps ");
            self.caps(caps);
        }
        self.text(" -> ");
        match &signature.ret {
            Some(ty) => self.ty(ty),
            None => self.text("void"),
        }
    }

    fn qname(&mut self, name: &'a QName) {
        self.text(name.name.as_str());
        if let Some(member) = &name.member {
            self.text(".");
            self.text(member.as_str());
        }
    }

    fn mode(&mut self, mode: Mode) {
        self.text(match mode {
            Mode::Value => "",
            Mode::In => "in ",
            Mode::InOut => "inout ",
            Mode::Move => "move ",
        });
    }

    fn caps(&mut self, caps: &'a [String]) {
        self.text("[");
        for (i, cap) in caps.iter().enumerate() {
            if i != 0 {
                self.text(", ");
            }
            self.text(cap.as_str());
        }
        self.text("]");
    }

    fn ty(&mut self, ty: &'a Type) {
        self.mark(ty, SpanKind::Type, |f| match &ty.kind {
            TypeKind::Primitive(primitive) => f.text(primitive.spelling()),
            TypeKind::Str => f.text("str"),
            TypeKind::Bytes => f.text("Bytes"),
            TypeKind::String => f.text("String"),
            TypeKind::Named(name) => f.named_type(name),
            TypeKind::Array(element, len) => {
                f.text("[");
                f.ty(element);
                f.text("; ");
                f.integer(len);
                f.text("]");
            }
            TypeKind::Arena(element) => f.generic("Arena<", element),
            TypeKind::Seq(element) => f.generic("Seq<", element),
            TypeKind::Handle(element) => f.generic("Handle<", element),
            TypeKind::Option(element) => f.generic("Option<", element),
        });
    }

    fn generic(&mut self, open: &'static str, element: &'a Type) {
        self.text(open);
        self.ty(element);
        self.text(">");
    }

    fn named_type(&mut self, name: &'a NamedType) {
        self.text(name.name.as_str());
        if let Some(hash) = &name.hash {
            self.text("#");
            self.text(hash.as_str());
        }
    }

    fn variant(&mut self, name: &'a NamedType, variant: &'a str) {
        self.named_type(name);
        self.text("::");
        self.text(variant);
    }

    fn block(&mut self, block: &'a Block) {
        self.mark(block, SpanKind::Block, |f| {
            f.braced(&block.kind, &block.trivia.end, |f, stmt| {
                f.decorated(stmt, SpanKind::Statement, "", |f| f.stmt(stmt));
            });
        });
    }

    fn stmt(&mut self, stmt: &'a Stmt) {
        match &stmt.kind {
            StmtKind::Let {
                mutable,
                name,
                ty,
                value,
            } => {
                self.text(if *mutable { "let mut " } else { "let " });
                self.text(name.as_str());
                if let Some(ty) = ty {
                    self.text(": ");
                    self.ty(ty);
                }
                self.text(" = ");
                self.expr(value, 0, false);
                self.text(";");
            }
            StmtKind::Assign { place, op, value } => {
                self.expr(place, 0, false);
                self.text(" ");
                if let AssignOp::Compound(op) = op {
                    self.text(binary(*op));
                }
                self.text("= ");
                self.expr(value, 0, false);
                self.text(";");
            }
            StmtKind::If {
                cond,
                then,
                otherwise,
            } => {
                self.text("if ");
                self.expr(cond, 0, true);
                self.text(" ");
                self.block(then);
                if let Some(otherwise) = otherwise {
                    self.text(" else");
                    match otherwise {
                        Else::If(next) => {
                            if next.trivia.leading.is_empty() {
                                self.text(" ");
                            } else {
                                self.line();
                                self.comments(&next.trivia.leading);
                            }
                            self.mark(next.as_ref(), SpanKind::Statement, |f| f.stmt(next));
                            self.trailing(&next.trivia);
                        }
                        Else::Block(block) => {
                            self.text(" ");
                            self.block(block);
                        }
                    }
                }
            }
            StmtKind::While { cond, body } => {
                self.text("while ");
                self.expr(cond, 0, true);
                self.text(" ");
                self.block(body);
            }
            StmtKind::For { name, iter, body } => {
                self.text("for ");
                self.text(name.as_str());
                self.text(" in ");
                match iter {
                    ForIter::Range(lo, hi) => {
                        self.expr(lo, 0, true);
                        self.text("..");
                        self.expr(hi, 0, true);
                    }
                    ForIter::Handles(place) => {
                        self.text("handles(in ");
                        self.expr(place, 0, false);
                        self.text(")");
                    }
                }
                self.text(" ");
                self.block(body);
            }
            StmtKind::Match { value, arms } => {
                self.text("match ");
                self.expr(value, 0, true);
                self.text(" ");
                self.mark(arms, SpanKind::MatchBody, |f| {
                    f.braced(&arms.kind, &arms.trivia.end, |f, arm| {
                        f.decorated(arm, SpanKind::MatchArm, ",", |f| {
                            f.pattern(&arm.kind.0);
                            f.text(" => ");
                            f.block(&arm.kind.1);
                        });
                    });
                });
            }
            StmtKind::Return(value) => {
                self.text("return");
                if let Some(value) = value {
                    self.text(" ");
                    self.expr(value, 0, false);
                }
                self.text(";");
            }
            StmtKind::Break => self.text("break;"),
            StmtKind::Continue => self.text("continue;"),
            StmtKind::Assert(expr) => {
                self.text("assert ");
                self.expr(expr, 0, false);
                self.text(";");
            }
            StmtKind::Call(expr) => {
                if let ExprKind::Call(name, args) = &expr.kind {
                    // A singleton module call needs a comma to distinguish it from a payload constructor.
                    let tail = if name.name.contains("::") && matches!(args.as_slice(), [Arg { mode: Mode::Value, .. }]) { "," } else { "" };
                    self.mark(expr, SpanKind::Expression, |f| f.call(name, args, tail));
                } else {
                    self.expr(expr, 0, false);
                }
                self.text(";");
            }
        }
    }

    fn pattern(&mut self, pattern: &'a Pattern) {
        match pattern {
            Pattern::Variant(name, variant) => self.variant(name, variant),
            Pattern::VariantPayload(name, variant, binder) => {
                self.variant(name, variant);
                self.text("(");
                self.text(binder.as_deref().unwrap_or("_"));
                self.text(")");
            }
            Pattern::Some(binding) => {
                self.text("Some(");
                self.text(binding.as_str());
                self.text(")");
            }
            Pattern::None => self.text("None"),
            Pattern::Wildcard => self.text("_"),
        }
    }

    fn integer(&mut self, integer: &'a IntegerLiteral) {
        self.text(match integer.radix {
            Radix::Binary => "0b",
            Radix::Decimal => "",
            Radix::Hex => "0x",
        });
        self.text(integer.digits.as_str());
        if let Some(suffix) = integer.suffix {
            self.text(suffix.spelling());
        }
    }

    fn string(&mut self, value: &'a str) {
        self.text("\"");
        let mut start = 0;
        for (i, ch) in value.char_indices() {
            let escape = match ch {
                '\n' => "\\n",
                '\r' => "\\r",
                '\t' => "\\t",
                '\0' => "\\0",
                '\\' => "\\\\",
                '"' => "\\\"",
                c if c.is_control() => {
                    self.text(&value[start..i]);
                    self.text(format!("\\u{{{:x}}}", c as u32));
                    start = i + c.len_utf8();
                    continue;
                }
                _ => continue,
            };
            self.text(&value[start..i]);
            self.text(escape);
            start = i + ch.len_utf8();
        }
        self.text(&value[start..]);
        self.text("\"");
    }

    fn expr(&mut self, expr: &'a Expr, min: u8, condition: bool) {
        let precedence = match expr.kind {
            ExprKind::Binary(op, ..) => op.precedence(),
            ExprKind::Move(_) | ExprKind::Unary(..) => 10,
            _ => 11,
        };
        let parens = precedence < min || condition && matches!(expr.kind, ExprKind::Struct { .. });
        self.mark(expr, SpanKind::Expression, |f| {
            if parens {
                f.text("(");
            }
            f.expr_inner(expr, condition && !parens);
            if parens {
                f.text(")");
            }
        });
    }

    fn expr_inner(&mut self, expr: &'a Expr, condition: bool) {
        match &expr.kind {
            ExprKind::Integer(value) => self.integer(value),
            ExprKind::Float(value) => {
                self.text(value.decimal.as_str());
                if let Some(suffix) = value.suffix {
                    self.text(suffix.spelling());
                }
            }
            ExprKind::String(value) => self.string(value),
            ExprKind::Bool(value) => self.text(if *value { "true" } else { "false" }),
            ExprKind::Name(name) => self.text(name.as_str()),
            ExprKind::Call(name, args) => self.call(name, args, ""),
            ExprKind::Variant(name, variant) => self.variant(name, variant),
            ExprKind::VariantPayload(name, variant, value) => {
                self.variant(name, variant);
                self.text("(");
                self.expr(value, 0, false);
                self.text(")");
            }
            ExprKind::Struct { name, fields, rest } => {
                self.text(name.as_str());
                self.text(" {");
                self.list(fields, "}", (" ", " "), rest.as_deref(), |f, (name, value)| {
                    f.text(name.as_str());
                    f.text(": ");
                    f.expr(value, 0, false);
                });
            }
            ExprKind::Array(values) => {
                self.text("[");
                self.list(values, "]", ("", ""), None, |f, value| f.expr(value, 0, false));
            }
            ExprKind::Repeat(value, len) => {
                self.text("[");
                self.expr(value, 0, false);
                self.text("; ");
                self.integer(len);
                self.text("]");
            }
            ExprKind::ContextRepeat(value) => {
                self.text("[");
                self.expr(value, 0, false);
                self.text("; _]");
            }
            ExprKind::Cast {
                truncate,
                ty,
                value,
            } => {
                self.text(if *truncate { "truncate<" } else { "cast<" });
                self.ty(ty);
                self.text(">(");
                self.expr(value, 0, false);
                self.text(")");
            }
            ExprKind::Some(value) => {
                self.text("Some(");
                self.expr(value, 0, false);
                self.text(")");
            }
            ExprKind::None => self.text("None"),
            ExprKind::Migrate(place) => {
                self.text("migrate(in ");
                self.expr(place, 0, false);
                self.text(")");
            }
            ExprKind::Field(base, name) => {
                self.expr(base, 11, condition);
                self.text(".");
                self.text(name.as_str());
            }
            ExprKind::Index(base, index) => {
                self.expr(base, 11, condition);
                self.text("[");
                self.expr(index, 0, false);
                self.text("]");
            }
            ExprKind::Move(place) => {
                self.text("move ");
                self.expr(place, 11, condition);
            }
            ExprKind::Unary(op, value) => {
                self.text(match op {
                    UnaryOp::Neg if matches!(value.kind, ExprKind::Unary(UnaryOp::Neg, _)) => "- ",
                    UnaryOp::Neg => "-",
                    UnaryOp::Not => "!",
                    UnaryOp::BitNot => "~",
                });
                self.expr(value, 10, condition);
            }
            ExprKind::Binary(op, left, right) => {
                let precedence = op.precedence();
                self.expr(left, precedence + u8::from(op.is_comparison()), condition);
                self.text(" ");
                self.text(binary(*op));
                self.text(" ");
                self.expr(right, precedence + 1, condition);
            }
        }
    }

    fn call(&mut self, name: &'a QName, args: &'a [Arg], tail: &'static str) {
        self.qname(name);
        self.text("(");
        self.list(args, ")", ("", tail), None, |f, arg| {
            f.mode(arg.mode);
            f.expr(&arg.value, 0, false);
        });
    }

    fn soft_line(&mut self, inline: &'static str, suffix: &'static str) {
        self.flat_width += inline.len();
        self.pieces.push(Piece::SoftLine { inline, suffix });
    }

    fn list<T>(
        &mut self,
        values: &'a [T],
        close: &'static str,
        padding: (&'static str, &'static str),
        rest: Option<&'a str>,
        mut element: impl FnMut(&mut Self, &'a T),
    ) {
        if values.is_empty() && rest.is_none() {
            self.text(close);
            return;
        }

        let begin = self.pieces.len();
        let start = self.flat_width;
        self.pieces.push(Piece::Group { end: 0, width: 0 });
        self.pieces.push(Piece::Indent);
        self.soft_line(padding.0, "");
        for (i, value) in values.iter().enumerate() {
            if i != 0 {
                self.soft_line(", ", ",");
            }
            element(self, value);
        }
        if let Some(rest) = rest {
            if !values.is_empty() {
                self.soft_line(", ", ",");
            }
            self.text("..");
            self.text(rest);
        }
        self.pieces.push(Piece::Dedent);
        // Unlike regular elements, struct update syntax allows no comma after `..old`.
        self.soft_line(padding.1, if rest.is_some() { "" } else { "," });
        self.text(close);
        self.pieces[begin] = Piece::Group {
            end: self.pieces.len(),
            width: self.flat_width - start,
        };
        self.pieces.push(Piece::GroupEnd);
    }

    fn render(self) -> Output {
        let mut output = Output::new();
        let mut groups = Vec::new();
        let mut open_spans = Vec::new();
        for piece in &self.pieces {
            let flat = groups.last() == Some(&true);
            match piece {
                Piece::Text(text, width) => output.write(text, *width),
                Piece::Line => output.line(),
                Piece::Indent if !flat => output.indent += INDENT,
                Piece::Dedent if !flat => output.indent -= INDENT,
                Piece::Indent | Piece::Dedent => {}
                Piece::Group { end, width } => {
                    let fits = flat || output.fits(*width, &self.pieces[end + 1..]);
                    groups.push(fits);
                }
                Piece::GroupEnd => {
                    groups.pop();
                }
                Piece::SoftLine { inline, suffix } => {
                    if flat {
                        output.write(inline, inline.len());
                    } else {
                        output.write(suffix, suffix.len());
                        output.line();
                    }
                }
                Piece::Start(source, kind) => open_spans.push(output.start(source, *kind)),
                Piece::End => output.end(open_spans.pop().expect("balanced span markers")),
            }
        }
        output
    }
}

struct Output {
    text: String,
    spans: SpanMap,
    indent: usize,
    line: usize,
    col: usize,
}

impl Output {
    fn new() -> Self {
        Self {
            text: String::new(),
            spans: SpanMap::default(),
            indent: 0,
            line: 1,
            col: 1,
        }
    }

    fn line(&mut self) {
        self.text.push('\n');
        self.line += 1;
        self.col = 1;
    }

    fn padding(&self) -> usize {
        if self.col == 1 { self.indent } else { 0 }
    }

    fn write(&mut self, text: &str, width: usize) {
        if !text.is_empty() {
            let padding = self.padding();
            self.text.extend(std::iter::repeat_n(' ', padding));
            self.text.push_str(text);
            self.col += padding + width;
        }
    }

    fn fits(&self, width: usize, suffix: &[Piece<'_>]) -> bool {
        let mut width = self.col - 1 + self.padding() + width;
        // Count fixed suffixes until a newline or the next independent wrap.
        for piece in suffix {
            match piece {
                Piece::Text(_, columns) => width += columns,
                Piece::SoftLine { suffix, .. } => {
                    width += suffix.len();
                    break;
                }
                Piece::Line | Piece::Group { .. } => break,
                _ => {}
            }
        }
        width <= LINE_WIDTH
    }

    fn start(&mut self, source: &Span, kind: SpanKind) -> usize {
        let padding = self.padding();
        let start = self.text.len() + padding;
        let col = self.col + padding;
        let index = self.spans.entries.len();
        self.spans.entries.push(SpanMapping {
            kind,
            source: source.clone(),
            output: Span {
                file: source.file.clone(),
                start,
                end: start,
                line: self.line,
                col,
                end_line: self.line,
                end_col: col,
            },
        });
        index
    }

    fn end(&mut self, index: usize) {
        let span = &mut self.spans.entries[index].output;
        span.end = self.text.len();
        span.end_line = self.line;
        span.end_col = self.col;
    }
}

fn binary(op: BinaryOp) -> &'static str {
    use BinaryOp::*;
    match op {
        Or => "||",
        And => "&&",
        Eq => "==",
        Ne => "!=",
        Lt => "<",
        Le => "<=",
        Gt => ">",
        Ge => ">=",
        BitOr => "|",
        BitXor => "^",
        BitAnd => "&",
        Shl => "<<",
        Shr => ">>",
        Add => "+",
        Sub => "-",
        Mul => "*",
        Div => "/",
        Rem => "%",
    }
}
