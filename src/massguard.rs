//! Mass-removal guard — card C2 step 8.
//!
//! Card wording (governs; comment 325 flagged the divergence from the
//! reference implementation — resolution pending): a new index versus the
//! local catalog that drops **more than 5% or more than 25 pubs** is
//! held with a warning. The guard never deletes anything — "hold" means
//! the refresh does not proceed until an operator confirms.
//!
//! Pure function over id sets; the catalog-refresh flow (M2) calls it
//! before committing any replacement index.
#![allow(dead_code)] // staged for M2's refresh flow; card C2 lands the guard + unit tests now.

/// Drop fraction (percent) above which a refresh is held.
pub const MAX_DROP_PERCENT: f64 = 5.0;
/// Absolute dropped-pub count above which a refresh is held.
pub const MAX_DROP_COUNT: usize = 25;

/// Verdict of a removal check.
#[derive(Clone, Debug, PartialEq)]
pub struct GuardVerdict {
    /// True → hold the refresh and warn; never delete.
    pub held: bool,
    pub dropped: usize,
    pub dropped_percent: f64,
    pub warning: Option<String>,
}

/// Compare an incoming id set against the local catalog's ids.
pub fn check(old_ids: &[String], new_ids: &[String]) -> GuardVerdict {
    use std::collections::HashSet;
    let incoming: HashSet<&String> = new_ids.iter().collect();
    let dropped: Vec<&String> = old_ids
        .iter()
        .filter(|id| !incoming.contains(*id))
        .collect();
    let count = dropped.len();
    let percent = if old_ids.is_empty() {
        0.0
    } else {
        count as f64 * 100.0 / old_ids.len() as f64
    };
    let held = percent > MAX_DROP_PERCENT || count > MAX_DROP_COUNT;
    let warning = held.then(|| {
        let listed: Vec<&str> = dropped.iter().take(10).map(|id| id.as_str()).collect();
        format!(
            "mass-removal guard: incoming index drops {count} of {} pubs ({percent:.2}%) — hold, do not delete; first drops: {}",
            old_ids.len(),
            listed.join(", ")
        )
    });
    GuardVerdict {
        held,
        dropped: count,
        dropped_percent: percent,
        warning,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(prefix: &str, count: usize) -> Vec<String> {
        (0..count).map(|i| format!("pub_{prefix}_{i}")).collect()
    }

    #[test]
    fn no_drops_never_holds() {
        let old = ids("old", 100);
        let verdict = check(&old, &old);
        assert!(!verdict.held);
        assert_eq!(verdict.dropped, 0);
        assert_eq!(verdict.warning, None);
    }

    #[test]
    fn empty_catalog_never_holds() {
        let verdict = check(&[], &ids("new", 10));
        assert!(!verdict.held);
        assert_eq!(verdict.dropped, 0);
    }

    #[test]
    fn exactly_five_percent_does_not_hold() {
        // 5 of 100 = 5.00% — not > 5%, and 5 ≤ 25 → proceed.
        let old = ids("old", 100);
        let mut new = old.clone();
        new.drain(95..100); // drop 5
        let verdict = check(&old, &new);
        assert!(!verdict.held, "exactly 5% must not hold: {verdict:?}");
    }

    #[test]
    fn just_over_five_percent_holds_on_percent_alone() {
        // 6 of 100 = 6% > 5% (count 6 ≤ 25) → the percent rule alone holds.
        let old = ids("old", 100);
        let mut new = old.clone();
        new.drain(94..100); // drop 6
        let verdict = check(&old, &new);
        assert!(verdict.held);
        assert_eq!(verdict.dropped, 6);
        assert!(verdict.warning.unwrap().contains("drops 6"));
    }

    #[test]
    fn twenty_six_drops_holds_on_count_alone() {
        // 26 of 10_000 = 0.26% (< 5%) but 26 > 25 → the count rule holds.
        let old = ids("old", 10_000);
        let mut new = old.clone();
        new.drain(9974..); // drop 26
        let verdict = check(&old, &new);
        assert!(verdict.held);
        assert_eq!(verdict.dropped, 26);
        assert!(verdict.dropped_percent < 1.0);
    }

    #[test]
    fn exactly_twenty_five_drops_does_not_hold() {
        // 25 of 10_000 = 0.25% and 25 is not > 25 → proceed.
        let old = ids("old", 10_000);
        let mut new = old.clone();
        new.drain(9975..); // drop 25
        let verdict = check(&old, &new);
        assert!(!verdict.held, "exactly 25 must not hold: {verdict:?}");
    }

    #[test]
    fn warning_lists_first_drops() {
        let old = ids("old", 100);
        let mut new = old.clone();
        new.drain(94..100); // drops pub_old_94..99
        let verdict = check(&old, &new);
        let warning = verdict.warning.expect("warning");
        assert!(warning.contains("pub_old_94"), "{warning}");
        assert!(warning.contains("do not delete"), "{warning}");
    }
}
