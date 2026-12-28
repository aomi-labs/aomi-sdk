//! Aomi's built-in guard catalogue, as the package checks see it. Its rows
//! (plain token transfers and approvals, Permit2) are the host's. The checks
//! that need them ask a [`Catalogue`]: the host passes its full one; a
//! builder's local check passes [`LocalCatalogue`] and leaves those checks
//! to publish.

/// The questions the package checks ask of the built-in rows.
pub trait Catalogue: Send + Sync {
    /// Fails when the catalogue cannot be read; every check that may ask it
    /// calls this first.
    fn load(&self) -> anyhow::Result<()>;

    /// Whether the call transfers a catalogue token (anyone's payment), so a
    /// package check on it would refuse everyone's transfers.
    fn shared_transfer(&self, chain_id: u64, token: &str, selector: &str) -> bool;

    /// Whether the catalogue has a row at this deployment and selector.
    fn has_row(&self, chain_id: u64, target: &str, selector: &str) -> bool;
}

/// No rows: checks on catalogue tokens pass here and are refused at publish.
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalCatalogue;

impl Catalogue for LocalCatalogue {
    fn load(&self) -> anyhow::Result<()> {
        Ok(())
    }

    fn shared_transfer(&self, _: u64, _: &str, _: &str) -> bool {
        false
    }

    fn has_row(&self, _: u64, _: &str, _: &str) -> bool {
        false
    }
}
