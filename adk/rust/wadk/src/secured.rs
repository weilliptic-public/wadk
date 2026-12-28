//! `#[tenancy_user]`/`#[tenancy_admin]`'s parameter mode: a method tagged
//! with either, carrying a `SecuredOrg`-typed parameter, is checked against
//! *this call's* own arguments, not a compile-time literal. Needed for
//! multi-tenant applets (e.g. `codensics`) that serve many orgs from a
//! single deployment and decide which on each call.
//!
//! Plain type aliases, not newtype wrappers — this keeps them serde-wire
//! identical to `String`/`Option<String>` with zero custom (de)serialization
//! code. The `wadk::macros` proc-macro looks for the literal type name written
//! in source (`SecuredOrg`/`SecuredSubgroup`), not the resolved/aliased type,
//! so a plain alias is sufficient — no need for a distinct wrapper struct.
//!
//! Neither parameter is trusted on its own. The macro requires the org
//! (and, whenever the caller's own `Runtime::org()` claim names a subgroup,
//! the subgroup too) to match `Runtime::org()` exactly before using it to
//! select which Identity applet and key to check — a caller can only ever
//! act as the org/subgroup they actually signed for, never one they merely
//! pass as an argument.
/// Org name argument checked by the `#[tenancy_*]` macros against `Runtime::org()`.
pub type SecuredOrg = String;
/// Optional subgroup argument checked by the `#[tenancy_*]` macros against `Runtime::org()`.
pub type SecuredSubgroup = Option<String>;

/// Outcome of one `#[secured_user]`/`#[secured_admin]` condition, or of a
/// whole expression: `Some(true)`/`Some(false)` when the caller definitely
/// does or does not hold the required purpose, `None` when the check could
/// not be completed (the group's Identity applet or key manager is missing,
/// or a cross-contract call failed).
///
/// Combined with [`secured_and`]/[`secured_or`]/[`secured_not`] (three-valued,
/// Kleene logic), and access is granted only when the whole expression comes
/// out `Some(true)`. Keeping "unknown" separate from "false" is what keeps
/// `!` fail-closed: `!"contractors.weil"` must not grant access just because
/// the contractors group could not be checked. For an expression without
/// `!`, the result is exactly what treating every unknown as `false` gives.
pub type SecuredOutcome = Option<bool>;

/// `lhs & rhs`. `rhs` is evaluated only when `lhs` has not already decided
/// the result (`Some(false)`), so a decided `&` skips its cross-contract calls.
pub fn secured_and(lhs: SecuredOutcome, rhs: impl FnOnce() -> SecuredOutcome) -> SecuredOutcome {
    if lhs == Some(false) {
        return Some(false);
    }

    match (lhs, rhs()) {
        (_, Some(false)) => Some(false),
        (Some(true), Some(true)) => Some(true),
        _ => None,
    }
}

/// `lhs | rhs`. `rhs` is evaluated only when `lhs` has not already decided
/// the result (`Some(true)`).
pub fn secured_or(lhs: SecuredOutcome, rhs: impl FnOnce() -> SecuredOutcome) -> SecuredOutcome {
    if lhs == Some(true) {
        return Some(true);
    }

    match (lhs, rhs()) {
        (_, Some(true)) => Some(true),
        (Some(false), Some(false)) => Some(false),
        _ => None,
    }
}

/// `!inner`. Unknown stays unknown.
pub fn secured_not(inner: SecuredOutcome) -> SecuredOutcome {
    inner.map(|value| !value)
}

#[cfg(test)]
mod tests {
    use super::{secured_and, secured_not, secured_or, SecuredOutcome};
    use std::cell::Cell;

    const T: SecuredOutcome = Some(true);
    const F: SecuredOutcome = Some(false);
    const U: SecuredOutcome = None;

    #[test]
    fn and_truth_table() {
        let table = [
            (T, T, T),
            (T, F, F),
            (T, U, U),
            (F, T, F),
            (F, F, F),
            (F, U, F),
            (U, T, U),
            (U, F, F),
            (U, U, U),
        ];
        for (lhs, rhs, expected) in table {
            assert_eq!(secured_and(lhs, || rhs), expected, "{:?} & {:?}", lhs, rhs);
        }
    }

    #[test]
    fn or_truth_table() {
        let table = [
            (T, T, T),
            (T, F, T),
            (T, U, T),
            (F, T, T),
            (F, F, F),
            (F, U, U),
            (U, T, T),
            (U, F, U),
            (U, U, U),
        ];
        for (lhs, rhs, expected) in table {
            assert_eq!(secured_or(lhs, || rhs), expected, "{:?} | {:?}", lhs, rhs);
        }
    }

    #[test]
    fn not_truth_table() {
        assert_eq!(secured_not(T), F);
        assert_eq!(secured_not(F), T);
        assert_eq!(secured_not(U), U);
    }

    #[test]
    fn decided_left_operand_skips_the_right() {
        for (lhs, skips_for_and, skips_for_or) in
            [(T, false, true), (F, true, false), (U, false, false)]
        {
            let called = Cell::new(false);
            secured_and(lhs, || {
                called.set(true);
                T
            });
            assert_eq!(called.get(), !skips_for_and, "& with lhs {:?}", lhs);

            let called = Cell::new(false);
            secured_or(lhs, || {
                called.set(true);
                F
            });
            assert_eq!(called.get(), !skips_for_or, "| with lhs {:?}", lhs);
        }
    }

    #[test]
    fn negation_of_an_unknown_condition_never_grants() {
        // "engg.weil" & !"contractors.weil", with the contractors check failing
        assert_eq!(secured_and(T, || secured_not(U)), U);
        // !("a" | "b"), with "a" unknown and "b" false
        assert_eq!(secured_not(secured_or(U, || F)), U);
    }
}
