//! Seeded dice issuance helpers for the tenor.
//!
//! A post's simple roll is decided in one transaction. Only the result is
//! durable. Separate, restricted requests need a resumable reservation:
//!
//! `OS` entropy is drawn and sealed under [`MasterKey`] *before* a request is
//! accepted into [`motet_rules::dice::Dice`]. If `OS` randomness fails, the
//! request is not reserved and no restricted slot is consumed. Once accepted,
//! evaluation runs deterministically from the unsealed 32-byte seed through
//! [`SeededSource`].

mod issuance;

pub use issuance::{REQUEST_PUBLIC, RequestError, record_public};

use motet_dice::{Dice, Die, Expr, Limits, Roll, RollError, SEED_LEN, SeededSource};
use motet_lexicons::at_motet_pilot_dicedefs::{Request as RollRequest, Result as RollResult};
use motet_rules::Did;
use motet_rules::dice::{Failure, RequestKey};

use crate::keys::{KeyError, MasterKey};

/// Draws a 32-byte seed from the `OS` random source without panicking.
pub fn draw_seed() -> Result<[u8; SEED_LEN], KeyError> {
    draw_seed_with(|buf| getrandom::fill(buf).map_err(|_| ()))
}

fn draw_seed_with(fill: impl FnOnce(&mut [u8; SEED_LEN]) -> Result<(), ()>) -> Result<[u8; SEED_LEN], KeyError> {
    let mut seed = [0_u8; SEED_LEN];
    fill(&mut seed).map_err(|()| KeyError::Random)?;
    Ok(seed)
}

/// Only for new admissions. A failed draw aborts the transaction before
/// any acknowledgement, so no publication worker ever needs the seed.
pub(crate) fn roll_post(request: &RollRequest) -> Option<RollResult> {
    if !request.is_simple() {
        return None;
    }
    let dice = Expr::Dice(Dice {
        count: u32::try_from(request.count).ok()?,
        die: Die::Sides(u32::try_from(request.sides).ok()?),
        explode: false,
        keep: None,
        success: None,
    });
    let roll = evaluate_seeded(draw_seed().ok()?, &dice, Limits::default()).ok()?;
    let group = roll.groups.into_iter().next()?;
    Some(RollResult {
        count: request.count,
        sides: request.sides,
        modifier: request.modifier,
        faces: group.values.into_iter().map(|value| value.face).collect(),
        total: roll.total + request.modifier,
        extra: serde_json::Map::new(),
    })
}

/// Draws a fresh 32-byte seed and seals it for `(world, request)`.
pub fn seal_fresh_seed(master: &MasterKey, world: &Did, request: &RequestKey) -> Result<Vec<u8>, KeyError> {
    let seed = draw_seed()?;
    master.seal_dice_seed(world, request, &seed)
}

/// Evaluates `expr` deterministically from a 32-byte seed.
pub fn evaluate_seeded(seed: [u8; SEED_LEN], expr: &Expr, limits: Limits) -> Result<Roll, RollError> {
    expr.roll(&mut SeededSource::new(seed), limits)
}

/// Unseals `sealed_seed` for `(world, request)` and evaluates `expr` deterministically.
pub fn evaluate_sealed(
    master: &MasterKey,
    world: &Did,
    request: &RequestKey,
    sealed_seed: &[u8],
    expr: &Expr,
    limits: Limits,
) -> Result<Result<Roll, RollError>, KeyError> {
    let seed = master.unseal_dice_seed(world, request, sealed_seed)?;
    Ok(evaluate_seeded(seed, expr, limits))
}

/// Maps deterministic evaluation errors to terminal [`Failure`] codes.
/// Returns `None` for [`RollError::SourceFailed`], which is an infrastructure fault.
#[must_use]
pub fn failure_code(error: &RollError) -> Option<Failure> {
    match error {
        RollError::Empty | RollError::Explode(_) => Some(Failure::InvalidNotation),
        RollError::TooManyValues(_) | RollError::TooManySides(_) => Some(Failure::LimitsExceeded),
        RollError::Overflow => Some(Failure::ArithmeticOverflow),
        RollError::EntropyBudgetExhausted(_) => Some(Failure::EntropyBudgetExhausted),
        RollError::SourceFailed => None,
    }
}

#[cfg(test)]
mod tests {
    use motet_dice::{Limits, RollError, parse};
    use motet_rules::dice::Failure;

    use super::{KeyError, draw_seed, draw_seed_with, evaluate_seeded, failure_code};

    /// `OS` entropy failure surfaces as `KeyError::Random` before reservation.
    /// Catches panicking on `getrandom` failure or returning an all-zero seed.
    #[test]
    fn entropy_failure_returns_error_without_panicking() {
        let err = draw_seed_with(|_| Err(())).expect_err("failed entropy source must error");
        assert!(matches!(err, KeyError::Random));
        assert!(draw_seed().is_ok());
    }

    /// Deterministic evaluation maps roll errors to their exact terminal failure codes.
    /// Catches misclassifying budget exhaustion or treating source failure as a player failure.
    #[test]
    fn roll_errors_map_to_expected_terminal_failures() {
        let explode = parse("1d1!").expect("valid syntax");
        let err = evaluate_seeded([1; 32], &explode, Limits::default()).expect_err("1d1! cannot stop");
        assert_eq!(failure_code(&err), Some(Failure::InvalidNotation));

        let budget_zero = Limits {
            entropy_words: 0,
            ..Limits::default()
        };
        let d6 = parse("1d6").expect("valid syntax");
        let err = evaluate_seeded([1; 32], &d6, budget_zero).expect_err("zero word budget must fail");
        assert_eq!(failure_code(&err), Some(Failure::EntropyBudgetExhausted));
        assert_eq!(failure_code(&RollError::SourceFailed), None);
    }
}
