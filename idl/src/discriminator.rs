//! Anchor discriminator computation.
//!
//! Anchor identifies instructions and accounts by the first 8 bytes of a
//! SHA-256 hash over a namespaced label:
//!
//! - **Instruction**: `sha256("global:<method_name>")[0..8]`
//! - **Account**:     `sha256("account:<TypeName>")[0..8]`
//!
//! The doctor needs these without loading a full IDL (verifying that a
//! manifest's `guard_discriminators` value matches a declared method); the
//! runtime needs them via [`super::Idl`] lookups. Both shapes are exposed.

use std::borrow::Cow;

use sha2::{Digest, Sha256};

const IX_NAMESPACE: &str = "global";
const ACCOUNT_NAMESPACE: &str = "account";
const EVENT_NAMESPACE: &str = "event";

/// `sha256("global:<method>")[0..8]` — Anchor instruction discriminator.
pub fn compute_ix_discriminator(method: &str) -> [u8; 8] {
    namespaced(IX_NAMESPACE, method)
}

/// Effective discriminator for an instruction whose legacy Anchor IDL omits
/// the explicit discriminator bytes.
///
/// Anchor's pre-0.30 IDL JSON commonly spells Rust instruction names in
/// lower camel case (`initializeUserStats`), while the on-chain dispatcher
/// hashes the original snake-case Rust identifier
/// (`global:initialize_user_stats`). Modern IDLs carry explicit bytes and do
/// not use this fallback.
pub(crate) fn compute_legacy_ix_discriminator(method: &str) -> [u8; 8] {
    compute_ix_discriminator(&snake_case(method))
}

/// `sha256("account:<TypeName>")[0..8]` — Anchor account discriminator.
pub fn compute_account_discriminator(type_name: &str) -> [u8; 8] {
    namespaced(ACCOUNT_NAMESPACE, type_name)
}

/// `sha256("event:<EventName>")[0..8]` — Anchor event discriminator.
pub fn compute_event_discriminator(name: &str) -> [u8; 8] {
    namespaced(EVENT_NAMESPACE, name)
}

/// Result of longest-nonempty-prefix dispatch across candidate layouts.
pub(crate) enum PrefixMatch<T> {
    Matched { item: T, prefix: Vec<u8> },
    Ambiguous { len: usize },
    None,
}

/// Select the candidate with the longest nonempty prefix matching `data`.
/// Ties never depend on input order and return [`PrefixMatch::Ambiguous`].
pub(crate) fn match_longest_prefix<I, T, F>(
    items: I,
    data: &[u8],
    mut prefix_of: F,
) -> PrefixMatch<T>
where
    I: IntoIterator<Item = T>,
    F: FnMut(&T) -> Option<Cow<'_, [u8]>>,
{
    let mut longest = 0usize;
    let mut winner: Option<(T, Vec<u8>)> = None;
    for item in items {
        let matched_prefix = {
            let Some(prefix) = prefix_of(&item) else {
                continue;
            };
            let n = prefix.len();
            if n == 0 || n < longest || !data.starts_with(&prefix) {
                continue;
            }
            (n > longest).then(|| prefix.into_owned()).ok_or(n)
        };
        match matched_prefix {
            Ok(prefix) => {
                longest = prefix.len();
                winner = Some((item, prefix));
            }
            Err(n) => {
                longest = n;
                winner = None;
            }
        }
    }
    match winner {
        Some((item, prefix)) => PrefixMatch::Matched { item, prefix },
        None if longest > 0 => PrefixMatch::Ambiguous { len: longest },
        None => PrefixMatch::None,
    }
}

fn snake_case(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::with_capacity(name.len());

    for (index, &ch) in chars.iter().enumerate() {
        if ch.is_ascii_uppercase() {
            let previous = index.checked_sub(1).and_then(|i| chars.get(i)).copied();
            let next = chars.get(index + 1).copied();
            let starts_word = previous.is_some_and(|prev| {
                prev != '_'
                    && (prev.is_ascii_lowercase()
                        || prev.is_ascii_digit()
                        || (prev.is_ascii_uppercase()
                            && next.is_some_and(|next| next.is_ascii_lowercase())))
            });
            if starts_word {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else if ch == '-' || ch.is_ascii_whitespace() {
            if !out.ends_with('_') {
                out.push('_');
            }
        } else {
            out.push(ch);
        }
    }

    out
}

pub(crate) fn namespaced(namespace: &str, name: &str) -> [u8; 8] {
    let mut hasher = Sha256::new();
    hasher.update(namespace.as_bytes());
    hasher.update(b":");
    hasher.update(name.as_bytes());
    let full = hasher.finalize();
    let mut out = [0u8; 8];
    out.copy_from_slice(&full[..8]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pinned discriminators. `initialize` is the canonical example in
    /// Anchor's own documentation; the rest were computed independently with
    /// `printf 'global:<name>' | sha256sum` (first 8 bytes) and must never change.
    #[test]
    fn ix_discriminators_match_pinned_sha256_prefixes() {
        for (method, expected) in [
            ("initialize", [175, 175, 109, 31, 13, 152, 155, 237]),
            ("deposit", [242, 35, 198, 137, 82, 225, 242, 182]),
            ("swap", [248, 198, 158, 145, 225, 117, 135, 200]),
            ("withdraw_all", [96, 246, 166, 130, 229, 50, 43, 70]),
            ("route", [229, 23, 203, 151, 122, 227, 173, 42]),
            // Empty names hash `global:` rather than panicking.
            ("", [193, 76, 24, 19, 16, 206, 80, 69]),
        ] {
            assert_eq!(compute_ix_discriminator(method), expected, "{method}");
        }
    }

    #[test]
    fn legacy_ix_names_use_the_rust_snake_case_identifier() {
        for (idl_name, rust_name) in [
            ("initializeUserStats", "initialize_user_stats"),
            ("swapV2", "swap_v2"),
            ("settlePNL", "settle_pnl"),
            ("HTTPServerCall", "http_server_call"),
            ("already_snake_case", "already_snake_case"),
        ] {
            assert_eq!(
                compute_legacy_ix_discriminator(idl_name),
                compute_ix_discriminator(rust_name),
                "{idl_name}"
            );
        }
    }

    /// Computed independently with `printf 'account:<Type>' | sha256sum`.
    #[test]
    fn account_discriminators_match_pinned_sha256_prefixes() {
        for (ty, expected) in [
            ("User", [159, 117, 95, 227, 239, 151, 58, 236]),
            ("TokenLedger", [156, 247, 9, 188, 54, 108, 85, 77]),
            ("Vault", [211, 8, 232, 43, 2, 152, 117, 119]),
        ] {
            assert_eq!(compute_account_discriminator(ty), expected, "{ty}");
        }
    }

    #[test]
    fn instruction_and_account_namespaces_dont_collide() {
        // Even with the same suffix, the namespace prefix must produce
        // different bytes — otherwise the dispatch primitive is broken.
        assert_ne!(
            compute_ix_discriminator("foo"),
            compute_account_discriminator("foo")
        );
    }
}
