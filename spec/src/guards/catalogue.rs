//! Aomi's built-in guard catalogue, as the package checks see it. The
//! evaluator ids are public ([`evaluators.json`](self::EVALUATORS), checked
//! against the host's catalogue by a host test); the rows (deployments,
//! selectors, programs) are the host's. The checks that need rows ask a
//! [`Catalogue`]: the host passes its full one, so building and publishing
//! on the server judge exactly as before; a builder's local check passes
//! [`EvaluatorIds`], which knows the ids only and leaves the row checks to
//! publish.
use serde::Deserialize;

use super::SupportedAction;

/// The questions the package checks ask of the built-in rows.
pub trait Catalogue: Send + Sync {
    /// Fails when the catalogue cannot be read; every check that may ask it
    /// calls this first.
    fn load(&self) -> anyhow::Result<()>;

    /// `rows`, extra deployments of builtin evaluator `evaluator`
    /// (`evm/<protocol>`), each a built-in row with another target and a
    /// pinned code hash.
    fn deployments(&self, evaluator: &str, rows: &[SupportedAction]) -> anyhow::Result<()>;

    /// Whether the call transfers a catalogue token (anyone's payment), so a
    /// package check on it would refuse everyone's transfers.
    fn shared_transfer(&self, chain_id: u64, token: &str, selector: &str) -> bool;

    /// Whether the catalogue has a row at this deployment and selector.
    fn has_row(&self, chain_id: u64, target: &str, selector: &str) -> bool;

    /// Whether builtin evaluator `evaluator` (`evm/<protocol>`) has the row
    /// at this deployment and selector, so a `verify` write there adds to it.
    fn verifies(&self, evaluator: &str, chain_id: u64, target: &str, selector: &str) -> bool;

    /// Whether builtin evaluator `evaluator` (`svm/<protocol>`) has a row
    /// for this program whose dispatch prefix starts `data`.
    fn verifies_ix(&self, evaluator: &str, program_id: &str, data: &[u8]) -> bool;
}

/// The public catalogue: evaluator ids only. Row checks pass here and run
/// at publish, against the host's rows: deployments are not compared with
/// built-in rows, checks on catalogue tokens are not refused, and every
/// `verify` write counts as covered.
#[derive(Clone, Copy, Debug, Default)]
pub struct EvaluatorIds;

impl Catalogue for EvaluatorIds {
    fn load(&self) -> anyhow::Result<()> {
        evaluators().map(drop)
    }

    fn deployments(&self, _: &str, _: &[SupportedAction]) -> anyhow::Result<()> {
        Ok(())
    }

    fn shared_transfer(&self, _: u64, _: &str, _: &str) -> bool {
        false
    }

    fn has_row(&self, _: u64, _: &str, _: &str) -> bool {
        false
    }

    fn verifies(&self, _: &str, _: u64, _: &str, _: &str) -> bool {
        true
    }

    fn verifies_ix(&self, _: &str, _: &str, _: &[u8]) -> bool {
        true
    }
}

/// The committed list of built-in evaluator ids, by family.
pub const EVALUATORS: &str = include_str!("evaluators.json");

/// [`EVALUATORS`] read: the format version and the protocols of each family,
/// sorted.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evaluators {
    /// Raised whenever the list changes.
    pub version: u32,
    pub evm: Vec<String>,
    pub svm: Vec<String>,
}

/// The committed evaluator ids, parsed once per process.
pub fn evaluators() -> anyhow::Result<&'static Evaluators> {
    static IDS: std::sync::LazyLock<Result<Evaluators, String>> =
        std::sync::LazyLock::new(|| serde_json::from_str(EVALUATORS).map_err(|e| e.to_string()));
    IDS.as_ref().map_err(|error| anyhow::anyhow!("{error}"))
}

/// Whether `id`, `evm/<protocol>` or `svm/<protocol>`, is a catalogue
/// evaluator.
pub fn is_evaluator(id: &str) -> anyhow::Result<bool> {
    let ids = evaluators()?;
    Ok(match id.split_once('/') {
        Some(("evm", protocol)) => ids.evm.iter().any(|p| p == protocol),
        Some(("svm", protocol)) => ids.svm.iter().any(|p| p == protocol),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_committed_ids_are_sorted_and_unique() {
        let ids = evaluators().unwrap();
        for list in [&ids.evm, &ids.svm] {
            assert!(!list.is_empty());
            assert!(list.windows(2).all(|w| w[0] < w[1]), "{list:?}");
        }
        assert!(is_evaluator("evm/aave").unwrap());
        assert!(is_evaluator("svm/jupiter").unwrap());
        assert!(!is_evaluator("evm/jupiter").unwrap());
        assert!(!is_evaluator("aave").unwrap());
    }
}
