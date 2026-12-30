//! solana-stake: check an unsigned Marinade staking transaction that a venue
//! built, then stage its instructions for review. Staking by hand needs no
//! code: the skill stages `deposit` against `[contracts.staking]`.

use aomi_sdk::svm::{Pubkey, Transaction};
use aomi_sdk::{Ctx, Family, Outcome, Result, StageTx, Tool, chain, err, output_schema};
use serde_json::json;

// One module per `[contracts.<label>]`, from `generated/descriptor.json`:
// `staking::ADDRESS` is Marinade's program. A package with `[contracts]`
// entries and tools must compile this, or publishing refuses it.
// `package!` below also brings in the contract types (`pool::ADDRESS`, ...).

/// Programs a staking transaction may call besides Marinade: compute budget
/// and the associated token account program (to create the mSOL account).
const HELPERS: &[&str] = &[
    "ComputeBudget111111111111111111111111111111",
    "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL",
];

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub struct StageStakeArgs {
    /// The unsigned transaction, base64, exactly as the venue returned it.
    transaction: String,
}

/// The summary returned with the staged transaction.
#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct Staged {
    action: &'static str,
    /// How many instructions the staged transaction holds.
    instructions: usize,
}

pub struct StageStake;

impl Tool for StageStake {
    const NAME: &'static str = "stage_stake";
    const DESCRIPTION: &'static str =
        "Check an unsigned Marinade staking transaction from a venue and stage it for review.";
    type Args = StageStakeArgs;

    fn output_schema() -> serde_json::Value {
        output_schema::<Staged>()
    }

    async fn run(args: StageStakeArgs, ctx: &Ctx) -> Result<Outcome> {
        let wallet = ctx
            .wallet(Family::Svm)
            .ok_or_else(|| err("no_wallet", "connect a Solana wallet"))?;
        let tx = Transaction::from_base64(&args.transaction)?;
        if !tx.is_unsigned() {
            return Err(err(
                "partly_signed",
                "the transaction already carries a signature",
            ));
        }
        if tx.message.header.required_signatures != 1 {
            return Err(err("extra_signers", "the transaction needs another signer"));
        }
        if tx.message.fee_payer() != &wallet.address.parse::<Pubkey>()? {
            return Err(err(
                "wrong_fee_payer",
                "the fee payer is not the connected wallet",
            ));
        }

        // A v0 message names lookup tables; `resolve` reads them on chain.
        let instructions = match tx.message.lookups.is_empty() {
            true => tx.message.instructions(&[])?,
            false => tx.message.resolve(&chain::svm("mainnet")).await?,
        };
        let staking: Pubkey = staking::ADDRESS
            .iter()
            .find(|(chain, _)| *chain == "solana")
            .map(|(_, address)| *address)
            .ok_or_else(|| {
                err(
                    "not_deployed",
                    "aomi.yaml has no solana address for staking",
                )
            })?
            .parse()?;
        if !instructions.iter().any(|ix| ix.program_id == staking) {
            return Err(err("not_staking", "the transaction does not call Marinade"));
        }
        for ix in &instructions {
            let program = ix.program_id.to_string();
            if ix.program_id != staking && !HELPERS.contains(&program.as_str()) {
                return Err(err(
                    "unexpected_program",
                    format!("the transaction also calls {program}"),
                ));
            }
        }

        let staged = Staged {
            action: "stake",
            instructions: instructions.len(),
        };
        Ok(Outcome::stage(staged).tx(StageTx::svm_ix(json!({
            "instructions": instructions,
            "description": "Stake SOL with Marinade",
            "kind": "stake",
            "version": tx.message.version,
            "address_lookup_tables": tx.message.lookups.iter().map(|l| l.table).collect::<Vec<_>>(),
            "compute_units": null,
            "priority_microlamports": null,
            "commitment": null,
        }))))
    }
}

aomi_sdk::package!(StageStake);

#[cfg(test)]
mod tests {
    #[test]
    fn fixtures() {
        aomi_sdk::testing::run_fixtures!("fixtures");
    }
}
