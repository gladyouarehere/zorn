pub mod ast;
pub mod diag;

mod formatter;
mod lexer;
mod modules;
mod parser;
mod project;

pub use ast::*;
pub use diag::{DIAG_CODES, Diagnostic, Span};
pub use formatter::{SpanKind, SpanMap, SpanMapping, fmt_expr, fmt_program, fmt_program_spanned};
pub use lexer::{Token, TokenKind, keywords, lex};
pub use parser::{parse_expr, parse_program, parse_stmts, parse_type};
pub use modules::{ProjectUnit, Reference, module_names, module_of, parse_modules, resolve_block_module_calls,
    resolve_module_calls, visit_block_references, visit_references};
pub use project::{compose_program, parse_project};
