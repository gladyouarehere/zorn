use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;

/// A half-open UTF-8 byte range with 1-based, Unicode-scalar coordinates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Span {
    pub file: Arc<str>,
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub col: usize,
    pub end_line: usize,
    pub end_col: usize,
}

impl Span {
    pub(crate) fn through(&self, end: &Self) -> Self {
        Self { end: end.end, end_line: end.end_line, end_col: end.end_col, ..self.clone() }
    }

    pub(crate) fn at_start(&self) -> Self {
        Self { end: self.start, end_line: self.line, end_col: self.col, ..self.clone() }
    }

    pub(crate) fn at_end(&self) -> Self {
        Self { start: self.end, line: self.end_line, col: self.end_col, ..self.clone() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Fix {
    pub span: Span,
    pub replacement: String,
    pub description: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub code: &'static str,
    pub severity: Severity,
    pub message: String,
    pub span: Span,
    pub details: Value,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fixes: Vec<Fix>,
}

impl Diagnostic {
    pub(crate) fn error(code: &'static str, span: Span, message: impl Into<String>) -> Self {
        Self { code, severity: Severity::Error, message: message.into(), span,
            details: serde_json::json!({}), fixes: Vec::new() }
    }

    pub(crate) fn fix(mut self, span: Span, replacement: &str, description: &str) -> Self {
        self.fixes.push(Fix { span, replacement: replacement.into(), description: description.into() });
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DiagCodeInfo {
    pub code: &'static str,
    pub title: &'static str,
    pub explanation: &'static str,
    pub example: &'static str,
    pub fix_hint: &'static str,
}

macro_rules! codes {
    ($(($code:ident, $title:literal, $explanation:literal, $example:literal, $hint:literal)),+ $(,)?) => {
        pub const DIAG_CODES: &[DiagCodeInfo] = &[$(DiagCodeInfo {
            code: stringify!($code), title: $title, explanation: $explanation, example: $example, fix_hint: $hint,
        }),+];
    };
}

codes![
    (E_LEX_UNEXPECTED_CHAR, "Unexpected character", "The character is not part of this language outside strings and comments.", "@", "Remove the character or use valid punctuation."),
    (E_LEX_INVALID_UTF8, "Invalid UTF-8", "Source files must be encoded as UTF-8.", "<invalid byte>", "Save the file as UTF-8."),
    (E_LEX_UNTERMINATED_STRING, "Unterminated string", "A string must end with an unescaped double quote.", "\"abc", "Add the closing quote."),
    (E_LEX_BAD_ESCAPE, "Invalid escape", "The escape is unknown, malformed, or does not represent valid UTF-8 text.", "\"\\q\"", "Use a listed escape or remove the backslash."),
    (E_LEX_BAD_NUMBER, "Invalid number", "The digits, separator, exponent, or suffix do not form a number literal.", "0b102", "Check the digits for the literal's radix and use a suffix of the matching kind."),
    (E_LEX_BAD_HASH, "Invalid hash", "Hash prefixes have 8 to 64 lowercase hexadecimal digits.", "#BAD", "Use a lowercase hex prefix of the required length."),
    (E_LEX_BLOCK_COMMENT, "Block comments are unsupported", "Only line comments and doc comments are supported.", "/* note */", "Write each comment line with //."),
    (E_PARSE_UNEXPECTED_TOKEN, "Unexpected token", "This token does not match the grammar at this location.", "struct 3 {}", "Use one of the tokens listed as expected."),
    (E_PARSE_TOO_DEEP, "Syntax nested too deeply", "Nested expressions, types, and blocks are limited to 128 levels.", "(…129 levels…)", "Remove redundant nesting or split the expression or block."),
    (E_DISPATCH_LIMIT, "Dispatch table too large", "A dispatch body forwards at most 32 parameters, with names of at most 256 bytes, to at most 64 targets.", "fn apply(in cb: Callback) -> void dispatch cb.target { … }", "Use an explicit match or reduce the quantity named in details.kind."),
    (E_PARSE_EXPR_STMT, "Invalid expression statement", "Only a call can appear alone as a statement, and assignments require a place on the left.", "x + 1;", "Use the expression as a value, or call a function."),
    (E_PARSE_CHAINED_COMPARISON, "Chained comparison", "Comparison operators cannot be chained implicitly.", "a < b < c", "Write separate comparisons joined by &&, or explicitly group a comparison."),
    (E_PARSE_STRUCT_LITERAL_IN_COND, "Struct literal needs parentheses", "In a condition or bound, a brace after an identifier otherwise begins a block.", "if P { x: 1 }.x == x {}", "Parenthesize the struct literal."),
    (E_PARSE_MISSING_RETURN_TYPE, "Missing return type", "Every function or import needs an explicit return annotation, even when it returns nothing.", "fn f() {}", "Add -> void or the returned type."),
    (E_PARSE_LET_NEEDS_INIT, "Missing initializer", "All bindings are initialized at their declaration.", "let x: i64;", "Write = followed by the initial value."),
    (E_PARSE_NO_INCREMENT, "Increment syntax is unsupported", "Use compound assignment to update a place.", "x++;", "Replace ++ with += 1."),
    (E_PARSE_TAIL_EXPR, "Missing return statement", "Blocks have no value; functions return explicitly.", "fn f() -> i64 { 1 }", "Use return followed by the expression and a semicolon."),
    (E_PARSE_CELL_MEMBER_SEP, "Cell member needs a semicolon", "State, capability and invariant declarations end in semicolons.", "cell c { state: S, }", "Replace the comma with a semicolon."),
    (E_NO_REFERENCE_TYPES, "Reference and pointer syntax is unsupported", "Borrows are second-class and declared at parameter and call sites.", "f(&mut x)", "Use in or inout at a parameter or argument, not as a type."),
    (E_NO_UPDATE_POINT_STMT, "Update point is not a statement", "Update points occur between entry invocations when no cell frames or borrows are live.", "update_point;", "Split the work across multiple entry invocations."),
    (E_BORROW_ESCAPE, "Borrow mode in a type position", "A borrow mode belongs before a parameter name, not inside a type.", "let x: in T = y;", "Keep a value here or declare a second-class borrowed parameter."),
    (E_FILE_KIND, "Program and patch declarations cannot be mixed", "A source file is either a program or exactly one patch declaration.", "struct S {} patch c base #12345678 {}", "Place the single patch in a separate file."),
    (E_IMPORT_MISSING, "Missing import", "A module is used without an import declaration in the same project, or an import names no library listed by the project manifest; a single file imports nothing.", "import text;", "List the library in the manifest's libraries and add import name; to the project that uses it."),
    (E_IMPORT_CYCLE, "Cyclic import", "Libraries form an acyclic graph: a library cannot import itself directly or through other libraries.", "// text imports util, util imports text\nimport text;", "Move the shared declarations into a third library that both import."),
    (E_MODULE_ITEM, "Item not allowed in a module", "A library contains only structs, enums and free functions, no cell, main block, extern or cell function; a project member declares no module-qualified name; pub marks only module declarations.", "pub fn f() -> void {}", "Remove the item or move it into the root program; let the library name qualify its declarations."),
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, to_value};

    #[test]
    fn json_preserves_byte_offsets_and_scalar_columns() {
        let mut diagnostic = Diagnostic {
            code: "E_LEX_UNEXPECTED_CHAR",
            severity: Severity::Error,
            message: "Unexpected character".into(),
            // '@' immediately after 'é'.
            span: Span {
                file: "example.zorn".into(),
                start: 2,
                end: 3,
                line: 1,
                col: 2,
                end_line: 1,
                end_col: 3,
            },
            details: json!({"found": "@"}),
            fixes: vec![],
        };
        let mut expected = json!({
            "code": "E_LEX_UNEXPECTED_CHAR",
            "severity": "error",
            "message": "Unexpected character",
            "span": {"file": "example.zorn", "start": 2, "end": 3,
                     "line": 1, "col": 2, "end_line": 1, "end_col": 3},
            "details": {"found": "@"},
        });
        assert_eq!(to_value(&diagnostic).unwrap(), expected);

        diagnostic.fixes.push(Fix {
            span: diagnostic.span.clone(),
            replacement: "".into(),
            description: "Remove the character".into(),
        });
        expected["fixes"] = json!([{
            "span": expected["span"],
            "replacement": "",
            "description": "Remove the character",
        }]);
        assert_eq!(to_value(&diagnostic).unwrap(), expected);
    }
}
