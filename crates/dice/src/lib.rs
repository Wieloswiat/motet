#![forbid(unsafe_code)]
//! Dice notation for Motet.
//!
//! A subset of standard notation to start (backend plan, "Dice"): `NdM`,
//! `d%`, fudge dice `dF`, integer `+ - *` with parentheses, keep and drop
//! highest or lowest (`kh kl dh dl`), exploding on the maximum face (`!`), and
//! successes against an explicit comparison (`>= <= > < =`). Integers only,
//! since atproto records have no floats, and caps on generated values, die
//! sides and rejection-sampling words so no expression can run away.
//!
//! The pieces are separate on purpose:
//!
//! - [`parse()`] turns text into an [`Expr`], and [`Expr`]'s `Display` writes
//!   the canonical form back (`parse(e.to_string()) == e`).
//! - [`Expr::bounds`] computes the range a total can fall in without rolling.
//! - [`Expr::roll`] evaluates against a fallible [`Source`], such as
//!   [`SeededSource`] over a 32-byte seed.
//!
//! [`GRAMMAR_VERSION`] and [`SEED_ALGORITHM_VERSION`] go in roll results so a
//! later grammar or stream never reinterprets an old roll.

mod eval;
mod expr;
mod parse;
mod seed;

pub use eval::{Group, Limits, Roll, RollError, Source, SourceError, Value};
pub use expr::{BinOp, Bounds, CmpOp, Comparison, Dice, Die, Expr, Keep};
pub use parse::{MAX_LEN, ParseError, parse};
pub use seed::{SEED_ALGORITHM_VERSION, SEED_LEN, SeededSource, chacha20_block, uniform};

/// Identifies this grammar and its semantics in roll results.
pub const GRAMMAR_VERSION: &str = "motet-dice/1";
