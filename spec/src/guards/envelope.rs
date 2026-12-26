//! The capability envelope (GUARDS.md A2): what a release may reach. Its
//! hash identifies it; the structure lets a new release be compared with the
//! approved one, since a same-or-narrower envelope keeps the verified mark.

use std::collections::BTreeMap;

use crate::vocabulary::{wildcard_family, word};

pub use aomi_sandbox::{Family, HttpGrant, SecretEncoding, SecretOwner, SignatureKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Hosts, secret slots with owner, use and hosts, transaction families,
/// signature capabilities, the guards file digest, the `[contracts]`
/// boundary and the hash of what the release derives from them. Every list is sorted by canonical JSON without repeats, so order
/// in `aomi.yaml` does not count; the description, skills, pacing and limits
/// are not part of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub hosts: Vec<String>,
    pub secrets: Vec<Slot>,
    pub transactions: Vec<Family>,
    pub signatures: Vec<Signature>,
    /// Managed signing is a separate capability. Preserve the hash of
    /// releases that predate it, including already approved envelopes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wallet: Option<aomi_sandbox::WalletPolicy>,
    /// An operator approves the exact bundle implementing this wallet policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_release: Option<String>,
    /// sha256 (hex) of the guards file.
    pub guards: Option<String>,
    /// Left out of the JSON for a release without `[contracts]`, so it hashes
    /// as it always has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contracts: Option<Contracts>,
    /// sha256 (hex) of the canonical `{descriptor, guards}` the release row
    /// stores and both readers act on: its compiled guards and its typed
    /// descriptor ([`Envelope::derive`]). Left out of the JSON for a release
    /// that derives neither, so it hashes as it always has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derived: Option<String>,
    /// `permissions.readers`: the HTTP each reader may send, by reader. Left
    /// out of the JSON for a release without it, so it hashes as it always has.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub readers: BTreeMap<String, Vec<HttpGrant>>,
}

/// The verification boundary of a release with `[contracts]` (D6): what the
/// host and the Commit Service evaluate, not the bytes it was written in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contracts {
    /// sha256 (hex) of the compiled `descriptor.json`.
    pub descriptor: String,
    /// sha256 (hex) of each interface file's canonical JSON, by path.
    pub interfaces: BTreeMap<String, String>,
    /// `[package] chains`, with wildcards encoded as bare family words in the hash.
    pub chains: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    pub name: String,
    pub owner: SecretOwner,
    #[serde(rename = "use")]
    pub used: SlotUse,
    pub hosts: Vec<String>,
}

/// How a slot reaches the call: a header (lowercased name), a query
/// parameter, an HMAC key or revealed to the package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SlotUse {
    Header {
        header: String,
        format: Option<String>,
    },
    Query {
        query: String,
    },
    Hmac {
        hmac: SecretEncoding,
    },
    Reveal {
        reveal: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    pub kind: SignatureKind,
    pub domains: Vec<Domain>,
    pub primary_types: Vec<String>,
}

/// Fields a domain leaves out are left out of the JSON, so a chain-bound
/// domain hashes as it always has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Domain {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain_id: Option<u64>,
    /// Lowercased.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verifying_contract: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl Envelope {
    /// The envelope of these capabilities, every list (and each slot's
    /// hosts, each signature's domains and primary types) sorted by
    /// canonical JSON without repeats; `guards` is the guards file's bytes.
    pub fn new(
        hosts: impl IntoIterator<Item = String>,
        secrets: impl IntoIterator<Item = Slot>,
        transactions: impl IntoIterator<Item = Family>,
        signatures: impl IntoIterator<Item = Signature>,
        guards: Option<&[u8]>,
        contracts: Option<Contracts>,
    ) -> Self {
        let secrets = secrets.into_iter().map(|slot| Slot {
            hosts: set(slot.hosts),
            ..slot
        });
        let signatures = signatures.into_iter().map(|signature| Signature {
            domains: set(signature.domains),
            primary_types: set(signature.primary_types),
            ..signature
        });
        Self {
            hosts: set(hosts),
            secrets: set(secrets),
            transactions: set(transactions),
            signatures: set(signatures),
            wallet: None,
            service_release: None,
            guards: guards.map(|bytes| hex::encode(Sha256::digest(bytes))),
            contracts: contracts.map(|contracts| Contracts {
                // Hashed in the old bare spelling, so stored approvals still match.
                chains: set(contracts.chains.into_iter().map(|chain| {
                    match wildcard_family(&chain) {
                        Some(f) => word(f).to_owned(),
                        None => chain,
                    }
                })),
                ..contracts
            }),
            derived: None,
            readers: BTreeMap::new(),
        }
    }

    /// This envelope with what each reader may send.
    pub fn with_readers(self, readers: &BTreeMap<String, Vec<HttpGrant>>) -> Self {
        let readers = readers
            .iter()
            .map(|(name, g)| (name.clone(), set(g.clone())));
        Self {
            readers: readers.collect(),
            ..self
        }
    }

    /// This envelope binding the `guards` and `descriptor` a release row
    /// stores, so its approval covers them too.
    pub fn with_derived(self, guards: Option<&Value>, descriptor: Option<&Value>) -> Self {
        Self {
            derived: Self::derive(guards, descriptor),
            ..self
        }
    }

    /// sha256 (hex) of the canonical `{descriptor, guards}`; `None` when a
    /// release has neither.
    pub fn derive(guards: Option<&Value>, descriptor: Option<&Value>) -> Option<String> {
        (guards.is_some() || descriptor.is_some()).then(|| {
            let value = serde_json::json!({"descriptor": descriptor, "guards": guards});
            hex::encode(Sha256::digest(canonical(&value)))
        })
    }

    /// The derived hash of a release stored as `(hash, json)` with `guards`
    /// and `descriptor`, once its JSON is that hash (`sha256:<hex>`) and
    /// binds exactly them. A release that declares guards or `[contracts]`
    /// must bind them: rows stored before the hash fail closed until the
    /// release is published again.
    pub fn bound(
        stored: (&str, &Value),
        guards: Option<&Value>,
        descriptor: Option<&Value>,
    ) -> anyhow::Result<Option<String>> {
        let envelope: Self = serde_json::from_value(stored.1.clone())?;
        anyhow::ensure!(
            stored.0.strip_prefix("sha256:") == Some(envelope.hash().as_str()),
            "the release's envelope is not its hash"
        );
        let derived = Self::derive(guards, descriptor);
        anyhow::ensure!(
            envelope.derived == derived
                && (derived.is_some()
                    || (envelope.guards.is_none() && envelope.contracts.is_none())),
            "the release's guards or descriptor are not the ones its envelope binds; publish it again"
        );
        Ok(derived)
    }

    /// sha256 (hex) of the envelope's canonical JSON.
    pub fn hash(&self) -> String {
        hex::encode(Sha256::digest(canonical(&self.json())))
    }

    pub fn json(&self) -> Value {
        serde_json::to_value(self).unwrap_or_default()
    }

    /// GUARDS A2 as amended: a release's envelope, stored as its hash and
    /// JSON, is verified when it is the approved one or narrower. The
    /// approved hash is the mark: without it nothing is verified, whatever
    /// approved JSON remains, so clearing it revokes.
    pub fn verified(release: (&str, &Value), approved: (Option<&str>, Option<&Value>)) -> bool {
        if approved.0.is_some_and(|hash| hash == release.0) {
            return true;
        }
        let ours = serde_json::from_value::<Self>(release.1.clone()).ok();
        matches!((ours, Self::approved(approved)), (Some(ours), Some(theirs)) if ours.within(&theirs))
    }

    /// The approved envelope stored as `(hash, json)`, once its JSON is
    /// that hash (`sha256:<hex>`).
    pub fn approved(approved: (Option<&str>, Option<&Value>)) -> Option<Self> {
        let hash = approved.0?.strip_prefix("sha256:")?;
        let envelope = serde_json::from_value::<Self>(approved.1?.clone()).ok()?;
        (envelope.hash() == hash).then_some(envelope)
    }

    /// Same or narrower than `approved`: every host, transaction family and
    /// signature kind is approved; each slot has an approved slot of the same
    /// name, owner and use whose hosts cover its own; each signature's domains
    /// and primary types are within an approved one of its kind; the guards
    /// file, the `[contracts]` boundary and the derived hash are the same, and
    /// each reader's requests are approved ones.
    pub fn within(&self, approved: &Self) -> bool {
        let subset = |ours: &[String], theirs: &[String]| ours.iter().all(|x| theirs.contains(x));
        let slots = self.secrets.iter().all(|slot| {
            approved.secrets.iter().any(|a| {
                a.name == slot.name
                    && a.owner == slot.owner
                    && a.used == slot.used
                    && subset(&slot.hosts, &a.hosts)
            })
        });
        let signatures = self.signatures.iter().all(|signature| {
            approved.signatures.iter().any(|a| {
                a.kind == signature.kind
                    && signature.domains.iter().all(|d| a.domains.contains(d))
                    && subset(&signature.primary_types, &a.primary_types)
            })
        });
        // Readers without a list are not run for an agent's own code, so a
        // first list widens the release.
        let readers = self.readers.iter().all(|(name, grants)| {
            (approved.readers.get(name)).is_some_and(|a| grants.iter().all(|g| a.contains(g)))
        });
        let wallet = self.wallet.as_ref().is_none_or(|policy| {
            approved.wallet.as_ref().is_some_and(|prior| {
                self.service_release.is_some()
                    && self.service_release == approved.service_release
                    && policy.agent == prior.agent
                    && policy.default == prior.default
                    && policy.make_on == prior.make_on
                    && policy.hosts.iter().all(|host| prior.hosts.contains(host))
                    && (!policy.portfolio || prior.portfolio)
                    && (policy.ask_only || !prior.ask_only)
            })
        });
        subset(&self.hosts, &approved.hosts)
            && readers
            && (approved.readers.is_empty() || !self.readers.is_empty())
            && wallet
            && slots
            && self
                .transactions
                .iter()
                .all(|family| approved.transactions.contains(family))
            && signatures
            && self.guards == approved.guards
            && self.contracts == approved.contracts
            && self.derived == approved.derived
    }
}

/// The items sorted by canonical JSON, repeats dropped.
fn set<T: Serialize>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut items: Vec<(Vec<u8>, T)> = items
        .into_iter()
        .map(|item| {
            let key = canonical(&serde_json::to_value(&item).unwrap_or_default());
            (key, item)
        })
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    items.dedup_by(|a, b| a.0 == b.0);
    items.into_iter().map(|(_, item)| item).collect()
}

/// RFC 8785 JSON; a `Value` always serializes.
fn canonical(value: &Value) -> Vec<u8> {
    serde_json_canonicalizer::to_vec(value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stored_approval_recognizes_a_wildcard_spelling_change() {
        let envelope = |chain: &str| {
            Envelope::new(
                [],
                [],
                [],
                [],
                None,
                Some(Contracts {
                    descriptor: "descriptor".into(),
                    interfaces: BTreeMap::new(),
                    chains: vec![chain.into()],
                }),
            )
        };
        let old = envelope("evm");
        assert_eq!(old.json()["contracts"]["chains"], json!(["evm"]));
        assert_eq!(old.hash(), envelope("evm:*").hash());
        assert_eq!(envelope("svm").hash(), envelope("svm:*").hash());
        let approved = format!("sha256:{}", old.hash());
        for (chain, verified) in [("evm:*", true), ("svm:*", false), ("base", false)] {
            let new = envelope(chain);
            assert_eq!(
                Envelope::verified(
                    (&new.hash(), &new.json()),
                    (Some(&approved), Some(&old.json()))
                ),
                verified
            );
        }
    }

    /// What readers may send is approved with the release: a new request or a
    /// first list is wider, a release without a list hashes as before.
    #[test]
    fn new_reader_requests_need_fresh_approval() {
        let base = || Envelope::new(["h".to_owned()], [], [], [], None, None);
        let grant = |path: &str| {
            serde_json::from_value::<HttpGrant>(json!({"host": "h", "method": "GET", "path": path}))
                .unwrap()
        };
        let with = |grants: Vec<HttpGrant>| {
            base().with_readers(&BTreeMap::from([("accounts".to_owned(), grants)]))
        };
        assert!(base().json().get("readers").is_none());
        let approved = with(vec![grant("/a"), grant("/b")]);
        assert_eq!(approved.hash(), with(vec![grant("/b"), grant("/a")]).hash());
        assert!(with(vec![grant("/a")]).within(&approved));
        assert!(!with(vec![grant("/c")]).within(&approved));
        assert!(!approved.within(&base()));
        assert!(!base().within(&approved));
    }

    /// The same source with wider compiled rules is a new derived hash, so
    /// the approved envelope no longer covers it.
    #[test]
    fn widened_derived_rules_need_fresh_approval() {
        let base = || Envelope::new([], [], [Family::Evm], [], None, None);
        let narrow = json!({"version": 1, "writes": []});
        let wide = json!({"version": 1, "writes": [{"selector": "0xa9059cbb"}]});
        let approved = base().with_derived(Some(&narrow), None);
        let widened = base().with_derived(Some(&wide), None);
        let hash = |e: &Envelope| format!("sha256:{}", e.hash());
        let approval = (Some(hash(&approved)), Some(approved.json()));
        let approval = (approval.0.as_deref(), approval.1.as_ref());
        assert!(Envelope::verified(
            (&hash(&approved), &approved.json()),
            approval
        ));
        assert!(!Envelope::verified(
            (&hash(&widened), &widened.json()),
            approval
        ));
        // AB-RV13: approved JSON that is not the approved hash covers
        // nothing, though the release is within it.
        let (widened_hash, widened_json) = (hash(&widened), widened.json());
        let ours = (widened_hash.as_str(), &widened_json);
        assert!(Envelope::verified(ours, (Some(&widened_hash), None)));
        assert!(!Envelope::verified(ours, (approval.0, Some(&widened_json))));

        // Each row reads only under the envelope that binds it.
        let row = |e: &Envelope, guards| Envelope::bound((&hash(e), &e.json()), guards, None);
        assert!(row(&approved, Some(&narrow)).is_ok());
        assert!(row(&approved, Some(&wide)).is_err());
        assert!(row(&approved, None).is_err(), "rows dropped");
        assert!(row(&base(), Some(&narrow)).is_err(), "rows added");
        assert!(row(&base(), None).is_ok(), "nothing derived");
        let legacy = Envelope::new([], [], [], [], Some(b"{}"), None);
        assert!(row(&legacy, None).is_err(), "declared guards, none bound");
        let lying = (hash(&approved), widened.json());
        assert!(Envelope::bound((&lying.0, &lying.1), Some(&wide), None).is_err());
    }

    /// The two additions of contract 2.3 in one envelope: neither approval
    /// covers a change to the other.
    #[test]
    fn a_wallet_and_reader_grants_are_approved_together() {
        let grant = |path: &str| -> HttpGrant {
            serde_json::from_value(json!({
                "host": "api.venue.test", "method": "GET", "path": path,
            }))
            .unwrap()
        };
        let with = |wallet: bool, release: &str, paths: &[&str]| {
            let mut envelope = Envelope::new(["api.venue.test".to_owned()], [], [], [], None, None);
            if wallet {
                envelope.wallet = Some(aomi_sandbox::WalletPolicy {
                    agent: true,
                    default: aomi_sandbox::InitialWalletMode::Ask,
                    ask_only: true,
                    make_on: vec!["connect".into()],
                    hosts: vec![],
                    portfolio: false,
                    note: "Enable access".into(),
                });
                envelope.service_release = Some(release.into());
            }
            if paths.is_empty() {
                return envelope;
            }
            let grants = paths.iter().map(|path| grant(path)).collect();
            envelope.with_readers(&BTreeMap::from([("accounts".to_owned(), grants)]))
        };
        let verified = |release: &Envelope, approved: &Envelope| {
            let hash = |e: &Envelope| format!("sha256:{}", e.hash());
            Envelope::verified(
                (&hash(release), &release.json()),
                (Some(&hash(approved)), Some(&approved.json())),
            )
        };
        let approved = with(true, "one", &["/a", "/b"]);
        assert!(verified(&approved, &approved));
        // Fewer grants under the same reviewed release are narrower.
        assert!(verified(&with(true, "one", &["/a"]), &approved));
        // Reads alone need no wallet approval, whatever the release.
        assert!(verified(&with(false, "", &["/a"]), &approved));
        for wider in [
            with(true, "one", &["/a", "/c"]),
            with(true, "one", &[]),
            with(true, "two", &["/a", "/b"]),
        ] {
            assert!(!verified(&wider, &approved));
        }
        let reads = with(false, "", &["/a", "/b"]);
        assert!(!verified(&approved, &reads), "a wallet needs approval");
        // Neither field appears in an envelope that does not use it.
        let plain = with(false, "", &[]).json();
        for key in ["wallet", "service_release", "readers"] {
            assert!(plain.get(key).is_none(), "{key}");
        }
    }

    #[test]
    fn managed_approval_cannot_move_to_another_component() {
        let mut a = Envelope::new([], [], [], [], None, None);
        a.wallet = Some(aomi_sandbox::WalletPolicy {
            agent: true,
            default: aomi_sandbox::InitialWalletMode::Ask,
            ask_only: false,
            make_on: vec!["enable".into()],
            hosts: vec!["service.example".into()],
            portfolio: false,
            note: "Enable access".into(),
        });
        a.service_release = Some("one".into());
        let hash = format!("sha256:{}", a.hash());
        let mut b = a.clone();
        b.wallet
            .as_mut()
            .unwrap()
            .hosts
            .push("quotes.example".into());
        assert!(!Envelope::verified(
            (&format!("sha256:{}", b.hash()), &b.json()),
            (Some(&hash), Some(&a.json()))
        ));
        let mut b = a.clone();
        b.service_release = Some("two".into());
        assert!(!Envelope::verified(
            (&format!("sha256:{}", b.hash()), &b.json()),
            (Some(&hash), Some(&a.json()))
        ));
    }
}
