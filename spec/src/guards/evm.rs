//! EVM rows: each bound to an exact chain, deployment and selector.
use alloy_dyn_abi::{DynSolType, DynSolValue, Specifier};
use alloy_json_abi::{Function, Param};
use alloy_primitives::{Address, U256};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

use super::package::TableAction;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupportedAction {
    pub protocol: String,
    pub action: String,
    pub chain_id: u64,
    pub target: String,
    pub selector: String,
    pub min_words: usize,
    pub recipient_words: Vec<usize>,
    pub skill_id: String,
    pub guard_id: String,
    #[serde(default)]
    pub function: Option<alloy_json_abi::Function>,
    /// A package's `[contracts]` write (D6): checks that add to what the
    /// catalogue finds at the same deployment and selector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<Vec<ArgCheck>>,
    /// The package's own Rust guard that judges the call beside `checks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<String>,
}

/// One argument a write checks. `expect` lists what it may be, each a
/// [`Wanted`] as text, and the check holds when the value is any one of
/// them. `path` walks into tuple fields by position. An array, at the
/// argument or along the path, means every item. A broken `Block` check
/// refuses the call; a broken `Warn` check warns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArgCheck {
    pub arg: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path: Vec<usize>,
    #[serde(with = "one_or_many")]
    pub expect: Vec<String>,
    #[serde(default, skip_serializing_if = "TableAction::is_block")]
    pub action: TableAction,
}

/// One thing a checked value may be, as [`ArgCheck::expect`] spells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    /// `$wallet`: the signer; on a `bytes32` the signer left-padded.
    Wallet,
    /// `$nonzero`.
    Nonzero,
    /// `$max 1000`: an amount of at most this.
    Max(U256),
    /// `$within 1800`: a time that has not passed and is at most this many
    /// seconds ahead.
    Within(u64),
    /// `$same 3.0`: the value at another argument, by position, then the
    /// tuple fields below it.
    Same(usize, Vec<usize>),
    /// An exact value of the checked type, on an integer `min..=max` (both
    /// included), or on `bytes` `0x<hex>$wallet$any(<n>)<hex>`: exactly those
    /// bytes with the signer's 20 at each `$wallet` and any `n` bytes at each
    /// `$any(n)`.
    Exact(String),
}

impl std::fmt::Display for Wanted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Wallet => f.write_str(ArgCheck::WALLET),
            Self::Nonzero => f.write_str(ArgCheck::NONZERO),
            Self::Max(most) => write!(f, "$max {most}"),
            Self::Within(seconds) => write!(f, "$within {seconds}"),
            Self::Same(arg, path) => {
                write!(f, "$same {arg}")?;
                path.iter().try_for_each(|field| write!(f, ".{field}"))
            }
            Self::Exact(value) => f.write_str(value),
        }
    }
}

impl Wanted {
    /// Reads one expectation; an error for a `$` word this build does not know.
    pub fn read(text: &str) -> anyhow::Result<Self> {
        let (word, rest) = text.split_once(' ').unwrap_or((text, ""));
        Ok(match (word, rest) {
            (ArgCheck::WALLET, "") => Self::Wallet,
            (ArgCheck::NONZERO, "") => Self::Nonzero,
            ("$max", most) => Self::Max(U256::from_str_radix(most, 10)?),
            ("$within", seconds) => Self::Within(seconds.parse()?),
            ("$same", at) => {
                let mut at = at.split('.').map(str::parse);
                let arg = at.next().unwrap_or_else(|| "".parse())?;
                Self::Same(arg, at.collect::<Result<_, _>>()?)
            }
            _ if text.starts_with('$') => anyhow::bail!("guard_check_reference_unknown"),
            _ => Self::Exact(text.to_owned()),
        })
    }

    /// Whether a value of type `item` can be this.
    fn fits(&self, item: &DynSolType, function: &Function) -> anyhow::Result<()> {
        match self {
            Self::Wallet => anyhow::ensure!(
                matches!(item, DynSolType::Address | DynSolType::FixedBytes(32)),
                "guard_check_wallet_not_address"
            ),
            Self::Nonzero => anyhow::ensure!(
                !matches!(item, DynSolType::Tuple(_) | DynSolType::CustomStruct { .. }),
                "guard_check_nonzero_on_tuple"
            ),
            Self::Max(_) | Self::Within(_) => anyhow::ensure!(
                matches!(item, DynSolType::Uint(_)),
                "guard_check_amount_not_uint"
            ),
            Self::Same(arg, path) => anyhow::ensure!(
                parameter(function, *arg, path)
                    .and_then(|param| param.resolve().ok())
                    .is_some_and(|other| other == *item),
                "guard_check_same_as_other_type"
            ),
            Self::Exact(value) => {
                anyhow::ensure!(
                    ArgCheck::form(item, value).is_ok(),
                    "guard_check_value_invalid"
                )
            }
        }
        Ok(())
    }
}

/// The parameter at `arg` of `function`, `path` followed.
fn parameter<'f>(function: &'f Function, arg: usize, path: &[usize]) -> Option<&'f Param> {
    let mut param = function.inputs.get(arg)?;
    for field in path {
        param = param.components.get(*field)?;
    }
    Some(param)
}

/// Its name, dotted through tuple fields: `desc.dstReceiver`.
fn dotted(function: &Function, arg: usize, path: &[usize]) -> String {
    let names = (0..=path.len()).map_while(|to| parameter(function, arg, &path[..to]));
    names.map(|p| p.name.as_str()).collect::<Vec<_>>().join(".")
}

impl ArgCheck {
    pub const WALLET: &'static str = "$wallet";
    pub const NONZERO: &'static str = "$nonzero";
    /// In a `bytes` layout, `$any(<n>)` is `n` bytes of any value.
    pub const ANY: &'static str = "$any(";

    /// The checked parameter in `function`.
    pub fn parameter<'f>(&self, function: &'f Function) -> Option<&'f Param> {
        parameter(function, self.arg, &self.path)
    }

    /// The checked value's name, dotted through tuple fields: `desc.dstReceiver`.
    pub fn name(&self, function: &Function) -> String {
        dotted(function, self.arg, &self.path)
    }

    /// Whether the call's decoded arguments meet it for `wallet` at `now`
    /// (unix seconds). A path the value does not have fails; an empty array
    /// holds.
    pub fn holds(&self, values: &[DynSolValue], wallet: Option<Address>, now: u64) -> bool {
        values
            .get(self.arg)
            .is_some_and(|value| self.holds_value(value, &self.path, &(values, wallet, now)))
    }

    fn holds_value(&self, value: &DynSolValue, path: &[usize], call: &Decoded<'_>) -> bool {
        match (value, path.split_first()) {
            (DynSolValue::Array(items) | DynSolValue::FixedArray(items), _) => {
                items.iter().all(|item| self.holds_value(item, path, call))
            }
            (_, Some((field, rest))) => value
                .as_fixed_seq()
                .and_then(|fields| fields.get(*field))
                .is_some_and(|field| self.holds_value(field, rest, call)),
            (leaf, None) => self.accepts(leaf, call),
        }
    }

    fn accepts(&self, leaf: &DynSolValue, (values, wallet, now): &Decoded<'_>) -> bool {
        let uint = leaf.as_uint().map(|(n, _)| n);
        (self.expect.iter().flat_map(|text| Wanted::read(text))).any(|wanted| match wanted {
            Wanted::Wallet => wallet.is_some_and(|wallet| match leaf {
                DynSolValue::Address(address) => *address == wallet,
                DynSolValue::FixedBytes(word, 32) => *word == wallet.into_word(),
                _ => false,
            }),
            Wanted::Nonzero => is_nonzero(leaf),
            Wanted::Max(most) => uint.is_some_and(|n| n <= most),
            Wanted::Within(seconds) => {
                let last = U256::from(now.saturating_add(seconds));
                uint.is_some_and(|n| (U256::from(*now)..=last).contains(&n))
            }
            Wanted::Same(arg, path) => {
                let mut other = values.get(arg);
                for field in path {
                    other = (other.and_then(DynSolValue::as_fixed_seq))
                        .and_then(|fields| fields.get(field));
                }
                other == Some(leaf)
            }
            Wanted::Exact(text) => (leaf.as_type())
                .and_then(|ty| Self::form(&ty, &text).ok())
                .is_some_and(|form| match form {
                    Form::Range(min, max) => {
                        order(&min, leaf).is_some_and(Ordering::is_le)
                            && order(leaf, &max).is_some_and(Ordering::is_le)
                    }
                    Form::Layout(parts) => match leaf {
                        DynSolValue::Bytes(bytes) => laid_out(&parts, bytes, *wallet),
                        _ => false,
                    },
                    Form::Value(value) => value == *leaf,
                }),
        })
    }

    /// What an exact `text` is on `ty`: `min..=max` on an integer, `0x`
    /// hex with `$wallet` or `$any(n)` in it on `bytes`, else a value of `ty`.
    pub(crate) fn form(ty: &DynSolType, text: &str) -> anyhow::Result<Form> {
        let integer = matches!(ty, DynSolType::Uint(_) | DynSolType::Int(_));
        let range = text.split_once("..=").filter(|_| integer);
        let layout =
            (text.strip_prefix("0x")).filter(|hex| *ty == DynSolType::Bytes && hex.contains('$'));
        Ok(match (range, layout) {
            (Some((min, max)), _) => {
                let (min, max) = (ty.coerce_str(min)?, ty.coerce_str(max)?);
                anyhow::ensure!(
                    order(&min, &max).is_some_and(Ordering::is_le),
                    "the range is empty"
                );
                Form::Range(min, max)
            }
            (_, Some(hex)) => Form::Layout(layout_parts(hex)?),
            _ => Form::Value(ty.coerce_str(text)?),
        })
    }

    /// What it wants, in words: `the wallet`, `nonzero`, `0 or the wallet`.
    pub fn wanted(&self, function: &Function) -> String {
        let words = (self.expect.iter()).map(|text| match Wanted::read(text) {
            Ok(Wanted::Wallet) => "the wallet".to_owned(),
            Ok(Wanted::Nonzero) => "nonzero".to_owned(),
            Ok(Wanted::Max(most)) => format!("at most {most}"),
            Ok(Wanted::Within(seconds)) => format!("a time in the next {}", span(seconds)),
            Ok(Wanted::Same(arg, path)) => {
                format!("the same as {}", dotted(function, arg, &path))
            }
            Ok(Wanted::Exact(_)) | Err(_) => text.clone(),
        });
        words.collect::<Vec<_>>().join(" or ")
    }

    /// The checks a row's checks meet: something expected, only the `$`
    /// words [`Wanted`] knows, and with the row's function a parameter at
    /// `arg` and `path` that can be each of them.
    fn check(&self, function: Option<&Function>) -> anyhow::Result<()> {
        anyhow::ensure!(!self.expect.is_empty(), "guard_check_expects_nothing");
        let wanted = (self.expect.iter())
            .map(|text| Wanted::read(text))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let Some(function) = function else {
            return Ok(());
        };
        let ty = (self.parameter(function))
            .and_then(|param| param.resolve().ok())
            .ok_or_else(|| anyhow::anyhow!("guard_check_argument_unknown"))?;
        let mut item = &ty;
        while let DynSolType::Array(inner) | DynSolType::FixedArray(inner, _) = item {
            item = inner;
        }
        wanted.iter().try_for_each(|w| w.fits(item, function))
    }
}

/// A call's arguments, its signer and the time it is checked at.
type Decoded<'a> = (&'a [DynSolValue], Option<Address>, u64);

/// `1800` as `30 minutes`.
pub(crate) fn span(seconds: u64) -> String {
    let (n, unit) = [(86_400, "day"), (3_600, "hour"), (60, "minute")]
        .into_iter()
        .find(|(size, _)| seconds > 0 && seconds.is_multiple_of(*size))
        .map_or((seconds, "second"), |(size, unit)| (seconds / size, unit));
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {unit}{plural}")
}

/// An exact text read against its type ([`ArgCheck::form`]).
pub(crate) enum Form {
    Range(DynSolValue, DynSolValue),
    /// Fixed bytes, the signer and gaps, in order.
    Layout(Vec<Part>),
    Value(DynSolValue),
}

/// A piece of a `bytes` layout.
pub(crate) enum Part {
    Fixed(Vec<u8>),
    Wallet,
    Any(usize),
}

/// The parts of a layout's hex: runs of hex, `$wallet` and `$any(n)` with
/// `n` at least 1.
fn layout_parts(mut hex: &str) -> anyhow::Result<Vec<Part>> {
    let mut parts = Vec::new();
    while !hex.is_empty() {
        let fixed = hex.find('$').unwrap_or(hex.len());
        if fixed > 0 {
            parts.push(Part::Fixed(hex::decode(&hex[..fixed])?));
        }
        hex = &hex[fixed..];
        if let Some(rest) = hex.strip_prefix(ArgCheck::WALLET) {
            parts.push(Part::Wallet);
            hex = rest;
        } else if let Some(rest) = hex.strip_prefix(ArgCheck::ANY) {
            let (n, rest) = rest
                .split_once(')')
                .ok_or_else(|| anyhow::anyhow!("an unclosed $any("))?;
            let n: usize = n.parse()?;
            anyhow::ensure!(n > 0, "an empty gap");
            parts.push(Part::Any(n));
            hex = rest;
        } else if !hex.is_empty() {
            anyhow::bail!("an unknown reference in a layout");
        }
    }
    Ok(parts)
}

/// Whether `bytes` are exactly `parts`, the signer at each wallet.
fn laid_out(parts: &[Part], bytes: &[u8], wallet: Option<Address>) -> bool {
    let mut rest = bytes;
    for part in parts {
        let (expected, n) = match part {
            Part::Fixed(fixed) => (Some(fixed.as_slice()), fixed.len()),
            Part::Wallet => match &wallet {
                Some(wallet) => (Some(wallet.as_slice()), 20),
                None => return false,
            },
            Part::Any(n) => (None, *n),
        };
        let Some((head, tail)) = rest.split_at_checked(n) else {
            return false;
        };
        if expected.is_some_and(|expected| expected != head) {
            return false;
        }
        rest = tail;
    }
    rest.is_empty()
}

fn order(a: &DynSolValue, b: &DynSolValue) -> Option<Ordering> {
    match (a, b) {
        (DynSolValue::Uint(a, _), DynSolValue::Uint(b, _)) => Some(a.cmp(b)),
        (DynSolValue::Int(a, _), DynSolValue::Int(b, _)) => Some(a.cmp(b)),
        _ => None,
    }
}

fn is_nonzero(value: &DynSolValue) -> bool {
    match value {
        DynSolValue::Address(address) => !address.is_zero(),
        DynSolValue::Bool(flag) => *flag,
        DynSolValue::Int(n, _) => !n.is_zero(),
        DynSolValue::Uint(n, _) => !n.is_zero(),
        DynSolValue::FixedBytes(word, _) => !word.is_zero(),
        DynSolValue::Function(function) => !function.is_zero(),
        DynSolValue::Bytes(bytes) => !bytes.is_empty(),
        DynSolValue::String(text) => !text.is_empty(),
        _ => false,
    }
}

/// One expected value serialized as a string, several as a list, so rows
/// with one keep their bytes.
mod one_or_many {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }

    pub fn serialize<S: Serializer>(values: &[String], serializer: S) -> Result<S::Ok, S::Error> {
        match values {
            [one] => one.serialize(serializer),
            many => many.serialize(serializer),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<String>, D::Error> {
        Ok(match OneOrMany::deserialize(deserializer)? {
            OneOrMany::One(one) => vec![one],
            OneOrMany::Many(many) => many,
        })
    }
}

impl SupportedAction {
    /// The checks every set of rows meets (a registry, a package's writes):
    /// a parsable target, one row per chain, target and selector, a function
    /// whose selector is the row's, a 4-byte selector, a guard id, and
    /// recipient words inside the minimum.
    pub fn check_rows(actions: &[Self]) -> anyhow::Result<()> {
        let mut keys = std::collections::HashSet::new();
        for action in actions {
            action.target.parse::<alloy_primitives::Address>()?;
            anyhow::ensure!(
                keys.insert((
                    action.chain_id,
                    action.target.to_ascii_lowercase(),
                    action.selector.to_ascii_lowercase()
                )),
                "guard_registry_duplicate"
            );
            for check in action.checks.iter().flatten() {
                check.check(action.function.as_ref())?;
            }
            if let Some(function) = &action.function {
                anyhow::ensure!(
                    hex::encode(function.selector()) == action.selector.to_ascii_lowercase(),
                    "guard_registry_selector_mismatch"
                );
            }
            anyhow::ensure!(
                action.chain_id > 0
                    && hex::decode(&action.selector)?.len() == 4
                    && !action.guard_id.is_empty(),
                "guard_registry_descriptor_invalid"
            );
            anyhow::ensure!(
                action
                    .recipient_words
                    .iter()
                    .all(|word| *word < action.min_words),
                "guard_registry_roles_invalid"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wallet_check_reads_a_bytes32_recipient_and_old_rows_still_parse() {
        let check: ArgCheck = serde_json::from_value(serde_json::json!({
            "arg": 0, "expect": "$wallet"
        }))
        .unwrap();
        assert_eq!(check.expect, [ArgCheck::WALLET]);
        assert_eq!(check.action, TableAction::Block);
        assert_eq!(
            serde_json::to_string(&check).unwrap(),
            r#"{"arg":0,"expect":"$wallet"}"#
        );
        let wallet: Address = "0x2222222222222222222222222222222222222222"
            .parse()
            .unwrap();
        let padded = DynSolValue::FixedBytes(wallet.into_word(), 32);
        assert!(check.holds(&[padded], Some(wallet), 0));
        let other = DynSolValue::FixedBytes(Address::ZERO.into_word(), 32);
        assert!(!check.holds(&[other], Some(wallet), 0));
        assert!(
            !check.holds(&[], Some(wallet), 0),
            "a missing argument fails"
        );
    }

    fn on(signature: &str, expect: &str) -> (ArgCheck, Function) {
        let check = ArgCheck {
            arg: 0,
            path: Vec::new(),
            expect: vec![expect.into()],
            action: TableAction::Block,
        };
        (check, Function::parse(signature).unwrap())
    }

    #[test]
    fn a_range_includes_both_ends_at_full_width() {
        use alloy_primitives::{I256, U256};
        let (check, function) = on("f(uint256)", "1200000..=10000000000000");
        check.check(Some(&function)).unwrap();
        let holds = |n: U256| check.holds(&[DynSolValue::Uint(n, 256)], None, 0);
        for (n, ok) in [
            (1_200_000u64, true),
            (10_000_000_000_000, true),
            (1_199_999, false),
            (10_000_000_000_001, false),
        ] {
            assert_eq!(holds(U256::from(n)), ok, "{n}");
        }
        // In range in its low 64 bits only.
        assert!(!holds((U256::from(1) << 64) + U256::from(1_200_000)));

        let (check, function) = on("f(int256)", "-5..=5");
        check.check(Some(&function)).unwrap();
        let holds = |n: i64| {
            check.holds(
                &[DynSolValue::Int(I256::try_from(n).unwrap(), 256)],
                None,
                0,
            )
        };
        assert!(holds(-5) && holds(5) && !holds(-6) && !holds(6));
    }

    #[test]
    fn a_layout_is_exactly_its_bytes_with_the_wallet() {
        let (check, function) = on(
            "f(bytes)",
            "0x636374702d666f7277617264000000000000000000000000000000000000001$wallet00000000",
        );
        assert!(check.check(Some(&function)).is_err(), "odd hex");
        let (check, function) = on(
            "f(bytes)",
            "0x636374702d666f72776172640000000000000000000000000000000000000018$wallet00000000",
        );
        check.check(Some(&function)).unwrap();
        let wallet = Address::repeat_byte(0x22);
        let mut good =
            hex::decode("636374702d666f72776172640000000000000000000000000000000000000018")
                .unwrap();
        good.extend_from_slice(wallet.as_slice());
        good.extend_from_slice(&[0; 4]);
        assert_eq!(good.len(), 56);
        let holds =
            |bytes: &[u8], wallet| check.holds(&[DynSolValue::Bytes(bytes.to_vec())], wallet, 0);
        assert!(holds(&good, Some(wallet)));
        assert!(!holds(&good, Some(Address::repeat_byte(0x33))));
        assert!(!holds(&good, None));
        assert!(!holds(&good[..55], Some(wallet)));
        assert!(!holds(&[&good[..], &[0]].concat(), Some(wallet)));
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 1;
            assert!(!holds(&bad, Some(wallet)), "byte {at}");
        }
    }

    #[test]
    fn a_gap_takes_any_bytes_of_its_length_only() {
        let (check, function) = on("f(bytes)", "0x01$any(2)$wallet$any(1)02");
        check.check(Some(&function)).unwrap();
        let wallet = Address::repeat_byte(0x22);
        let call =
            |gap: [u8; 2], last: u8| [&[1][..], &gap, wallet.as_slice(), &[last, 2]].concat();
        let holds =
            |bytes: &[u8], wallet| check.holds(&[DynSolValue::Bytes(bytes.to_vec())], wallet, 0);
        for (gap, last) in [([0, 0], 0), ([0xff, 7], 0x5c)] {
            assert!(holds(&call(gap, last), Some(wallet)));
        }
        let good = call([0, 0], 0);
        assert!(!holds(&good, None), "the wallet is still the signer");
        assert!(!holds(&good[..good.len() - 1], Some(wallet)));
        assert!(!holds(&[&good[..], &[2]].concat(), Some(wallet)));
        for at in [0, 3, 22, 24] {
            let mut bad = good.clone();
            bad[at] ^= 1;
            assert!(!holds(&bad, Some(wallet)), "byte {at}");
        }
        // Gaps alone: any bytes of exactly that length, no signer needed.
        let (check, function) = on("f(bytes)", "0x$any(65)");
        check.check(Some(&function)).unwrap();
        let holds = |n: usize| check.holds(&[DynSolValue::Bytes(vec![0x5c; n])], None, 0);
        assert!(holds(65) && !holds(64) && !holds(66));
    }

    #[test]
    fn malformed_ranges_and_layouts_are_refused() {
        for (signature, expect) in [
            ("f(uint256)", "2..=1"),
            ("f(uint256)", "-1..=1"),
            ("f(uint256)", "1..=x"),
            ("f(uint8)", "0..=256"),
            ("f(bytes)", "1..=2"),
            ("f(bytes)", "0xzz$wallet"),
            ("f(bytes)", "0x00$wallet$other"),
            ("f(bytes32)", "0x00$wallet"),
            ("f(bytes)", "0x00$any(0)"),
            ("f(bytes)", "0x00$any(x)"),
            ("f(bytes)", "0x00$any(2"),
            ("f(bytes)", "0x00$anything"),
            ("f(bytes)", "0x0$any(2)0"),
        ] {
            let (check, function) = on(signature, expect);
            let refused = check.check(Some(&function)).map(|()| "accepted".to_owned());
            assert_eq!(
                refused.map_err(|e| e.to_string()),
                Err("guard_check_value_invalid".to_owned()),
                "{signature} {expect}"
            );
        }
    }

    #[test]
    fn nonzero_checks_functions_and_rejects_tuple_leaves() {
        let check = ArgCheck {
            arg: 0,
            path: Vec::new(),
            expect: vec![ArgCheck::NONZERO.into()],
            action: TableAction::Block,
        };
        let function = Function::parse("f(function)").unwrap();
        check.check(Some(&function)).unwrap();
        let function = DynSolValue::Function(alloy_primitives::Function::ZERO);
        assert!(!check.holds(&[function], None, 0));
        let function = DynSolValue::Function(alloy_primitives::Function::from([1; 24]));
        assert!(check.holds(&[function], None, 0));

        for signature in ["f((uint256))", "f((uint256)[])"] {
            let function = Function::parse(signature).unwrap();
            assert_eq!(
                check.check(Some(&function)).unwrap_err().to_string(),
                "guard_check_nonzero_on_tuple"
            );
        }
    }

    #[test]
    fn amounts_times_and_other_arguments_are_checked() {
        let function = Function::parse("f((address,uint256),address,uint256)").unwrap();
        let check = |arg, path: &[usize], wanted: Wanted| ArgCheck {
            arg,
            path: path.to_vec(),
            expect: vec![wanted.to_string()],
            action: TableAction::Block,
        };
        let token = DynSolValue::Address(Address::repeat_byte(1));
        let uint = |n: u64| DynSolValue::Uint(U256::from(n), 256);
        let call = |amount, other: &DynSolValue, time| {
            [
                DynSolValue::Tuple(vec![token.clone(), uint(amount)]),
                other.clone(),
                uint(time),
            ]
        };
        let most = check(0, &[1], Wanted::Max(U256::from(10)));
        let soon = check(2, &[], Wanted::Within(60));
        let same = check(1, &[], Wanted::Same(0, vec![0]));
        for check in [&most, &soon, &same] {
            check.check(Some(&function)).unwrap();
        }
        assert_eq!(soon.wanted(&function), "a time in the next 1 minute");
        let holds = |check: &ArgCheck, call: &[DynSolValue]| check.holds(call, None, 1000);
        for time in [1000, 1060] {
            let good = call(10, &token, time);
            assert!(holds(&most, &good) && holds(&soon, &good) && holds(&same, &good));
        }
        for time in [999, 1061] {
            let bad = call(11, &DynSolValue::Address(Address::ZERO), time);
            assert!(!holds(&most, &bad) && !holds(&soon, &bad) && !holds(&same, &bad));
        }
        for wrong in [
            check(1, &[], Wanted::Max(U256::ZERO)),
            check(2, &[], Wanted::Same(1, vec![])),
            check(2, &[], Wanted::Same(7, vec![])),
        ] {
            assert!(wrong.check(Some(&function)).is_err(), "{wrong:?}");
        }
        let unknown = ArgCheck {
            expect: vec!["$other".into()],
            ..most
        };
        assert!(unknown.check(None).is_err());
        assert!(!holds(&unknown, &call(1, &token, 1000)));
    }
}
