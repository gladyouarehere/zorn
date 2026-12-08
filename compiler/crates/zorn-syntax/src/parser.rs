use std::mem::{discriminant, replace, take};

use crate::ast::*;
use crate::diag::{Diagnostic, Span};
use crate::lexer::{Token, TokenKind, lex};
use TokenKind as K;

type Parsed<T> = Result<T, ()>;
const MAX_DEPTH: usize = 128;
const MAX_DISPATCH_ARMS: usize = 64;
const MAX_DISPATCH_PARAMS: usize = 32;
const MAX_DISPATCH_PARAM_NAME_BYTES: usize = 256;

/// Parse a complete program or a single patch. An erroneous file yields diagnostics but no tree.
pub fn parse_program(src: impl AsRef<[u8]>, file: &str) -> (Option<Program>, Vec<Diagnostic>) {
    parse_member(src.as_ref(), file, None)
}

/// Bind only type annotations; value names, fields, comments and string literals are untouched.
pub(crate) fn parse_member(src: &[u8], file: &str, element: Option<&TypeKind>) -> (Option<Program>, Vec<Diagnostic>) {
    parse(src, file, |parser| {
        parser.element = element.cloned();
        Ok(parser.program())
    })
}

/// Parse one expression, as used by `eval`.
pub fn parse_expr(src: impl AsRef<[u8]>, file: &str) -> (Option<Expr>, Vec<Diagnostic>) {
    parse(src.as_ref(), file, |parser| {
        let mut expr = parser.expression()?;
        parser.expect(K::Eof, "end of input")?;
        expr.trivia.leading = take(&mut parser.loose);
        Ok(*expr)
    })
}

/// Parse unbraced statements, as used by `exec`; the returned block is synthetic.
pub fn parse_stmts(src: impl AsRef<[u8]>, file: &str) -> (Option<Block>, Vec<Diagnostic>) {
    parse(src.as_ref(), file, |parser| {
        let stmts = parser.statements(0);
        let mut unit = Node::new(stmts, parser.file_span());
        unit.trivia.end = parser.take_comments();
        parser.expect(K::Eof, "end of input")?;
        Ok(unit)
    })
}

/// Parse exactly one type, without a surrounding declaration.
pub fn parse_type(src: impl AsRef<[u8]>, file: &str) -> (Option<Type>, Vec<Diagnostic>) {
    parse(src.as_ref(), file, |parser| {
        let ty = parser.ty(1)?;
        parser.expect(K::Eof, "end of input")?;
        Ok(*ty)
    })
}

fn parse<T>(src: &[u8], file: &str, run: impl FnOnce(&mut Parser<'_>) -> Parsed<T>) -> (Option<T>, Vec<Diagnostic>) {
    let (tokens, errors) = lex(src, file);
    if tokens.is_empty() {
        return (None, errors);
    }
    let mut parser = Parser::new(src, tokens);
    parser.errors = errors;
    let result = run(&mut parser).ok();
    let mut errors = parser.errors;
    errors.sort_by_key(|diag| diag.span.start);
    errors.dedup();
    (if errors.is_empty() { result } else { None }, errors)
}

struct Entry {
    token: Token,
    comments: Vec<(Span, Comment)>,
}

struct Parser<'s> {
    src: &'s [u8],
    tokens: Vec<Entry>,
    idx: usize,
    last: Span,
    loose: Vec<Comment>,
    errors: Vec<Diagnostic>,
    element: Option<TypeKind>,
    /// Name locations of the signature being parsed.
    params: Vec<Span>,
    /// Name location of the binding introduced by the statement or pattern just parsed.
    binding: Option<Span>,
}

struct NodeStart {
    span: Span,
    leading: Vec<Comment>,
    loose: usize,
}

impl<'s> Parser<'s> {
    fn new(src: &'s [u8], tokens: Vec<Token>) -> Self {
        let mut comments = Vec::new();
        let tokens: Vec<_> = tokens.into_iter().filter_map(|token| {
            if let K::Comment(comment) = token.kind {
                comments.push((token.span, comment));
                None
            } else {
                Some(Entry { token, comments: take(&mut comments) })
            }
        }).collect();
        let last = tokens[0].token.span.at_start();
        Self { src, tokens, idx: 0, last, loose: Vec::new(), errors: Vec::new(), element: None, params: Vec::new(), binding: None }
    }

    fn file_span(&self) -> Span {
        Span { start: 0, line: 1, col: 1, ..self.tokens[self.tokens.len() - 1].token.span.clone() }
    }

    fn peek(&self) -> &K { &self.tokens[self.idx].token.kind }
    fn span(&self) -> &Span { &self.tokens[self.idx].token.span }

    fn nth(&self, n: usize) -> &K {
        self.tokens.get(self.idx + n).map_or(&K::Eof, |entry| &entry.token.kind)
    }

    fn at(&self, kind: &K) -> bool { discriminant(self.peek()) == discriminant(kind) }
    fn word(&self, word: &str) -> bool { matches!(self.peek(), K::Ident(s) if s == word) }

    fn bump(&mut self) -> K {
        let entry = &mut self.tokens[self.idx];
        self.loose.extend(take(&mut entry.comments).into_iter().map(|(_, c)| c));
        std::mem::swap(&mut self.last, &mut entry.token.span);
        if matches!(entry.token.kind, K::Eof) {
            entry.token.span = self.last.clone();
            K::Eof
        } else {
            self.idx += 1;
            replace(&mut entry.token.kind, K::Eof)
        }
    }

    fn eat(&mut self, kind: K) -> bool {
        if self.at(&kind) { self.bump(); true } else { false }
    }

    fn expect(&mut self, kind: K, label: &'static str) -> Parsed<()> {
        if self.eat(kind) { Ok(()) } else { self.unexpected(&[label]) }
    }

    fn unexpected<T>(&mut self, expected: &[&str]) -> Parsed<T> {
        if self.at(&K::Invalid) { return Err(()); }
        let span = self.span().clone();
        let found = if self.at(&K::Eof) { "end of input".into() } else {
            String::from_utf8_lossy(&self.src[span.start..span.end])
        };
        let mut diag = Diagnostic::error("E_PARSE_UNEXPECTED_TOKEN", span.clone(),
            format!("Expected {}, found {found}", expected.join(" or ")));
        diag.details = serde_json::json!({"expected": expected, "found": found});
        self.errors.push(diag);
        Err(())
    }

    fn report(&mut self, code: &'static str, span: Span, message: &str) {
        self.errors.push(Diagnostic::error(code, span, message));
    }

    fn depth(&mut self, depth: usize, span: Span) -> Parsed<()> {
        if depth <= MAX_DEPTH { return Ok(()); }
        self.report("E_PARSE_TOO_DEEP", span, "Nesting is limited to 128 levels");
        Err(())
    }

    fn take_comments(&mut self) -> Vec<Comment> {
        take(&mut self.tokens[self.idx].comments).into_iter().map(|(_, c)| c).collect()
    }

    fn trailing(&mut self, line: usize) -> Option<Comment> {
        let comments = &mut self.tokens[self.idx].comments;
        if comments.first().is_some_and(|(span, _)| span.line == line) {
            Some(comments.remove(0).1)
        } else {
            None
        }
    }

    fn start_node(&mut self) -> NodeStart {
        NodeStart { span: self.span().clone(), leading: self.take_comments(), loose: self.loose.len() }
    }

    fn finish_node<T>(&mut self, mut start: NodeStart, kind: T, end: Vec<Comment>) -> Node<T> {
        start.leading.extend(self.loose.drain(start.loose..));
        let trailing = self.trailing(self.last.end_line);
        Node { kind, span: start.span.through(&self.last), focus: None, cap_locations: None, parts: None, trivia: Trivia { leading: start.leading, trailing, end } }
    }

    fn comma_node<T>(&mut self, start: NodeStart, kind: T) -> (Node<T>, bool) {
        let span = start.span.through(&self.last);
        let trailing = self.trailing(span.end_line);
        let comma = self.eat(K::Comma);
        let trailing = trailing.or_else(|| self.trailing(self.last.end_line));
        (Node { kind, span, focus: None, cap_locations: None, parts: None, trivia: Trivia { leading: start.leading, trailing, end: Vec::new() } }, comma)
    }

    fn ident(&mut self) -> Parsed<String> {
        if matches!(self.peek(), K::Ident(_)) && let K::Ident(s) = self.bump() { return Ok(s); }
        self.unexpected(&["identifier"])
    }

    fn hash(&mut self) -> Parsed<String> {
        if matches!(self.peek(), K::Hash(_)) && let K::Hash(s) = self.bump() { return Ok(s); }
        self.unexpected(&["hash prefix"])
    }

    fn integer(&mut self) -> Parsed<IntegerLiteral> {
        if matches!(self.peek(), K::Integer(_)) && let K::Integer(n) = self.bump() { return Ok(n); }
        self.unexpected(&["integer literal"])
    }

    fn string(&mut self) -> Parsed<String> {
        if matches!(self.peek(), K::String(_)) && let K::String(s) = self.bump() { return Ok(s); }
        self.unexpected(&["string literal"])
    }

    /// A declaration or type name: `name` or the module-qualified `module::name` (§10.6.6).
    fn decl_name(&mut self) -> Parsed<String> {
        let name = self.ident()?;
        if !matches!((self.peek(), self.nth(1)), (K::ColonColon, K::Ident(_))) { return Ok(name); }
        self.bump();
        Ok(format!("{name}::{}", self.ident()?))
    }

    fn named_type(&mut self) -> Parsed<NamedType> {
        let name = self.decl_name()?;
        let hash = if matches!(self.peek(), K::Hash(_)) { Some(self.hash()?) } else { None };
        Ok(NamedType { name, hash })
    }

    fn qname(&mut self, qualified: bool) -> Parsed<QName> {
        if qualified && matches!((self.nth(1), self.nth(2)), (K::ColonColon, K::Ident(_))) {
            return Ok(QName { name: self.decl_name()?, member: None });
        }
        let name = self.ident()?;
        let member = if qualified && self.eat(K::Dot) { Some(self.ident()?) } else { None };
        Ok(QName { name, member })
    }

    fn list<T>(&mut self, close: K, mut element: impl FnMut(&mut Self) -> Parsed<T>) -> Parsed<Vec<T>> {
        let mut entries = Vec::new();
        while !self.at(&close) {
            entries.push(element(self)?);
            if !self.eat(K::Comma) { break; }
        }
        Ok(entries)
    }

    fn item_start(&self) -> bool {
        matches!(self.peek(), K::Struct | K::Enum | K::Cell | K::Fn | K::Extern | K::Patch)
            || self.public_start() || self.import_start()
    }

    /// The contextual `pub` before a struct, enum or function declaration (§10.6.6).
    fn public_start(&self) -> bool {
        self.word("pub") && matches!(self.nth(1), K::Struct | K::Enum | K::Fn)
    }

    /// The contextual `import name;` declaration of a project member (§10.6.6).
    fn import_start(&self) -> bool {
        self.word("import") && matches!((self.nth(1), self.nth(2)), (K::Ident(_), K::Semicolon))
    }

    /// A token that begins a statement; anything else at top level is reported as before.
    fn statement_start(&self) -> bool {
        matches!(self.peek(), K::Let | K::If | K::While | K::For | K::Match | K::Return | K::Break | K::Continue
            | K::Assert | K::UpdatePoint | K::Ident(_))
    }

    fn program(&mut self) -> Program {
        let mut items = Vec::new();
        let mut patch = None;
        let mut first_is_patch = None;
        while !self.at(&K::Eof) {
            let start = self.idx;
            let is_patch = self.at(&K::Patch);
            if self.item_start() {
                if first_is_patch.is_some_and(|first| first || is_patch) {
                    self.report("E_FILE_KIND", self.span().clone(), "A file contains program items or one patch, not both");
                }
                first_is_patch.get_or_insert(is_patch);
            }
            if !is_patch && !self.public_start() && !self.import_start() && self.statement_start() {
                // Top-level statements: one main-block item per run (DESIGN.md §10.6.1).
                if first_is_patch == Some(true) {
                    self.report("E_FILE_KIND", self.span().clone(), "A file contains program items or one patch, not both");
                }
                first_is_patch.get_or_insert(false);
                let span = self.span().clone();
                let stmts = self.statements(1);
                if !stmts.is_empty() {
                    let block = Node::new(stmts, span.through(&self.last));
                    items.push(Node::new(ItemKind::Main(block), span.through(&self.last)));
                }
                if self.idx == start { self.bump(); }
                continue;
            }
            let ok = if is_patch {
                self.patch().map(|decl| { patch.get_or_insert(decl); })
            } else {
                self.item().map(|decl| items.push(decl))
            };
            if ok.is_err() {
                if self.idx == start { self.bump(); }
                while !self.at(&K::Eof) && !self.item_start() { self.bump(); }
                self.loose.clear();
            }
        }
        let mut file = Node::new(patch.map_or(FileKind::Program(items), FileKind::Patch), self.file_span());
        file.trivia.end = self.take_comments();
        file
    }

    fn declaration_focus(&self) -> Option<Box<Span>> {
        let public = usize::from(self.public_start());
        let n = match self.nth(public) {
            K::Struct | K::Enum | K::Cell | K::Fn | K::Migrate => 1,
            K::Extern => 3,
            _ if self.import_start() => 1,
            _ => return None,
        };
        let first = &self.tokens.get(self.idx + public + n)?.token.span;
        // A module-qualified name is focused as a whole: `text::helper`.
        let last = match (self.tokens.get(self.idx + public + n + 1), self.tokens.get(self.idx + public + n + 2)) {
            (Some(sep), Some(name)) if sep.token.kind == K::ColonColon && matches!(name.token.kind, K::Ident(_)) => &name.token.span,
            _ => first,
        };
        Some(Box::new(first.through(last)))
    }

    /// Consume a contextual `pub` and report whether it was present.
    fn public(&mut self) -> bool {
        let public = self.public_start();
        if public { self.bump(); }
        public
    }

    fn item(&mut self) -> Parsed<Item> {
        let start = self.start_node();
        let focus = self.declaration_focus();
        let mut cap_locations = None;
        let public = self.public();
        let (kind, end) = match self.peek() {
            _ if self.import_start() => {
                self.bump();
                let name = self.ident()?;
                self.expect(K::Semicolon, ";")?;
                (ItemKind::Import(name), Vec::new())
            }
            K::Struct => { let (decl, end) = self.struct_decl(public)?; (ItemKind::Struct(decl), end) }
            K::Enum => { let (decl, end) = self.enum_decl(public)?; (ItemKind::Enum(decl), end) }
            K::Cell => {
                self.bump();
                let name = self.ident()?;
                self.expect(K::LBrace, "{")?;
                let mut members = Vec::new();
                while !self.at(&K::RBrace) {
                    if self.at(&K::Eof) || self.item_start() { return self.unexpected(&["}"]); }
                    let start = self.start_node();
                    let mut locations = None;
                    let mut state_type = None;
                    match self.cell_member(&mut locations, &mut state_type) {
                        Ok(kind) => {
                            let mut member = self.finish_node(start, kind, Vec::new());
                            member.cap_locations = locations;
                            member.parts = state_type.map(|span| Box::new(vec![span]));
                            members.push(member);
                        }
                        Err(()) => self.sync_stmt(),
                    }
                }
                let end = self.close_brace()?;
                (ItemKind::Cell { name, members }, end)
            }
            K::Fn => (ItemKind::Function(self.function(public, &mut cap_locations)?), Vec::new()),
            K::Extern => (ItemKind::Extern(self.external(&mut cap_locations)?), Vec::new()),
            _ => return self.unexpected(&["struct", "enum", "cell", "fn", "extern", "patch"]),
        };
        let mut node = self.finish_node(start, kind, end);
        node.focus = focus;
        node.cap_locations = cap_locations;
        if matches!(node.kind, ItemKind::Function(_) | ItemKind::Extern(_)) {
            node.parts = Some(Box::new(take(&mut self.params)));
        }
        Ok(node)
    }

    fn close_brace(&mut self) -> Parsed<Vec<Comment>> {
        if !self.at(&K::RBrace) { return self.unexpected(&["}"]); }
        let end = self.take_comments();
        self.bump();
        Ok(end)
    }

    fn struct_decl(&mut self, public: bool) -> Parsed<(StructDecl, Vec<Comment>)> {
        self.expect(K::Struct, "struct")?;
        let name = self.decl_name()?;
        self.expect(K::LBrace, "{")?;
        let mut fields = Vec::new();
        while !self.at(&K::RBrace) {
            let start = self.start_node();
            let field = self.ident()?;
            self.expect(K::Colon, ":")?;
            let ty = *self.ty(1)?;
            let (field, comma) = self.comma_node(start, (field, ty));
            fields.push(field);
            if !comma { break; }
        }
        let end = self.close_brace()?;
        Ok((StructDecl { public, name, fields }, end))
    }

    fn enum_decl(&mut self, public: bool) -> Parsed<(EnumDecl, Vec<Comment>)> {
        self.expect(K::Enum, "enum")?;
        let name = self.decl_name()?;
        self.expect(K::LBrace, "{")?;
        let mut variants = Vec::new();
        loop {
            let start = self.start_node();
            let name = self.ident()?;
            let variant = if self.eat(K::LParen) {
                let payload = *self.ty(1)?;
                self.expect(K::RParen, ")")?;
                VariantKind::Payload(Box::new(PayloadVariant { name, payload }))
            } else {
                VariantKind::Unit(name)
            };
            let (variant, comma) = self.comma_node(start, variant);
            variants.push(variant);
            if !comma || self.at(&K::RBrace) { break; }
        }
        let end = self.close_brace()?;
        Ok((EnumDecl { public, name, variants }, end))
    }

    fn cell_member(&mut self, locations: &mut Option<Box<CapLocations>>, state_type: &mut Option<Span>) -> Parsed<CellMemberKind> {
        if !(self.word("state") || self.word("caps") || self.word("invariant")) {
            return self.unexpected(&["state", "caps", "invariant"]);
        }
        let word = self.ident()?;
        self.expect(K::Colon, ":")?;
        let kind = match word.as_str() {
            "state" => {
                let start = self.span().clone();
                let name = self.decl_name()?;
                *state_type = Some(start.through(&self.last));
                CellMemberKind::State(name)
            }
            "caps" => CellMemberKind::Caps(self.cap_list(locations)?),
            _ => CellMemberKind::Invariant(*self.expression()?),
        };
        let span = self.span().clone();
        if self.eat(K::Comma) {
            self.errors.push(Diagnostic::error("E_PARSE_CELL_MEMBER_SEP", span.clone(), "Cell members end with a semicolon")
                .fix(span, ";", "End the member with a semicolon"));
        } else {
            self.expect(K::Semicolon, ";")?;
        }
        Ok(kind)
    }

    fn cap_list(&mut self, locations: &mut Option<Box<CapLocations>>) -> Parsed<Vec<String>> {
        self.expect(K::LBracket, "[")?;
        let mut loc = CapLocations { insert: self.last.at_end(), names: Vec::new() };
        let caps = self.list(K::RBracket, |p| {
            let name = p.ident()?;
            loc.names.push(p.last.clone());
            Ok(name)
        })?;
        self.expect(K::RBracket, "]")?;
        *locations = Some(Box::new(loc));
        Ok(caps)
    }

    fn function(&mut self, public: bool, locations: &mut Option<Box<CapLocations>>) -> Parsed<Function> {
        let signature = self.signature(true, locations)?;
        let body = if self.word("dispatch") { self.dispatch_body(&signature)? } else { self.block(1)? };
        Ok(Function { public, signature, body })
    }

    fn dispatch_body(&mut self, signature: &Signature) -> Parsed<Box<Block>> {
        if signature.params.len() > MAX_DISPATCH_PARAMS {
            return self.dispatch_limit(self.params[MAX_DISPATCH_PARAMS].clone(), "params", MAX_DISPATCH_PARAMS, "forwarded parameters");
        }
        for (param, span) in signature.params.iter().zip(&self.params) {
            if param.name.len() > MAX_DISPATCH_PARAM_NAME_BYTES {
                return self.dispatch_limit(span.clone(), "param_name_bytes", MAX_DISPATCH_PARAM_NAME_BYTES, "bytes per forwarded parameter name");
            }
        }

        let start = self.start_node();
        self.bump(); // contextual dispatch
        let base = self.ident()?;
        let base = Box::new(Node::new(ExprKind::Name(base), self.last.clone()));
        self.expect(K::Dot, ".")?;
        let field = self.ident()?;
        let selector_span = base.span.through(&self.last);
        let value = Box::new(Node::new(ExprKind::Field(base, field), selector_span));

        let arms_start = self.span().clone();
        self.expect(K::LBrace, "{")?;
        let mut arms = Vec::new();
        loop {
            if arms.len() == MAX_DISPATCH_ARMS && matches!(self.peek(), K::Ident(_)) {
                return self.dispatch_limit(self.span().clone(), "arms", MAX_DISPATCH_ARMS, "target arms");
            }
            let (arm, comma) = self.dispatch_arm(signature)?;
            arms.push(arm);
            if !comma || self.at(&K::RBrace) { break; }
        }
        let end = self.close_brace()?;
        let mut arms = Box::new(Node::new(arms, arms_start.through(&self.last)));
        arms.trivia.end = end;
        let span = start.span.through(&self.last);
        let mut stmt = Node::new(StmtKind::Match { value, arms }, span.clone());
        stmt.trivia.leading = start.leading;
        stmt.trivia.leading.extend(self.loose.drain(start.loose..));
        Ok(Box::new(Node::new(vec![stmt], span)))
    }

    fn dispatch_arm(&mut self, signature: &Signature) -> Parsed<(MatchArm, bool)> {
        let start = self.start_node();
        let (ty, variant, parts) = self.variant_pattern(false)?;
        self.expect(K::FatArrow, "=>")?;
        let target = self.span().clone();
        let callee = self.qname(true)?;
        let span = target.through(&self.last);
        // The target and parameter declarations are the authored anchors for the generated call.
        let args = signature.params.iter().zip(&self.params).map(|(param, span)| {
            let mut value = Box::new(Node::new(ExprKind::Name(param.name.clone()), span.clone()));
            let mode = if param.mode == Mode::Move {
                value = Box::new(Node::new(ExprKind::Move(value), span.clone()));
                Mode::Value
            } else {
                param.mode
            };
            Arg { mode, value }
        }).collect();
        let call = Box::new(Node::new(ExprKind::Call(callee, args), span.clone()));
        let stmt = if signature.ret.is_some() { StmtKind::Return(Some(call)) } else { StmtKind::Call(call) };
        let body = Box::new(Node::new(vec![Node::new(stmt, span.clone())], span));
        let mut arm = self.finish_node(start, (Pattern::Variant(ty, variant), body), Vec::new());
        arm.parts = Some(Box::new(parts));
        let comma = self.at(&K::Comma);
        if comma {
            let before_comma = take(&mut self.tokens[self.idx].comments);
            self.bump();
            if before_comma.is_empty() {
                arm.trivia.trailing = arm.trivia.trailing.or_else(|| self.trailing(self.last.end_line));
            } else {
                self.tokens[self.idx].comments.splice(..0, before_comma);
            }
        }
        Ok((arm, comma))
    }

    fn dispatch_limit<T>(&mut self, span: Span, kind: &str, limit: usize, subject: &str) -> Parsed<T> {
        let mut diag = Diagnostic::error("E_DISPATCH_LIMIT", span,
            format!("Dispatch allows at most {limit} {subject}; use an explicit match instead"));
        diag.details = serde_json::json!({"kind": kind, "limit": limit});
        self.errors.push(diag);
        Err(())
    }

    fn external(&mut self, locations: &mut Option<Box<CapLocations>>) -> Parsed<Extern> {
        self.expect(K::Extern, "extern")?;
        let abi = self.string();
        if abi.is_err() && !(self.eat(K::Invalid) && self.at(&K::Fn)) { return Err(()); }
        let signature = self.signature(false, locations)?;
        self.expect(K::Semicolon, ";")?;
        Ok(Extern { abi: abi?, signature })
    }

    fn signature(&mut self, qualified: bool, locations: &mut Option<Box<CapLocations>>) -> Parsed<Signature> {
        self.expect(K::Fn, "fn")?;
        let name = self.qname(qualified)?;
        self.params.clear();
        self.expect(K::LParen, "(")?;
        let params = self.list(K::RParen, Self::param)?;
        self.expect(K::RParen, ")")?;
        let caps = if self.word("caps") {
            self.bump();
            Some(self.cap_list(locations)?)
        } else {
            *locations = Some(Box::new(CapLocations { names: Vec::new(), insert: self.last.at_end() }));
            None
        };
        let ret = if self.eat(K::Arrow) {
            if self.eat(K::Void) { None } else { Some(*self.ty(1)?) }
        } else if self.at(&K::Invalid) {
            return Err(());
        } else {
            self.errors.push(Diagnostic::error("E_PARSE_MISSING_RETURN_TYPE", self.span().clone(), "Every function declares a return type")
                .fix(self.last.at_end(), " -> void", "Declare a void return type, or replace void with the result type"));
            None
        };
        Ok(Signature { name, params, caps, ret })
    }

    fn param(&mut self) -> Parsed<Param> {
        let mode = if self.eat(K::In) { Mode::In }
            else if self.eat(K::InOut) { Mode::InOut }
            else if self.eat(K::Move) { Mode::Move }
            else { Mode::Value };
        self.params.push(self.span().clone());
        let name = self.ident()?;
        self.expect(K::Colon, ":")?;
        let ty = *self.ty(1)?;
        Ok(Param { mode, name, ty })
    }

    fn patch(&mut self) -> Parsed<Patch> {
        let start = self.start_node();
        self.expect(K::Patch, "patch")?;
        let name = self.ident()?;
        let name_span = self.last.clone();
        if !self.word("base") { return self.unexpected(&["base"]); }
        self.bump();
        let base = self.hash()?;
        let base_span = self.last.clone();
        self.expect(K::LBrace, "{")?;
        let mut items = Vec::new();
        while !self.at(&K::RBrace) {
            if self.at(&K::Eof) { return self.unexpected(&["}"]); }
            let idx = self.idx;
            match self.patch_item() {
                Ok(item) => items.push(item),
                Err(()) => {
                    if idx == self.idx { self.bump(); }
                    self.sync_stmt();
                }
            }
        }
        let end = self.close_brace()?;
        let mut node = self.finish_node(start, PatchDecl { name, base, items }, end);
        node.focus = Some(Box::new(name_span));
        node.parts = Some(Box::new(vec![base_span]));
        Ok(node)
    }

    fn patch_item(&mut self) -> Parsed<PatchItem> {
        let start = self.start_node();
        let focus = self.declaration_focus();
        let mut cap_locations = None;
        let mut type_span = None;
        let mut migration_names = Vec::new();
        let public = self.public();
        let (kind, end) = match self.peek() {
            K::Struct => { let (decl, end) = self.struct_decl(public)?; (PatchItemKind::Struct(decl), end) }
            K::Enum => { let (decl, end) = self.enum_decl(public)?; (PatchItemKind::Enum(decl), end) }
            K::Fn => (PatchItemKind::Function(self.function(public, &mut cap_locations)?), Vec::new()),
            K::Extern => (PatchItemKind::Extern(self.external(&mut cap_locations)?), Vec::new()),
            K::Migrate => {
                self.bump();
                let start = self.span().clone();
                let name = self.decl_name()?;
                migration_names.push(start.through(&self.last));
                let old = NamedType { name, hash: Some(self.hash()?) };
                type_span = Some(self.last.clone());
                self.expect(K::Arrow, "->")?;
                let start = self.span().clone();
                let new = self.decl_name()?;
                migration_names.push(start.through(&self.last));
                self.expect(K::LParen, "(")?;
                let binding = self.ident()?;
                self.expect(K::RParen, ")")?;
                let body = self.block(1)?;
                (PatchItemKind::Migrate { old, new, binding, body }, Vec::new())
            }
            _ if self.word("remove") => (PatchItemKind::Remove(self.removal()?), Vec::new()),
            _ => (PatchItemKind::Member(self.cell_member(&mut cap_locations, &mut type_span)?), Vec::new()),
        };
        let mut node = self.finish_node(start, kind, end);
        node.focus = focus;
        node.cap_locations = cap_locations;
        if matches!(node.kind, PatchItemKind::Function(_) | PatchItemKind::Extern(_)) {
            node.parts = Some(Box::new(take(&mut self.params)));
        } else if let Some(span) = type_span {
            let mut parts = vec![span];
            parts.extend(migration_names);
            node.parts = Some(Box::new(parts));
        }
        Ok(node)
    }

    fn removal(&mut self) -> Parsed<Removal> {
        self.bump(); // contextual remove
        let target = match self.peek() {
            K::Fn => { self.bump(); Removal::Function(self.qname(true)?) }
            K::Struct => { self.bump(); Removal::Struct(self.decl_name()?) }
            K::Enum => { self.bump(); Removal::Enum(self.decl_name()?) }
            K::Extern => { self.bump(); Removal::Extern(self.ident()?) }
            _ if self.word("invariants") => { self.bump(); Removal::Invariants }
            _ => return self.unexpected(&["fn", "struct", "enum", "extern", "invariants"]),
        };
        self.expect(K::Semicolon, ";")?;
        Ok(target)
    }

    fn ty(&mut self, mut depth: usize) -> Parsed<Box<Type>> {
        let mut wrappers = Vec::new();
        let mut ty = loop {
            let start = self.span().clone();
            self.depth(depth, start.clone())?;
            let kind = match self.peek() {
                K::Primitive(p) => { let p = *p; self.bump(); TypeKind::Primitive(p) }
                K::Str => { self.bump(); TypeKind::Str }
                K::Bytes => { self.bump(); TypeKind::Bytes }
                K::StringType => { self.bump(); TypeKind::String }
                K::Ident(_) => {
                    let named = self.named_type()?;
                    if named.name == "Element" && named.hash.is_none() && let Some(element) = &self.element {
                        element.clone()
                    } else {
                        TypeKind::Named(named)
                    }
                }
                K::Arena | K::Seq | K::Handle | K::Option | K::LBracket => {
                    let ctor = self.bump();
                    if ctor != K::LBracket { self.expect(K::Lt, "<")?; }
                    wrappers.push((start, ctor));
                    depth += 1;
                    continue;
                }
                K::Amp | K::Star | K::In | K::InOut => {
                    let borrow = matches!(self.bump(), K::In | K::InOut);
                    if !borrow { self.eat(K::Mut); }
                    let (code, message) = if borrow {
                        ("E_BORROW_ESCAPE", "Borrow modes go before parameter names, not inside types")
                    } else {
                        ("E_NO_REFERENCE_TYPES", "References and pointer types are not supported")
                    };
                    let span = start.through(&self.last);
                    self.errors.push(Diagnostic::error(code, span.clone(), message)
                        .fix(span, "", "Use the value type; declare any borrow on a parameter"));
                    depth += 1;
                    continue;
                }
                _ => return self.unexpected(&["type"]),
            };
            break Box::new(Node::new(kind, start.through(&self.last)));
        };
        for (start, ctor) in wrappers.into_iter().rev() {
            let mut focus = None;
            let kind = if ctor == K::LBracket {
                self.expect(K::Semicolon, ";")?;
                focus = Some(Box::new(self.span().clone()));
                let size = self.integer()?;
                self.expect(K::RBracket, "]")?;
                TypeKind::Array(ty, size)
            } else {
                self.close_angle()?;
                match ctor { K::Arena => TypeKind::Arena(ty), K::Seq => TypeKind::Seq(ty), K::Handle => TypeKind::Handle(ty), _ => TypeKind::Option(ty) }
            };
            ty = Box::new(Node::new(kind, start.through(&self.last)));
            ty.focus = focus;
        }
        Ok(ty)
    }

    fn close_angle(&mut self) -> Parsed<()> {
        let rest = match self.peek() {
            K::Shr => K::Gt,
            K::ShrEq => K::Ge,
            K::Ge => K::Eq,
            _ => return self.expect(K::Gt, ">"),
        };
        let entry = &mut self.tokens[self.idx];
        self.loose.extend(take(&mut entry.comments).into_iter().map(|(_, c)| c));
        let span = &mut entry.token.span;
        let mut head = span.at_start();
        span.col += 1;
        span.start += 1;
        head.end_col = span.col;
        head.end = span.start;
        self.last = head;
        entry.token.kind = rest;
        Ok(())
    }
}

struct Value {
    expr: Box<Expr>,
    depth: usize,
    place: bool,
    call: bool,
}

impl Value {
    fn new(kind: ExprKind, span: Span, depth: usize) -> Self {
        let place = matches!(kind, ExprKind::Name(_));
        let call = matches!(kind, ExprKind::Call(..));
        Self { expr: Box::new(Node::new(kind, span)), depth, place, call }
    }
}

impl Parser<'_> {
    fn sync_stmt(&mut self) {
        let mut braces = 0usize;
        loop {
            match self.peek() {
                K::Eof => return,
                K::RBrace if braces == 0 => return,
                K::Semicolon if braces == 0 => { self.bump(); return; }
                _ if braces == 0 && self.item_start() => return,
                K::LBrace => braces += 1,
                K::RBrace => braces -= 1,
                _ => {}
            }
            self.bump();
        }
    }

    fn block(&mut self, depth: usize) -> Parsed<Box<Block>> {
        let start = self.span().clone();
        self.depth(depth, start.clone())?;
        self.expect(K::LBrace, "{")?;
        let stmts = self.statements(depth);
        let end = self.close_brace()?;
        let mut block = Box::new(Node::new(stmts, start.through(&self.last)));
        block.trivia.end = end;
        Ok(block)
    }

    fn statements(&mut self, depth: usize) -> Vec<Stmt> {
        let mut stmts = Vec::new();
        while !matches!(self.peek(), K::RBrace | K::Eof) && !self.item_start() {
            let start = self.start_node();
            self.binding = None;
            match self.statement(depth) {
                Ok(kind) => {
                    let mut stmt = self.finish_node(start, kind, Vec::new());
                    stmt.focus = self.binding.take().map(Box::new);
                    stmts.push(stmt);
                }
                Err(()) => self.sync_stmt(),
            }
        }
        stmts
    }

    fn statement(&mut self, depth: usize) -> Parsed<StmtKind> {
        match self.peek() {
            K::Let => self.let_stmt(),
            K::If => self.if_stmt(depth),
            K::While => {
                self.bump();
                let cond = self.condition()?;
                let body = self.block(depth + 1)?;
                Ok(StmtKind::While { cond, body })
            }
            K::For => self.for_stmt(depth),
            K::Match => self.match_stmt(depth),
            K::Return => {
                self.bump();
                let value = if self.at(&K::Semicolon) { None } else { Some(self.expression()?) };
                self.expect(K::Semicolon, ";")?;
                Ok(StmtKind::Return(value))
            }
            K::Break | K::Continue => {
                let kind = if self.eat(K::Break) { StmtKind::Break } else {
                    self.bump();
                    StmtKind::Continue
                };
                self.expect(K::Semicolon, ";")?;
                Ok(kind)
            }
            K::Assert => {
                self.bump();
                let value = self.expression()?;
                self.expect(K::Semicolon, ";")?;
                Ok(StmtKind::Assert(value))
            }
            K::UpdatePoint => {
                let mut span = self.span().clone();
                self.bump();
                let mut diag = Diagnostic::error("E_NO_UPDATE_POINT_STMT", span.clone(),
                    "Update points are between entry invocations when no cell frames are live (DESIGN.md §4.4)");
                if self.at(&K::Semicolon) { span = span.through(self.span()); }
                diag = diag.fix(span, "", "Remove the statement and split the work across entry invocations");
                self.errors.push(diag);
                Err(())
            }
            _ => self.expr_stmt(),
        }
    }

    fn let_stmt(&mut self) -> Parsed<StmtKind> {
        self.bump();
        let mutable = self.eat(K::Mut);
        let name_span = self.span().clone();
        let name = self.ident()?;
        let ty = if self.eat(K::Colon) { Some(self.ty(1)?) } else { None };
        if !self.eat(K::Eq) {
            if self.at(&K::Invalid) { return Err(()); }
            let span = self.span().clone();
            self.errors.push(Diagnostic::error("E_PARSE_LET_NEEDS_INIT", span.clone(), "Every let binding needs an initializer")
                .fix(span.at_start(), " = 0", "Initialize the binding, replacing 0 with a value of the binding's type"));
            return Err(());
        }
        let value = self.expression()?;
        self.expect(K::Semicolon, ";")?;
        self.binding = Some(name_span);
        Ok(StmtKind::Let { mutable, name, ty, value })
    }

    fn if_stmt(&mut self, depth: usize) -> Parsed<StmtKind> {
        self.depth(depth, self.span().clone())?;
        self.bump();
        let cond = self.condition()?;
        let then = self.block(depth + 1)?;
        let otherwise = if self.eat(K::Else) {
            if self.at(&K::If) {
                let start = self.span().clone();
                let nested = self.if_stmt(depth + 1)?;
                Some(Else::If(Box::new(Node::new(nested, start.through(&self.last)))))
            } else {
                Some(Else::Block(self.block(depth + 1)?))
            }
        } else {
            None
        };
        Ok(StmtKind::If { cond, then, otherwise })
    }

    fn for_stmt(&mut self, depth: usize) -> Parsed<StmtKind> {
        self.bump();
        let name_span = self.span().clone();
        let name = self.ident()?;
        self.expect(K::In, "in")?;
        let iter = if self.word("handles") && matches!(self.nth(1), K::LParen)
            && self.after_matching(1, K::LParen, K::RParen).is_some_and(|offset| matches!(self.nth(offset), K::LBrace))
        {
            self.bump();
            self.bump();
            self.expect(K::In, "in")?;
            let place = self.place(1)?;
            self.expect(K::RParen, ")")?;
            ForIter::Handles(place.expr)
        } else {
            let lo = self.condition()?;
            self.expect(K::DotDot, "..")?;
            let hi = self.condition()?;
            ForIter::Range(lo, hi)
        };
        let body = self.block(depth + 1)?;
        self.binding = Some(name_span);
        Ok(StmtKind::For { name, iter, body })
    }

    fn match_stmt(&mut self, depth: usize) -> Parsed<StmtKind> {
        self.bump();
        let value = self.condition()?;
        let start = self.span().clone();
        self.depth(depth + 1, start.clone())?;
        self.expect(K::LBrace, "{")?;
        let mut arms = Vec::new();
        if self.at(&K::RBrace) {
            let _: Parsed<()> = self.unexpected(&["variant pattern", "Some", "None", "_"]);
        }
        while !self.at(&K::RBrace) {
            match self.match_arm(depth + 2) {
                Ok(arm) => arms.push(arm),
                Err(()) => {
                    self.sync_stmt();
                    if self.at(&K::Eof) || self.item_start() { return Err(()); }
                }
            }
        }
        let end = self.close_brace()?;
        let mut arms = Box::new(Node::new(arms, start.through(&self.last)));
        arms.trivia.end = end;
        Ok(StmtKind::Match { value, arms })
    }

    fn match_arm(&mut self, depth: usize) -> Parsed<MatchArm> {
        let start = self.start_node();
        self.binding = None;
        let mut parts = None;
        let pattern = self.pattern(&mut parts)?;
        let binder = self.binding.take();
        self.expect(K::FatArrow, "=>")?;
        let body = self.block(depth)?;
        let mut arm = self.comma_node(start, (pattern, body)).0;
        arm.focus = binder.map(Box::new);
        arm.parts = parts.map(Box::new);
        Ok(arm)
    }

    fn variant_pattern(&mut self, allow_hash: bool) -> Parsed<(NamedType, String, Vec<Span>)> {
        // `module::Enum::Variant`: the type is qualified when a third segment follows.
        let start = self.span().clone();
        let mut name = self.ident()?;
        if matches!((self.peek(), self.nth(1), self.nth(2)), (K::ColonColon, K::Ident(_), K::ColonColon | K::Hash(_))) {
            self.bump();
            name = format!("{name}::{}", self.ident()?);
        }
        let type_span = start.through(&self.last);
        let hash = if allow_hash && matches!(self.peek(), K::Hash(_)) { Some(self.hash()?) } else { None };
        let type_or_hash = if hash.is_some() { self.last.clone() } else { type_span };
        self.expect(K::ColonColon, "::")?;
        let variant = self.ident()?;
        let variant_span = self.last.clone();
        let path_span = start.through(&variant_span);
        Ok((NamedType { name, hash }, variant, vec![type_or_hash, variant_span, path_span]))
    }

    fn pattern(&mut self, parts: &mut Option<Vec<Span>>) -> Parsed<Pattern> {
        match self.peek() {
            K::Ident(_) => {
                let (ty, variant, spans) = self.variant_pattern(true)?;
                *parts = Some(spans);
                if !self.eat(K::LParen) { return Ok(Pattern::Variant(ty, variant)); }
                let binder = if self.eat(K::Underscore) {
                    None
                } else {
                    self.binding = Some(self.span().clone());
                    Some(self.ident()?)
                };
                self.expect(K::RParen, ")")?;
                Ok(Pattern::VariantPayload(ty, variant, binder))
            }
            K::Some => {
                self.bump();
                self.expect(K::LParen, "(")?;
                self.binding = Some(self.span().clone());
                let name = self.ident()?;
                self.expect(K::RParen, ")")?;
                Ok(Pattern::Some(name))
            }
            K::None => { self.bump(); Ok(Pattern::None) }
            K::Underscore => { self.bump(); Ok(Pattern::Wildcard) }
            _ => self.unexpected(&["variant pattern", "Some", "None", "_"]),
        }
    }

    fn expr_stmt(&mut self) -> Parsed<StmtKind> {
        let lhs = self.expr(true, 1, 1)?;
        if self.at(&K::Invalid) { return Err(()); }
        if let Some(op) = assign_op(self.peek()) {
            if !lhs.place {
                self.report("E_PARSE_EXPR_STMT", lhs.expr.span.clone(), "The left side of an assignment must be a place");
                return Err(());
            }
            self.bump();
            let value = self.expression()?;
            self.expect(K::Semicolon, ";")?;
            return Ok(StmtKind::Assign { place: lhs.expr, op, value });
        }
        if matches!(self.peek(), K::RBrace | K::Eof) {
            let span = lhs.expr.span.clone();
            self.errors.push(Diagnostic::error("E_PARSE_TAIL_EXPR", span.clone(), "A block has no tail value; use an explicit return")
                .fix(span.at_start(), "return ", "Start a return statement")
                .fix(span.at_end(), ";", "End the statement with a semicolon"));
            return Err(());
        }
        if !lhs.call {
            self.report("E_PARSE_EXPR_STMT", lhs.expr.span.clone(), "Only a function call can be used as an expression statement");
            return Err(());
        }
        self.expect(K::Semicolon, ";")?;
        let mut expr = lhs.expr;
        // The trailing comma marks the singleton as a call in statement position.
        if let ExprKind::VariantPayload(ty, variant, _) = &expr.kind {
            let name = format!("{}::{variant}", ty.name);
            crate::modules::to_call(&mut expr, name);
        }
        Ok(StmtKind::Call(expr))
    }

    fn expression(&mut self) -> Parsed<Box<Expr>> { Ok(self.expr(true, 1, 1)?.expr) }
    fn condition(&mut self) -> Parsed<Box<Expr>> { Ok(self.expr(false, 1, 1)?.expr) }

    fn expr(&mut self, structs: bool, min: u8, depth: usize) -> Parsed<Value> {
        self.depth(depth, self.span().clone())?;
        let mut lhs = self.unary(structs, depth)?;
        let mut compared = false;
        while let Some(op) = binary_op(self.peek()) {
            let prec = op.precedence();
            if prec < min { break; }
            let operator = self.span().clone();
            let increment = matches!(self.peek(), K::Plus) && matches!(self.nth(1), K::Plus)
                && operator.end == self.tokens[self.idx + 1].token.span.start;
            if increment {
                self.report_increment(operator);
                return Err(());
            }
            if op.is_comparison() && compared {
                self.report("E_PARSE_CHAINED_COMPARISON", operator, "Comparisons do not chain; use && to join comparisons");
                return Err(());
            }
            compared |= op.is_comparison();
            self.bump();
            let rhs = self.expr(structs, prec + 1, depth + 1)?;
            let tree_depth = lhs.depth.max(rhs.depth) + 1;
            self.depth(tree_depth, operator)?;
            let span = lhs.expr.span.through(&rhs.expr.span);
            lhs = Value::new(ExprKind::Binary(op, lhs.expr, rhs.expr), span, tree_depth);
        }
        Ok(lhs)
    }

    fn report_increment(&mut self, operator: Span) {
        let span = operator.through(&self.tokens[self.idx + 1].token.span);
        self.errors.push(Diagnostic::error("E_PARSE_NO_INCREMENT", span.clone(), "There is no ++ operator")
            .fix(span, " += 1", "Use compound assignment to increment a place"));
    }

    fn unary(&mut self, structs: bool, depth: usize) -> Parsed<Value> {
        let start = self.span().clone();
        let op = match self.peek() { K::Minus => Some(UnaryOp::Neg), K::Bang => Some(UnaryOp::Not),
            K::Tilde => Some(UnaryOp::BitNot), _ => None };
        if let Some(op) = op {
            self.bump();
            self.depth(depth + 1, self.span().clone())?;
            let value = self.unary(structs, depth + 1)?;
            self.value(start, ExprKind::Unary(op, value.expr), value.depth + 1)
        } else if self.eat(K::Move) {
            let value = self.place(depth + 1)?;
            self.value(start, ExprKind::Move(value.expr), value.depth + 1)
        } else {
            let primary = match self.peek() {
                K::Ident(_) => self.named_expr(structs, depth),
                K::LBracket => self.array(depth),
                K::LParen => self.group(depth),
                _ => self.primary(depth),
            }?;
            self.postfix(primary, depth)
        }
    }

    fn value(&mut self, start: Span, kind: ExprKind, depth: usize) -> Parsed<Value> {
        self.depth(depth, start.clone())?;
        Ok(Value::new(kind, start.through(&self.last), depth))
    }

    fn place(&mut self, depth: usize) -> Parsed<Value> {
        let start = self.span().clone();
        self.depth(depth, start.clone())?;
        let name = self.ident()?;
        let place = self.value(start, ExprKind::Name(name), 1)?;
        self.postfix(place, depth)
    }

    fn postfix(&mut self, mut value: Value, depth: usize) -> Parsed<Value> {
        loop {
            let operator = self.span().clone();
            let start = value.expr.span.clone();
            let place = value.place;
            let (kind, tree_depth) = if self.eat(K::Dot) {
                let field = self.ident()?;
                (ExprKind::Field(value.expr, field), value.depth + 1)
            } else if self.eat(K::LBracket) {
                let index = self.expr(true, 1, depth + 1)?;
                self.expect(K::RBracket, "]")?;
                (ExprKind::Index(value.expr, index.expr), value.depth.max(index.depth) + 1)
            } else {
                return Ok(value);
            };
            self.depth(tree_depth, operator)?;
            value = Value::new(kind, start.through(&self.last), tree_depth);
            value.place = place;
        }
    }

    fn primary(&mut self, depth: usize) -> Parsed<Value> {
        let start = self.span().clone();
        let (kind, tree_depth) = match self.peek() {
            K::Integer(_) => (ExprKind::Integer(self.integer()?), 1),
            K::Float(_) => {
                let K::Float(num) = self.bump() else { return self.unexpected(&["float literal"]); };
                (ExprKind::Float(num), 1)
            }
            K::String(_) => (ExprKind::String(self.string()?), 1),
            K::True | K::False => (ExprKind::Bool(matches!(self.bump(), K::True)), 1),
            K::None => { self.bump(); (ExprKind::None, 1) }
            K::Some => {
                self.bump();
                self.expect(K::LParen, "(")?;
                let inner = self.expr(true, 1, depth + 1)?;
                self.expect(K::RParen, ")")?;
                (ExprKind::Some(inner.expr), inner.depth + 1)
            }
            K::Migrate => {
                self.bump();
                self.expect(K::LParen, "(")?;
                self.expect(K::In, "in")?;
                let place = self.place(depth + 1)?;
                self.expect(K::RParen, ")")?;
                (ExprKind::Migrate(place.expr), place.depth + 1)
            }
            K::Cast | K::Truncate => {
                let truncate = matches!(self.bump(), K::Truncate);
                self.expect(K::Lt, "<")?;
                let ty = self.ty(1)?;
                self.close_angle()?;
                self.expect(K::LParen, "(")?;
                let inner = self.expr(true, 1, depth + 1)?;
                self.expect(K::RParen, ")")?;
                (ExprKind::Cast { truncate, ty, value: inner.expr }, inner.depth + 1)
            }
            _ => return self.unexpected(&["expression"]),
        };
        self.value(start, kind, tree_depth)
    }

    fn group(&mut self, depth: usize) -> Parsed<Value> {
        let start = self.span().clone();
        self.bump();
        let mut inner = self.expr(true, 1, depth + 1)?;
        // Grouping replaces the expression span; save the field's token first.
        if matches!(&inner.expr.kind, ExprKind::Field(..)) && inner.expr.focus.is_none() {
            inner.expr.focus = Some(Box::new(self.last.clone()));
        }
        self.expect(K::RParen, ")")?;
        inner.expr.span = start.through(&self.last);
        inner.place = false;
        inner.call = false;
        Ok(inner)
    }

    fn array(&mut self, depth: usize) -> Parsed<Value> {
        let start = self.span().clone();
        self.bump();
        let first = self.expr(true, 1, depth + 1)?;
        let mut tree_depth = first.depth;
        let mut focus = None;
        let kind = if self.eat(K::Semicolon) {
            focus = Some(Box::new(self.span().clone()));
            if self.eat(K::Underscore) {
                ExprKind::ContextRepeat(first.expr)
            } else {
                ExprKind::Repeat(first.expr, self.integer()?)
            }
        } else {
            let mut elems = vec![*first.expr];
            while self.eat(K::Comma) && !self.at(&K::RBracket) {
                let elem = self.expr(true, 1, depth + 1)?;
                tree_depth = tree_depth.max(elem.depth);
                elems.push(*elem.expr);
            }
            ExprKind::Array(elems)
        };
        self.expect(K::RBracket, "]")?;
        let mut value = self.value(start, kind, tree_depth + 1)?;
        value.expr.focus = focus;
        Ok(value)
    }

    fn named_expr(&mut self, structs: bool, depth: usize) -> Parsed<Value> {
        let start = self.span().clone();
        let mut name = self.ident()?;
        if matches!((self.peek(), self.nth(1)), (K::ColonColon, K::Ident(_))) {
            if matches!(self.nth(2), K::ColonColon | K::Hash(_)) {
                // `module::Enum::Variant`: a variant of a module-qualified enum (§10.6.6).
                self.bump();
                name = format!("{name}::{}", self.ident()?);
            } else {
                return self.path_expr(start, name, structs, depth);
            }
        }
        if self.at(&K::LParen) || matches!((self.peek(), self.nth(1), self.nth(2)), (K::Dot, K::Ident(_), K::LParen)) {
            let member = if self.eat(K::Dot) { Some(self.ident()?) } else { None };
            let callee_span = start.through(&self.last);
            self.expect(K::LParen, "(")?;
            return self.call(start, QName { name, member }, callee_span, depth).map(|(call, _)| call);
        }
        if matches!(self.peek(), K::Hash(_) | K::ColonColon) {
            let type_span = start.through(&self.last);
            let hash = if matches!(self.peek(), K::Hash(_)) { Some(self.hash()?) } else { None };
            let type_or_hash = if hash.is_some() { self.last.clone() } else { type_span };
            self.expect(K::ColonColon, "::")?;
            let variant = self.ident()?;
            let variant_span = self.last.clone();
            let path_span = start.through(&variant_span);
            let named = NamedType { name, hash };
            let mut value = if self.eat(K::LParen) {
                let inner = self.expr(true, 1, depth + 1)?;
                self.expect(K::RParen, ")")?;
                self.value(start, ExprKind::VariantPayload(named, variant, inner.expr), inner.depth + 1)?
            } else {
                self.value(start, ExprKind::Variant(named, variant), 1)?
            };
            value.expr.parts = Some(Box::new(vec![type_or_hash, variant_span, path_span]));
            Ok(value)
        } else if self.at(&K::LBrace) && (structs || self.looks_like_struct()) {
            let literal = self.struct_expr(start, name, depth)?;
            if !structs { self.report_struct_in_condition(&literal.expr.span); }
            Ok(literal)
        } else {
            self.value(start, ExprKind::Name(name), 1)
        }
    }

    /// `a::b` followed by `(`, `{` or neither. `a::b(e)` with one by-value argument keeps the
    /// payload-variant reading; `resolve_module_calls` makes it a call once `a::b` is known to be
    /// a function. A trailing comma makes the single-argument call explicit in a statement.
    fn path_expr(&mut self, start: Span, first: String, structs: bool, depth: usize) -> Parsed<Value> {
        self.bump();
        let second = self.ident()?;
        let variant_span = self.last.clone();
        let path_span = start.through(&variant_span);
        if self.eat(K::LParen) {
            let (mut value, trailing_comma) = self.call(start.clone(), QName { name: format!("{first}::{second}"), member: None }, path_span.clone(), depth)?;
            if let ExprKind::Call(_, args) = &mut value.expr.kind
                && let [Arg { mode: Mode::Value, .. }] = args.as_slice()
            {
                let arg = args.pop().expect("one argument");
                value.expr.kind = ExprKind::VariantPayload(NamedType { name: first, hash: None }, second, arg.value);
                value.expr.parts = Some(Box::new(vec![start, variant_span, path_span]));
                value.call = trailing_comma;
            }
            return Ok(value);
        }
        if self.at(&K::LBrace) && (structs || self.looks_like_struct()) {
            let literal = self.struct_expr(start, format!("{first}::{second}"), depth)?;
            if !structs { self.report_struct_in_condition(&literal.expr.span); }
            return Ok(literal);
        }
        let mut value = self.value(start.clone(), ExprKind::Variant(NamedType { name: first, hash: None }, second), 1)?;
        value.expr.parts = Some(Box::new(vec![start, variant_span, path_span]));
        Ok(value)
    }

    fn report_struct_in_condition(&mut self, span: &Span) {
        self.errors.push(Diagnostic::error("E_PARSE_STRUCT_LITERAL_IN_COND", span.clone(),
            "A struct literal must be parenthesized in a condition, scrutinee, or bound")
            .fix(span.at_start(), "(", "Open the parentheses")
            .fix(span.at_end(), ")", "Close the parentheses after the literal"));
    }

    fn call(&mut self, start: Span, name: QName, callee_span: Span, depth: usize) -> Parsed<(Value, bool)> {
        let mut args = Vec::new();
        let mut starts = Vec::new();
        let mut tree_depth = 0;
        let mut trailing_comma = false;
        while !self.at(&K::RParen) {
            let marker = self.span().clone();
            let mode = self.arg_mode();
            let value = self.expr(true, 1, depth + 1)?;
            tree_depth = tree_depth.max(value.depth);
            starts.push(if mode == Mode::Value { value.expr.span.clone() } else { marker });
            args.push(Arg { mode, value: value.expr });
            trailing_comma = self.eat(K::Comma);
            if !trailing_comma { break; }
        }
        self.expect(K::RParen, ")")?;
        let mut call = self.value(start, ExprKind::Call(name, args), tree_depth + 1)?;
        starts.push(callee_span);
        call.expr.parts = Some(Box::new(starts));
        Ok((call, trailing_comma))
    }

    fn looks_like_struct(&self) -> bool {
        matches!((self.nth(1), self.nth(2)), (K::Ident(_), K::Colon) | (K::DotDot, K::Ident(_))
            | (K::RBrace, K::Dot | K::LBracket | K::LBrace | K::DotDot))
            || matches!(self.nth(1), K::RBrace) && binary_op(self.nth(2)).is_some()
    }

    fn after_matching(&self, from: usize, open: K, close: K) -> Option<usize> {
        let mut depth = 1;
        for n in from + 1..self.tokens.len() - self.idx {
            let next = discriminant(self.nth(n));
            if next == discriminant(&open) { depth += 1; }
            if next == discriminant(&close) {
                depth -= 1;
                if depth == 0 { return Some(n + 1); }
            }
        }
        None
    }

    fn struct_expr(&mut self, start: Span, name: String, depth: usize) -> Parsed<Value> {
        self.bump();
        let mut fields = Vec::new();
        let mut names = Vec::new();
        let mut tree_depth = 0;
        let rest = loop {
            names.push(self.span().clone());
            if self.eat(K::DotDot) { break Some(self.ident()?); }
            if self.at(&K::RBrace) { names.pop(); break None; }
            let field = self.ident()?;
            self.expect(K::Colon, ":")?;
            let val = self.expr(true, 1, depth + 1)?;
            tree_depth = tree_depth.max(val.depth);
            fields.push((field, *val.expr));
            if !self.eat(K::Comma) { break None; }
        };
        self.expect(K::RBrace, "}")?;
        let mut literal = self.value(start, ExprKind::Struct { name, fields, rest }, tree_depth + 1)?;
        literal.expr.parts = Some(Box::new(names));
        Ok(literal)
    }

    fn arg_mode(&mut self) -> Mode {
        if self.eat(K::In) {
            Mode::In
        } else if self.eat(K::InOut) {
            Mode::InOut
        } else if self.at(&K::Amp) {
            let start = self.span().clone();
            self.bump();
            let mutable = self.eat(K::Mut);
            let span = start.through(&self.last);
            let replacement = if mutable { "inout " } else { "in " };
            self.errors.push(Diagnostic::error("E_NO_REFERENCE_TYPES", span.clone(), "Use in or inout to borrow a call argument")
                .fix(span, replacement, "Use an explicit borrow mode"));
            if mutable { Mode::InOut } else { Mode::In }
        } else {
            Mode::Value
        }
    }
}

fn assign_op(token: &K) -> Option<AssignOp> {
    Some(AssignOp::Compound(match token {
        K::Eq => return Some(AssignOp::Set),
        K::PlusEq => BinaryOp::Add, K::MinusEq => BinaryOp::Sub, K::StarEq => BinaryOp::Mul,
        K::SlashEq => BinaryOp::Div, K::PercentEq => BinaryOp::Rem, K::AmpEq => BinaryOp::BitAnd,
        K::PipeEq => BinaryOp::BitOr, K::CaretEq => BinaryOp::BitXor,
        K::ShlEq => BinaryOp::Shl, K::ShrEq => BinaryOp::Shr,
        _ => return None,
    }))
}

fn binary_op(token: &K) -> Option<BinaryOp> {
    Some(match token {
        K::OrOr => BinaryOp::Or, K::AndAnd => BinaryOp::And, K::EqEq => BinaryOp::Eq,
        K::NotEq => BinaryOp::Ne, K::Lt => BinaryOp::Lt, K::Le => BinaryOp::Le,
        K::Gt => BinaryOp::Gt, K::Ge => BinaryOp::Ge, K::Pipe => BinaryOp::BitOr,
        K::Caret => BinaryOp::BitXor, K::Amp => BinaryOp::BitAnd, K::Shl => BinaryOp::Shl,
        K::Shr => BinaryOp::Shr, K::Plus => BinaryOp::Add, K::Minus => BinaryOp::Sub,
        K::Star => BinaryOp::Mul, K::Slash => BinaryOp::Div, K::Percent => BinaryOp::Rem,
        _ => return None,
    })
}
