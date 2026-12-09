//! Outcome builders: `data`, `stage` and `sign`, mapped to the WIT `outcome`
//! (`stage` builds its `prepared` case).

use serde::Serialize;
use serde_json::Value;

use crate::bindings::aomi::package::types::{
    Attachment, DataReply, Erc191Domain, EvmPersonal, EvmTypedData, FailureRule, FollowUp,
    ImageType, NextCall, Outcome as WitOutcome, PreparedReply, PreparedTx, SignReply, SignRequest,
    StageKind, SvmMessage, SvmMessageDomain,
};
use crate::{Error, Image, Result, StageTx, err};

/// The most continuation state a `sign` outcome may carry, in bytes of JSON.
const STATE_CAP: usize = 16 * 1024;

/// What a tool returns. A builder misuse or a serialization failure is kept
/// and surfaces as the tool's error when the call returns.
#[derive(Debug)]
pub struct Outcome {
    result: Result<WitOutcome>,
    #[cfg(feature = "trace")]
    pub(crate) trace: Option<crate::bindings::aomi::package::trace::Summary>,
}

impl Outcome {
    fn new(result: Result<WitOutcome>) -> Self {
        Self {
            result,
            #[cfg(feature = "trace")]
            trace: None,
        }
    }

    /// JSON for the model (or, for a direct tool, the channel).
    pub fn data(value: impl Serialize) -> Self {
        Self::new(json(&value).map(|value| {
            WitOutcome::Data(DataReply {
                value,
                attachments: Vec::new(),
            })
        }))
    }

    /// Attaches an image to a `data` outcome; the host allows two.
    pub fn image(self, image: Image) -> Self {
        self.edit(|o| match o {
            WitOutcome::Data(d) => {
                d.attachments.push(image);
                Ok(())
            }
            _ => Err(misuse("image", "data")),
        })
    }

    /// Transactions for the core staging lanes; add them with [`Outcome::tx`]
    /// and say what to call after one with [`Outcome::then`].
    pub fn stage(summary: impl Serialize) -> Self {
        Self::new(json(&summary).map(|summary| {
            WitOutcome::Prepared(PreparedReply {
                summary,
                txs: Vec::new(),
                failure_rules: Vec::new(),
            })
        }))
    }

    pub fn tx(self, tx: StageTx) -> Self {
        self.edit(|o| match o {
            WitOutcome::Prepared(p) => {
                p.txs.push(tx);
                Ok(())
            }
            _ => Err(misuse("tx", "stage")),
        })
    }

    pub fn failure_rule(self, any_of: &[&str], classification: &str, advice: &str) -> Self {
        self.edit(|o| match o {
            WitOutcome::Prepared(p) => {
                p.failure_rules.push(FailureRule {
                    any_of: any_of.iter().map(|s| s.to_string()).collect(),
                    classification: classification.into(),
                    advice: advice.into(),
                });
                Ok(())
            }
            _ => Err(misuse("failure_rule", "stage")),
        })
    }

    /// One signature request; [`Outcome::then`] is required.
    pub fn sign(summary: impl Serialize, request: SignRequest) -> Self {
        Self::new(json(&summary).map(|summary| {
            WitOutcome::Sign(SignReply {
                summary,
                request,
                then: NextCall {
                    tool: String::new(),
                    note: String::new(),
                    state: String::new(),
                    expires_at: None,
                },
            })
        }))
    }

    /// The `continuation` tool to call next, with its state. On a `sign`
    /// outcome: once signed, with at most 16 KiB of state. On a `stage`
    /// outcome: about the last added transaction (its WIT `follow-up`).
    pub fn then(self, tool: &str, note: &str, state: &impl Serialize) -> Self {
        let state = json(state);
        self.edit(|o| match o {
            WitOutcome::Sign(s) => {
                let state = state?;
                if state.len() > STATE_CAP {
                    return Err(err(
                        "state_too_large",
                        format!(
                            "continuation state is {} bytes; at most {STATE_CAP}",
                            state.len()
                        ),
                    ));
                }
                s.then.tool = tool.into();
                s.then.note = note.into();
                s.then.state = state;
                Ok(())
            }
            WitOutcome::Prepared(p) => {
                let tx = p
                    .txs
                    .last_mut()
                    .ok_or_else(|| err("outcome_invalid", "then() needs a tx() before it"))?;
                tx.follow_up = Some(FollowUp {
                    tool: tool.into(),
                    note: note.into(),
                    data: state?,
                });
                Ok(())
            }
            WitOutcome::Data(_) => Err(misuse("then", "sign or stage")),
        })
    }

    /// Unix seconds; the host caps it at 30 minutes after the outcome.
    pub fn expires_at(self, unix_secs: u64) -> Self {
        self.edit(|o| match o {
            WitOutcome::Sign(s) => {
                s.then.expires_at = Some(unix_secs);
                Ok(())
            }
            _ => Err(misuse("expires_at", "sign")),
        })
    }

    /// The call's trace summary (feature `trace`, engine `^1.2`): sent to the host only
    /// when the call returns this outcome without an error; a later one replaces it. On
    /// `stage` and `sign` outcomes the host shows only its details.
    #[cfg(feature = "trace")]
    pub fn trace(mut self, trace: crate::Trace) -> Self {
        self.trace = Some(trace.0);
        self
    }

    /// The WIT outcome, or the first error a builder kept.
    #[doc(hidden)]
    pub fn wit(self) -> Result<WitOutcome> {
        let o = self.result?;
        if let WitOutcome::Sign(s) = &o
            && s.then.tool.is_empty()
        {
            return Err(err("outcome_invalid", "a sign outcome needs then()"));
        }
        Ok(o)
    }

    fn edit(mut self, f: impl FnOnce(&mut WitOutcome) -> Result<()>) -> Self {
        self.result = self.result.and_then(|mut o| f(&mut o).map(|()| o));
        self
    }
}

fn json(value: &impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

fn misuse(builder: &str, kind: &str) -> Error {
    err(
        "outcome_invalid",
        format!("{builder}() needs a {kind} outcome"),
    )
}

impl Attachment {
    pub fn png(bytes: Vec<u8>) -> Self {
        Self {
            kind: ImageType::Png,
            bytes,
            caption: None,
        }
    }

    pub fn jpeg(bytes: Vec<u8>) -> Self {
        Self {
            kind: ImageType::Jpeg,
            bytes,
            caption: None,
        }
    }

    /// At most 1024 characters.
    pub fn caption(mut self, caption: impl Into<String>) -> Self {
        self.caption = Some(caption.into());
        self
    }
}

impl PreparedTx {
    /// `evm_stage_tx` with its `StageTxParameters`.
    pub fn evm(args: Value) -> Self {
        Self::stage(StageKind::EvmStageTx, args)
    }

    /// `svm_stage_ix` with its `SvmStageIxParameters`.
    pub fn svm_ix(args: Value) -> Self {
        Self::stage(StageKind::SvmStageIx, args)
    }

    /// `svm_stage_tx` with its `SvmStageTxParameters`.
    pub fn svm_tx(args: Value) -> Self {
        Self::stage(StageKind::SvmStageTx, args)
    }

    /// The HTTP record this transaction rests on: [`crate::http::Response::record`].
    pub fn evidence(mut self, record: u32) -> Self {
        self.evidence = Some(record);
        self
    }

    fn stage(stage: StageKind, args: Value) -> Self {
        Self {
            stage,
            args: args.to_string(),
            evidence: None,
            follow_up: None,
        }
    }
}

impl SignRequest {
    /// An EIP-712 typed-data object.
    pub fn typed_data(typed_data: Value, description: impl Into<String>) -> Self {
        Self::EvmTypedData(EvmTypedData {
            typed_data: typed_data.to_string(),
            description: description.into(),
        })
    }

    /// An EIP-191 personal message.
    pub fn personal(
        message: impl Into<String>,
        description: impl Into<String>,
        domain: Erc191Domain,
    ) -> Self {
        Self::EvmPersonal(EvmPersonal {
            message: message.into(),
            description: description.into(),
            domain,
            request_kind: None,
        })
    }

    /// Raw Solana message bytes.
    pub fn svm_message(
        message: Vec<u8>,
        description: impl Into<String>,
        domain: SvmMessageDomain,
    ) -> Self {
        Self::SvmMessage(SvmMessage {
            message,
            description: description.into(),
            domain,
            kind: None,
        })
    }
}
