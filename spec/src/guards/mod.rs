//! The guard rule language (GUARDS.md): what a package declares about the
//! transactions and signatures it may ask for, and the checks a release
//! meets at build and publish. Evaluating a transaction against these rules
//! is the host's.
//!
//! - [`Envelope`]: the capability envelope, whose hash identifies a release.
//! - [`PackageGuards`]: a package's `guards.json`, or what `[contracts]`
//!   compiles to: evaluators, tables, writes, instructions and spenders.
//! - [`SupportedAction`] / [`svm::SvmAction`]: one EVM or Solana row.
//! - [`Catalogue`]: the questions the checks ask of the built-in rows.

mod catalogue;
mod envelope;
mod evm;
pub mod package;
pub mod svm;
pub mod table;

pub use catalogue::{Catalogue, EVALUATORS, EvaluatorIds, Evaluators, evaluators, is_evaluator};
pub use envelope::{
    Contracts, Domain, Envelope, Family, SecretEncoding, SecretOwner, Signature, SignatureKind,
    Slot, SlotUse,
};
pub use evm::{ArgCheck, DeploymentDescriptors, SupportedAction};
pub use package::PackageGuards;
