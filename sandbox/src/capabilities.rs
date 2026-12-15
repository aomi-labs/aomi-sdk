//! Manifest checks shared by the compiled and native fixture runners.

use serde_json::Value;

use crate::{Capabilities, Error, ErrorCode, Family, SignatureDomain, SignatureKind};

/// The part of a WIT signature request used to match a manifest declaration.
pub enum RequestedSignature<'a> {
    EvmTypedData(&'a str),
    EvmMessage,
    SvmMessage,
}

impl Capabilities {
    /// Check the transaction family of a staged leg (numbered from one).
    pub fn check_transaction(&self, family: Family, leg: usize) -> Result<(), Error> {
        if self.transactions.contains(&family) {
            return Ok(());
        }
        Err(Error::new(
            ErrorCode::PreparedNotDeclared,
            format!(
                "leg {leg} is a {family:?} transaction not declared in [capabilities] transactions"
            ),
        ))
    }

    /// Check the kind and, for EIP-712, the domain and primary type before signing.
    pub fn check_signature(
        &self,
        request: RequestedSignature<'_>,
        description: &str,
    ) -> Result<(), Error> {
        if description.trim().is_empty() {
            return Err(trap("a signature request needs a description"));
        }
        let declared = match request {
            RequestedSignature::EvmTypedData(typed) => self.declares_typed_data(typed)?,
            RequestedSignature::EvmMessage => self
                .signatures
                .iter()
                .any(|s| s.kind == SignatureKind::EvmMessage),
            RequestedSignature::SvmMessage => self
                .signatures
                .iter()
                .any(|s| s.kind == SignatureKind::SvmMessage),
        };
        if declared {
            Ok(())
        } else {
            Err(Error::new(
                ErrorCode::SignNotDeclared,
                "signature request not declared in [[capabilities.signatures]]",
            ))
        }
    }

    fn declares_typed_data(&self, typed_data: &str) -> Result<bool, Error> {
        let typed: Value = serde_json::from_str(typed_data).map_err(|e| {
            Error::new(
                ErrorCode::PackageTrap,
                format!("typed data is not JSON: {e}"),
            )
        })?;
        let domain = typed["domain"]
            .as_object()
            .ok_or_else(|| trap("typed data names no domain"))?;
        let chain = domain
            .get("chainId")
            .map(|v| {
                SignatureDomain::chain(v)
                    .ok_or_else(|| trap("typed data domain chainId is invalid"))
            })
            .transpose()?;
        let contract = domain
            .get("verifyingContract")
            .map(|v| {
                v.as_str()
                    .and_then(|s| address(s).ok())
                    .ok_or_else(|| trap("typed data domain verifyingContract is invalid"))
            })
            .transpose()?;
        let primary = typed["primaryType"].as_str().unwrap_or_default();
        Ok(self.signatures.iter().any(|s| {
            s.kind == SignatureKind::EvmTypedData
                && s.primary_types.iter().any(|p| p == primary)
                && s.domains.iter().any(|known| {
                    let matches = |field: &Option<String>, key: &str| {
                        field.as_deref() == domain.get(key).and_then(Value::as_str)
                            || (known.chain_id.is_some() && field.is_none())
                    };
                    known.chain_id == chain
                        && known.verifying_contract.as_deref().map(address).transpose()
                            == Ok(contract)
                        && matches(&known.name, "name")
                        && matches(&known.version, "version")
                })
        }))
    }
}

#[cfg(feature = "runtime")]
impl crate::Outcome {
    /// Apply the manifest to the raw WIT outcome before consuming its payload.
    pub fn check_capabilities(&self, capabilities: &Capabilities) -> Result<(), Error> {
        use crate::bindings::aomi::package::types::{SignRequest, StageKind};
        match self {
            Self::Prepared(reply) => {
                for (i, tx) in reply.txs.iter().enumerate() {
                    let family = match tx.stage {
                        StageKind::EvmStageTx => Family::Evm,
                        StageKind::SvmStageIx | StageKind::SvmStageTx => Family::Svm,
                    };
                    capabilities.check_transaction(family, i + 1)?;
                }
                Ok(())
            }
            Self::Sign(reply) => {
                let (request, description) = match &reply.request {
                    SignRequest::EvmTypedData(r) => (
                        RequestedSignature::EvmTypedData(&r.typed_data),
                        &r.description,
                    ),
                    SignRequest::EvmPersonal(r) => (RequestedSignature::EvmMessage, &r.description),
                    SignRequest::SvmMessage(r) => (RequestedSignature::SvmMessage, &r.description),
                };
                capabilities.check_signature(request, description)
            }
            Self::Data(_) => Ok(()),
        }
    }
}

fn trap(message: &str) -> Error {
    Error::new(ErrorCode::PackageTrap, message)
}

// The host parses an alloy Address: exactly 20 hex bytes, optionally prefixed by `0x`.
fn address(text: &str) -> Result<[u8; 20], hex::FromHexError> {
    use hex::FromHex;
    <[u8; 20]>::from_hex(text.strip_prefix("0x").unwrap_or(text))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn capabilities() -> Capabilities {
        serde_json::from_value(json!({
            "transactions": ["evm"],
            "signatures": [
                {"kind":"evm-message"},
                {"kind":"evm-typed-data", "primary_types":["Order"], "domains":[
                    {"chain_id":1, "verifying_contract": "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}
                ]},
                {"kind":"evm-typed-data", "primary_types":["Burn"], "domains":[
                    {"name":"Wallet", "version":"1"}
                ]}
            ]
        })).unwrap()
    }

    #[test]
    fn personal_and_solana_messages_require_their_own_kind() {
        let mut caps = capabilities();
        assert!(
            caps.check_signature(RequestedSignature::EvmMessage, "Sign in")
                .is_ok()
        );
        assert_eq!(
            caps.check_signature(RequestedSignature::SvmMessage, "Sign in")
                .unwrap_err()
                .code,
            ErrorCode::SignNotDeclared
        );
        caps.signatures[0].kind = SignatureKind::SvmMessage;
        assert!(
            caps.check_signature(RequestedSignature::SvmMessage, "Sign in")
                .is_ok()
        );
        assert_eq!(
            caps.check_signature(RequestedSignature::EvmMessage, "Sign in")
                .unwrap_err()
                .code,
            ErrorCode::SignNotDeclared
        );
    }

    #[test]
    fn typed_data_requires_a_domain_and_type_from_the_same_declaration() {
        let caps = capabilities();
        let check = |kind, domain| {
            let typed = json!({"domain":domain, "primaryType":kind}).to_string();
            caps.check_signature(RequestedSignature::EvmTypedData(&typed), "Sign order")
                .map_err(|e| e.code)
        };
        let bound = json!({"chainId":"0x1", "verifyingContract":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "name":"Venue", "version":"2"});
        let independent = json!({"name":"Wallet", "version":"1"});
        assert_eq!(check("Order", bound.clone()), Ok(()));
        assert_eq!(check("Burn", independent.clone()), Ok(()));
        for (kind, domain) in [
            ("Burn", bound.clone()),
            ("Order", independent),
            ("Burn", json!({"name":"Wallet","version":"2"})),
            ("Burn", json!({"name":"Wallet","version":"1","chainId":1})),
            (
                "Order",
                json!({"chainId":"1", "verifyingContract":"0x1111111111111111111111111111111111111111"}),
            ),
            (
                "Order",
                json!({"chainId":2, "verifyingContract":bound["verifyingContract"]}),
            ),
        ] {
            assert_eq!(check(kind, domain), Err(ErrorCode::SignNotDeclared));
        }
        for domain in [
            Value::Null,
            json!({"chainId":"bad"}),
            json!({"verifyingContract":"0x1"}),
        ] {
            assert_eq!(check("Order", domain), Err(ErrorCode::PackageTrap));
        }
    }
}
