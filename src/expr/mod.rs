// Layer 3 (expr): depends only on crate::descriptor and crate::storage.

pub mod ast;
pub mod eval;
pub mod parser;

use thiserror::Error;

use crate::storage::StorageError;

pub use ast::{BinaryOp, Expr, UnaryOp};
pub use eval::{SliceProvider, StorageSliceProvider, destagger_slice, eval_expr};
pub use parser::parse_expr;

#[derive(Debug, Error)]
pub enum ExprError {
    #[error("expression is empty")]
    EmptyExpression,

    #[error("expression parse error at byte {pos}: {message}")]
    Parse { pos: usize, message: String },

    #[error("unknown function '{0}' in expression")]
    UnknownFunction(String),

    #[error("function '{func}' expects {expected} argument(s), got {got}")]
    ArityMismatch {
        func: String,
        expected: usize,
        got: usize,
    },

    #[error("invalid argument for '{func}': {message}")]
    InvalidArgument { func: String, message: String },

    #[error("incompatible grid shapes: lhs {lhs:?} vs rhs {rhs:?}")]
    ShapeMismatch {
        lhs: (usize, usize),
        rhs: (usize, usize),
    },

    #[error("expression evaluated to a scalar ({0}) instead of a 2D slice")]
    ScalarResult(f32),

    #[error("storage error while evaluating expression: {0}")]
    Storage(#[from] StorageError),
}
