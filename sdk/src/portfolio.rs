//! Position readers. A reader implements [`Portfolio`] and is listed in
//! `package!` beside the tools. The host calls it through the read-only door
//! (the WIT `reader` interface): `confirm` once per contract to settle a
//! claim, `discover` per wallet for a `claim: api` contract (candidates no
//! inventory lists), then `read` per wallet for what was claimed, at one
//! pinned block.
//!
//! A reader returns raw facts only ([`Position`]: asset addresses, raw
//! amounts and what each amount means). The host adds symbols, decimals,
//! prices and values.
//!
//! Reads batch: put every call of a round in one [`Batch`]. The SDK sends a
//! batch as one Multicall3 `aggregate3` `eth_call`, which the host counts as
//! one chain read, so a reader that reads in rounds stays within the
//! default 32 reads whatever the number of items.
//!
//! ```rust,ignore
//! pub struct Vaults;
//! impl Portfolio for Vaults {
//!     const NAME: &'static str = "vaults";
//!     type Item = Address;
//!     async fn read(vaults: Vec<Address>, wallet: &Wallet, ctx: &ReadCtx) -> Result<Vec<Position>> {
//!         let account = wallet.evm()?;
//!         let mut batch = ctx.batch();
//!         let shares: Vec<_> = vaults.iter().map(|v| batch.add(*v, &vault::balanceOfCall { account })).collect();
//!         let replies = batch.run().await?;
//!         // ... replies.get(shares[i])?
//!     }
//! }
//! aomi_sdk::package!(Vaults);
//! ```

use crate::Chain;
use crate::bindings::aomi::package::types::{ReadContext, ReaderDef};
use crate::export::{Export, IsReader};
use crate::{Result, err};

pub use crate::bindings::aomi::package::facts::{Amount, Backing, Depth, Fact, Rate};
pub use crate::bindings::aomi::package::quotes::RangeState;
/// What a venue says in its own terms, reported beside the positions a read
/// returns: `Holding::report` and `Account::report`. A perp position takes
/// its holding through [`Perp::holding`].
pub mod venue {
    use crate::{Result, err};

    pub use crate::bindings::aomi::package::venue::{Account, Holding, Instrument, Side};

    pub(super) fn refused(accepted: bool, what: &str) -> Result<()> {
        if accepted {
            return Ok(());
        }
        Err(err("invalid_venue_fact", format!("{what} refused")))
    }

    impl Holding {
        /// Reports one holding. Amounts are exact decimal strings, as the
        /// venue gives them. On native builds nothing checks or keeps it.
        pub fn report(self) -> Result<()> {
            #[cfg(target_arch = "wasm32")]
            let accepted = crate::bindings::aomi::package::venue::hold(&self);
            #[cfg(not(target_arch = "wasm32"))]
            let accepted = true;
            refused(accepted, "holding")
        }
    }

    impl Account {
        /// Reports one account's equity, once per venue, account and currency.
        /// On native builds nothing checks or keeps it.
        pub fn report(self) -> Result<()> {
            #[cfg(target_arch = "wasm32")]
            let accepted = crate::bindings::aomi::package::venue::report(&self);
            #[cfg(not(target_arch = "wasm32"))]
            let accepted = true;
            refused(accepted, "account")
        }
    }
}
pub use crate::bindings::aomi::package::types::{
    Item, Leg, LegRole, NftId, Position, PositionKind, TickRange,
};

/// The wallet a reader reads for.
#[derive(Clone, Debug)]
pub struct Wallet(String);

impl Wallet {
    pub fn new(address: impl Into<String>) -> Self {
        Self(address.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The wallet as an EVM address; an error for a Solana wallet.
    #[cfg(feature = "evm")]
    pub fn evm(&self) -> Result<alloy_primitives::Address> {
        self.0
            .parse()
            .map_err(|_| err("wallet_family", format!("{} is not an EVM address", self.0)))
    }

    /// The wallet as a Solana address; an error for an EVM wallet.
    pub fn svm(&self) -> Result<&str> {
        match self.0.starts_with("0x") {
            true => Err(err(
                "wallet_family",
                format!("{} is not a Solana address", self.0),
            )),
            false => Ok(&self.0),
        }
    }
}

/// Where a reader reads: one chain, at one block when the host pinned it.
#[derive(Clone, Debug)]
pub struct ReadCtx {
    pub chain: Chain,
    pub block: Option<u64>,
}

impl From<ReadContext> for ReadCtx {
    fn from(ctx: ReadContext) -> Self {
        Self {
            chain: ctx.chain,
            block: ctx.block,
        }
    }
}

impl ReadCtx {
    pub fn new(chain: Chain, block: Option<u64>) -> Self {
        Self { chain, block }
    }

    /// The EVM chain id; an error on Solana.
    pub fn chain_id(&self) -> Result<u64> {
        match self.chain {
            Chain::Evm(id) => Ok(id),
            Chain::Svm(_) => Err(err("chain_family", "this reader reads on an EVM chain")),
        }
    }

    /// How much the host wants from this read. A native build is asked for
    /// positions.
    pub fn depth(&self) -> Depth {
        #[cfg(target_arch = "wasm32")]
        return crate::bindings::aomi::package::facts::wanted();
        #[cfg(not(target_arch = "wasm32"))]
        Depth::Position
    }

    /// EVM reads at this context's block (latest when unpinned).
    pub fn evm(&self) -> Result<crate::chain::Evm> {
        let view = match self.block {
            Some(block) => crate::chain::View::Block(block),
            None => crate::chain::View::Latest,
        };
        Ok(crate::chain::evm(self.chain_id()?).at(view))
    }
}

/// States `fact` about the position with this contract and id, returned by
/// this read or, past [`Depth::Position`], asked about. On native builds
/// nothing checks or keeps it.
pub fn state(contract: impl AssetId, id: Option<&str>, fact: Fact) -> Result<()> {
    let contract = contract.id();
    #[cfg(target_arch = "wasm32")]
    let accepted = crate::bindings::aomi::package::facts::set(&contract, id, &fact);
    #[cfg(not(target_arch = "wasm32"))]
    let accepted = {
        let _ = (contract, id, fact);
        true
    };
    if accepted {
        return Ok(());
    }
    Err(err("invalid_fact", "position fact refused"))
}

/// One of the four item shapes a reader takes ([`Item`] in the WIT).
pub trait ItemShape: Sized {
    fn from_item(item: Item) -> Result<Self>;
    fn into_item(self) -> Item;
}

/// An account key (a Solana obligation, a sub-account).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account(pub String);

/// A market id inside a contract (a Morpho Blue market), as written by the
/// protocol (`0x` hex on EVM).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Market(pub String);

fn wrong(want: &str, got: &Item) -> crate::Error {
    let got = match got {
        Item::Contract(_) => "contract",
        Item::Nft(_) => "nft",
        Item::Account(_) => "account",
        Item::Market(_) => "market",
    };
    err(
        "invalid_items",
        format!("this reader takes {want} items, not {got}"),
    )
}

impl ItemShape for Account {
    fn from_item(item: Item) -> Result<Self> {
        match item {
            Item::Account(key) => Ok(Self(key)),
            other => Err(wrong("account", &other)),
        }
    }
    fn into_item(self) -> Item {
        Item::Account(self.0)
    }
}

impl ItemShape for Market {
    fn from_item(item: Item) -> Result<Self> {
        match item {
            Item::Market(id) => Ok(Self(id)),
            other => Err(wrong("market", &other)),
        }
    }
    fn into_item(self) -> Item {
        Item::Market(self.0)
    }
}

/// A position reader: the Rust half of a package's `portfolio`.
pub trait Portfolio {
    /// Short name, `[a-z0-9_]`, unique in the package.
    const NAME: &'static str;
    /// The part of `aomi.yaml` it reads; `None` for the whole package.
    const PART: Option<&'static str> = None;
    /// One claimed thing: an EVM `Address` (a contract) or `Nft` (with the
    /// `evm` feature), [`Account`] or [`Market`].
    type Item: ItemShape;

    /// Claim step, once per contract for everyone: is `contract` one of
    /// ours? Used only when the claim rule has no `confirm` function.
    async fn confirm(_contract: Contract, _ctx: &ReadCtx) -> Result<bool> {
        Ok(false)
    }

    /// Only for a `claim: api` contract: the items the reader's API knows
    /// for one wallet (the host's `discover` step), which the host then
    /// reads. The chain still decides.
    async fn discover(_wallet: &Wallet, _ctx: &ReadCtx) -> Result<Vec<Self::Item>> {
        Ok(Vec::new())
    }

    /// Read what was claimed, for one wallet, at one block.
    async fn read(items: Vec<Self::Item>, wallet: &Wallet, ctx: &ReadCtx) -> Result<Vec<Position>>;
}

impl<T: Portfolio> Export<IsReader> for T {
    fn reader() -> Option<ReaderDef> {
        Some(ReaderDef {
            name: T::NAME.into(),
            part: T::PART.map(Into::into),
        })
    }

    async fn confirm(reader: &str, contract: &str, ctx: &ReadCtx) -> Option<Result<bool>> {
        if reader != T::NAME {
            return None;
        }
        Some(T::confirm(Contract(contract.to_owned()), ctx).await)
    }

    async fn discover(reader: &str, wallet: &str, ctx: &ReadCtx) -> Option<Result<Vec<Item>>> {
        if reader != T::NAME {
            return None;
        }
        let found = T::discover(&Wallet::new(wallet), ctx).await;
        Some(found.map(|items| items.into_iter().map(ItemShape::into_item).collect()))
    }

    async fn read(
        reader: &str,
        items: &[Item],
        wallet: &str,
        ctx: &ReadCtx,
    ) -> Option<Result<Vec<Position>>> {
        if reader != T::NAME {
            return None;
        }
        let items: Result<Vec<T::Item>> = items.iter().cloned().map(T::Item::from_item).collect();
        Some(match items {
            Ok(items) => T::read(items, &Wallet::new(wallet), ctx).await,
            Err(e) => Err(e),
        })
    }
}

/// A contract (an EVM address, a Solana program account) the host asks a
/// reader to confirm, as the host wrote it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contract(pub String);

impl ItemShape for Contract {
    fn from_item(item: Item) -> Result<Self> {
        match item {
            Item::Contract(address) => Ok(Self(address)),
            other => Err(wrong("contract", &other)),
        }
    }

    fn into_item(self) -> Item {
        Item::Contract(self.0)
    }
}

#[test]
fn contract_items_preserve_solana_mint_case() {
    let mint = "So11111111111111111111111111111111111111112";
    let contract = Contract::from_item(Item::Contract(mint.into())).unwrap();
    assert_eq!(contract.as_str(), mint);
    assert!(matches!(contract.into_item(), Item::Contract(s) if s == mint));
    assert!(Contract::from_item(Item::Account(mint.into())).is_err());
}

impl Contract {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The contract as an EVM address.
    #[cfg(feature = "evm")]
    pub fn evm(&self) -> Result<alloy_primitives::Address> {
        (self.0.parse()).map_err(|_| err("invalid_items", format!("{} is not an address", self.0)))
    }
}

/// An asset or contract as a position names it: an EVM address
/// (written lowercase) or a Solana address.
pub trait AssetId {
    fn id(&self) -> String;
}
impl AssetId for &str {
    fn id(&self) -> String {
        (*self).to_owned()
    }
}
impl AssetId for String {
    fn id(&self) -> String {
        self.clone()
    }
}
impl AssetId for Contract {
    fn id(&self) -> String {
        self.0.clone()
    }
}

fn position(kind: PositionKind, contract: impl AssetId) -> Position {
    Position {
        kind,
        contract: contract.id(),
        id: None,
        legs: Vec::new(),
        range: None,
        health: None,
    }
}

/// The builders: one per kind, each a [`Position`] in the making. Every
/// one takes `id(..)` and `leg(role, asset, amount)`.
macro_rules! kinds {
    ($($(#[$doc:meta])* $name:ident => $kind:ident;)*) => {$(
        $(#[$doc])*
        pub struct $name(Position);

        impl $name {
            pub fn new(contract: impl AssetId) -> Self {
                Self(position(PositionKind::$kind, contract))
            }

            /// A position id inside the contract (an NFT id, an account).
            pub fn id(mut self, id: impl ToString) -> Self {
                self.0.id = Some(id.to_string());
                self
            }

            /// Any leg; the named methods are shorthands.
            pub fn leg(mut self, role: LegRole, asset: impl AssetId, amount: impl ToString) -> Self {
                self.0.legs.push(Leg { role, asset: asset.id(), amount: amount.to_string() });
                self
            }

            /// Something more about it ([`state`]). Name its id first.
            pub fn fact(self, fact: Fact) -> Result<Self> {
                state(self.0.contract.as_str(), self.0.id.as_deref(), fact)?;
                Ok(self)
            }

            pub fn is_empty(&self) -> bool {
                self.0.legs.is_empty()
            }
        }

        impl From<$name> for Position {
            fn from(p: $name) -> Self {
                p.0
            }
        }
    )*};
}

kinds! {
    /// A token that is a claim on another: `Receipt::new(token).held(n).underlying(asset, m)`.
    Receipt => Receipt;
    /// Vault shares: `Vault::new(vault).shares(n).assets(asset, m)`.
    Vault => Vault;
    /// A share of a pool: `PoolShare::new(pair).balance(b).supply(s).reserve(t0, r0)`.
    PoolShare => PoolShare;
    /// A concentrated position:
    /// `Concentrated::new(manager).id(token_id).range(lower, upper, liquidity).underlying(t0, a0).fees(t0, f0)`.
    Concentrated => Concentrated;
    /// A lending account: `Lending::new(market).supplied(asset, n).borrowed(asset, m)`.
    Lending => Lending;
    /// Staked or locked: `Staked::new(contract).staked(asset, n).reward(asset, r)`.
    Staked => Staked;
    /// Something to claim: `Claim::new(queue).id(request).claimable(asset, n)`.
    Claim => Claim;
    /// A perp: `Perp::new(market).id(key).collateral(asset, margin).holding(holding)?`.
    Perp => Perp;
    /// Pays on an outcome: `Contingent::new(market).id(outcome).outcome(token, shares)`.
    Contingent => Contingent;
}

/// The token itself, by the position's contract.
fn own(p: &Position) -> String {
    p.contract.clone()
}

impl Receipt {
    pub fn held(self, amount: impl ToString) -> Self {
        let token = own(&self.0);
        self.leg(LegRole::Held, token, amount)
    }
    pub fn underlying(self, asset: impl AssetId, amount: impl ToString) -> Self {
        self.leg(LegRole::Underlying, asset, amount)
    }
}

impl Vault {
    /// The wallet's shares (the vault token itself).
    pub fn shares(self, amount: impl ToString) -> Self {
        let vault = own(&self.0);
        self.leg(LegRole::Held, vault, amount)
    }
    /// What the shares redeem for now.
    pub fn assets(self, asset: impl AssetId, amount: impl ToString) -> Self {
        self.leg(LegRole::Underlying, asset, amount)
    }
}

impl PoolShare {
    pub fn balance(self, amount: impl ToString) -> Self {
        let pool = own(&self.0);
        self.leg(LegRole::Held, pool, amount)
    }
    pub fn supply(self, amount: impl ToString) -> Self {
        let pool = own(&self.0);
        self.leg(LegRole::TotalSupply, pool, amount)
    }
    pub fn reserve(self, token: impl AssetId, amount: impl ToString) -> Self {
        self.leg(LegRole::Reserve, token, amount)
    }
}

impl Concentrated {
    pub fn range(mut self, lower: i32, upper: i32, liquidity: u128) -> Self {
        self.0.range = Some(TickRange {
            lower,
            upper,
            liquidity: liquidity.to_string(),
        });
        self
    }
    pub fn underlying(self, asset: impl AssetId, amount: impl ToString) -> Self {
        self.leg(LegRole::Underlying, asset, amount)
    }
    pub fn fees(self, asset: impl AssetId, amount: impl ToString) -> Self {
        self.leg(LegRole::Fees, asset, amount)
    }
    /// Finish a range with the pool's current tick or active bin.
    pub fn at(self, state: RangeState) -> Result<Position> {
        let p = self.0;
        let id = (p.id.as_deref().filter(|s| !s.is_empty()))
            .ok_or_else(|| err("invalid_quote", "a quoted position needs an id"))?;
        #[cfg(target_arch = "wasm32")]
        {
            use crate::bindings::aomi::package::quotes::{Quote, set};
            if !set(&p.contract, id, Quote::Range(state)) {
                return Err(err("invalid_quote", "position quote refused"));
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = (id, state);
        Ok(p)
    }
}

impl Lending {
    pub fn supplied(self, asset: impl AssetId, amount: impl ToString) -> Self {
        self.leg(LegRole::Supplied, asset, amount)
    }
    pub fn borrowed(self, asset: impl AssetId, amount: impl ToString) -> Self {
        self.leg(LegRole::Borrowed, asset, amount)
    }
    pub fn collateral(self, asset: impl AssetId, amount: impl ToString) -> Self {
        self.leg(LegRole::Collateral, asset, amount)
    }
    /// The protocol's own health factor, as it reports it (`1.85`); leave
    /// it out when the account owes nothing.
    pub fn health(mut self, factor: impl ToString) -> Self {
        self.0.health = Some(factor.to_string());
        self
    }
    /// The health factor from a raw integer scaled by `10^decimals` (Aave's
    /// 1e18 `healthFactor`): `health_scaled(1_850_000_000_000_000_000u128, 18)` is `1.85`.
    pub fn health_scaled(self, raw: impl ToString, decimals: usize) -> Self {
        let factor = scaled(&raw.to_string(), decimals);
        self.health(factor)
    }
}

/// A raw integer string over `10^decimals` as a decimal string, cut to four
/// places and without trailing zeros.
pub fn scaled(raw: &str, decimals: usize) -> String {
    let digits = raw.trim_start_matches('0');
    let padded = format!("{digits:0>width$}", width = decimals + 1);
    let (whole, frac) = padded.split_at(padded.len() - decimals);
    let frac = frac[..frac.len().min(4)].trim_end_matches('0');
    match frac {
        "" => whole.to_owned(),
        frac => format!("{whole}.{frac}"),
    }
}

impl Staked {
    pub fn staked(self, asset: impl AssetId, amount: impl ToString) -> Self {
        self.leg(LegRole::Staked, asset, amount)
    }
    pub fn reward(self, asset: impl AssetId, amount: impl ToString) -> Self {
        self.leg(LegRole::Reward, asset, amount)
    }
}

impl Claim {
    pub fn claimable(self, asset: impl AssetId, amount: impl ToString) -> Self {
        self.leg(LegRole::Claimable, asset, amount)
    }
}

impl Perp {
    /// Finish with the market the position is in, as the venue names it. The
    /// position needs an id. On native builds nothing checks or keeps it.
    pub fn holding(self, holding: venue::Holding) -> Result<Position> {
        let id = self.0.id.as_deref().unwrap_or_default();
        #[cfg(target_arch = "wasm32")]
        let accepted =
            crate::bindings::aomi::package::venue::hold_position(&self.0.contract, id, &holding);
        #[cfg(not(target_arch = "wasm32"))]
        let accepted = {
            let _ = holding;
            !id.is_empty()
        };
        venue::refused(accepted, "position holding")?;
        Ok(self.0)
    }
    pub fn collateral(self, asset: impl AssetId, amount: impl ToString) -> Self {
        self.leg(LegRole::Collateral, asset, amount)
    }
}

impl Contingent {
    pub fn outcome(self, token: impl AssetId, shares: impl ToString) -> Self {
        self.leg(LegRole::Outcome, token, shares)
    }
}

#[cfg(feature = "evm")]
pub use evm::*;

#[cfg(feature = "evm")]
mod evm {
    use std::marker::PhantomData;

    use alloy_primitives::{Address, Bytes, U256, address, hex};
    use alloy_provider::bindings::IMulticall3;
    use alloy_sol_types::SolCall;
    use serde_json::json;

    use super::*;

    /// Multicall3, at the same address on every chain the host serves.
    pub const MULTICALL3: Address = address!("0xcA11bde05977b3631167028862bE2a173976CA11");

    fn address(text: &str) -> Result<Address> {
        text.parse()
            .map_err(|_| err("invalid_items", format!("{text} is not an address")))
    }

    impl ItemShape for Address {
        fn from_item(item: Item) -> Result<Self> {
            match item {
                Item::Contract(a) => address(&a),
                other => Err(wrong("contract", &other)),
            }
        }
        fn into_item(self) -> Item {
            Item::Contract(format!("{self:#x}"))
        }
    }

    /// An NFT: its contract and token id.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Nft {
        pub contract: Address,
        pub id: U256,
    }

    impl ItemShape for Nft {
        fn from_item(item: Item) -> Result<Self> {
            match item {
                Item::Nft(n) => Ok(Self {
                    contract: address(&n.contract)?,
                    id: n
                        .id
                        .parse()
                        .map_err(|_| err("invalid_items", format!("{} is not a token id", n.id)))?,
                }),
                other => Err(wrong("nft", &other)),
            }
        }
        fn into_item(self) -> Item {
            Item::Nft(NftId {
                contract: format!("{:#x}", self.contract),
                id: self.id.to_string(),
            })
        }
    }

    impl ReadCtx {
        /// One typed `eth_call` at this context's block.
        pub async fn call<C: SolCall>(&self, to: Address, call: &C) -> Result<C::Return> {
            let mut batch = self.batch();
            let slot = batch.add(to, call);
            batch.run().await?.get(slot)
        }

        /// This chain's deployment from a generated `<label>::ADDRESS` table.
        pub fn deployed(&self, table: &[(&str, &str)]) -> Result<Address> {
            let id = self.chain_id()?;
            let name = crate::chain::evm_chain_name(id)
                .ok_or_else(|| err("chain_unknown", format!("no chain name for {id}")))?;
            let (_, address) = (table.iter())
                .find(|(chain, _)| *chain == name)
                .ok_or_else(|| err("not_deployed", format!("no deployment on {name}")))?;
            address
                .parse()
                .map_err(|_| err("not_deployed", format!("{address} is not an address")))
        }

        /// An empty batch of typed calls at this context's block.
        pub fn batch(&self) -> Batch<'_> {
            Batch {
                ctx: self,
                calls: Vec::new(),
            }
        }
    }

    /// Typed `eth_call`s read together: one Multicall3 `aggregate3`, one
    /// counted read (a batch of one is a plain `eth_call`). `add` returns a
    /// [`Slot`]; after `run`, [`Replies::get`] decodes it. A call that
    /// reverts fails only its own slot. Inside a multicall `msg.sender` is
    /// Multicall3, so a view that depends on the caller is read alone.
    pub struct Batch<'a> {
        ctx: &'a ReadCtx,
        calls: Vec<(Address, Bytes)>,
    }

    /// Where one call's reply is in [`Replies`].
    pub struct Slot<C>(usize, PhantomData<fn() -> C>);

    impl<C> Clone for Slot<C> {
        fn clone(&self) -> Self {
            *self
        }
    }
    impl<C> Copy for Slot<C> {}

    /// The replies of a [`Batch`], in order.
    pub struct Replies(Vec<Result<Bytes>>);

    impl Batch<'_> {
        pub fn add<C: SolCall>(&mut self, to: Address, call: &C) -> Slot<C> {
            self.calls.push((to, call.abi_encode().into()));
            Slot(self.calls.len() - 1, PhantomData)
        }

        pub fn len(&self) -> usize {
            self.calls.len()
        }

        pub fn is_empty(&self) -> bool {
            self.calls.is_empty()
        }

        pub async fn run(self) -> Result<Replies> {
            let evm = self.ctx.evm()?;
            let eth_call =
                |to: &Address, data: &Bytes| json!([{ "to": to, "data": data }, "latest"]);
            let replies = match self.calls.as_slice() {
                [] => Vec::new(),
                [(to, data)] => match evm.read("eth_call", eth_call(to, data)).await {
                    Ok(value) => vec![bytes(value)],
                    // A revert or an RPC failure fails the slot; a refusal the call.
                    Err(e) if e.code == "chain_read_failed" => vec![Err(e)],
                    Err(e) => return Err(e),
                },
                calls => {
                    let calls = (calls.iter())
                        .map(|(target, data)| IMulticall3::Call3 {
                            target: *target,
                            allowFailure: true,
                            callData: data.clone(),
                        })
                        .collect();
                    let data: Bytes = IMulticall3::aggregate3Call { calls }.abi_encode().into();
                    let reply = evm.read("eth_call", eth_call(&MULTICALL3, &data)).await?;
                    let results = IMulticall3::aggregate3Call::abi_decode_returns(&bytes(reply)?)
                        .map_err(|e| err("bad_reply", e.to_string()))?;
                    (results.into_iter())
                        .map(|r| match r.success {
                            true => Ok(r.returnData),
                            false => Err(err("reverted", "the call reverted")),
                        })
                        .collect()
                }
            };
            Ok(Replies(replies))
        }
    }

    fn bytes(value: serde_json::Value) -> Result<Bytes> {
        let text = value.as_str().unwrap_or_default();
        hex::decode(text)
            .map(Into::into)
            .map_err(|e| err("bad_reply", e.to_string()))
    }

    impl Replies {
        /// The decoded reply; an error when the call reverted or returned
        /// nothing that decodes (a call to an address without code).
        pub fn get<C: SolCall>(&self, slot: Slot<C>) -> Result<C::Return> {
            let bytes = self.0[slot.0].as_ref().map_err(Clone::clone)?;
            C::abi_decode_returns(bytes).map_err(|e| err("bad_reply", e.to_string()))
        }
    }

    impl AssetId for Address {
        fn id(&self) -> String {
            format!("{self:#x}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::scaled;

    #[test]
    fn scaled_reads_a_raw_factor_as_a_decimal() {
        assert_eq!(scaled("1850000000000000000", 18), "1.85");
        assert_eq!(scaled("1234567890000000000", 18), "1.2345");
        assert_eq!(scaled("2000000000000000000", 18), "2");
        assert_eq!(scaled("500000000000000000", 18), "0.5");
        assert_eq!(scaled("0", 18), "0");
    }
}
