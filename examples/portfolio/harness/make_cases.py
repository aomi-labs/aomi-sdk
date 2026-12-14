"""Builds cases.json for the portfolio reader spike from the Dec 8 fixtures.

    python3 -I make_cases.py <notes/portfolio/fixtures> <morpho-vaults.json>

Ground truth: fixtures/ground-truth/<id>.json (block-pinned, exact wei). The
many-vault cases add real Ethereum MetaMorpho vaults (Morpho's public API,
top by assets) to a real holder's two vaults; the holder has no shares in the
added ones, which still cost the same reads.
"""
import json
import os
import sys

fixtures, morpho = sys.argv[1], sys.argv[2]
CHAIN = {"ethereum": 1, "base": 8453, "arbitrum": 42161}
here = os.path.dirname(os.path.abspath(__file__))


def gt(fid):
    with open(os.path.join(fixtures, "ground-truth", f"{fid}.json")) as f:
        return json.load(f)


def low(a):
    return a.lower()


def expect(g, protocols):
    out = []
    for p in g["positions"]:
        if p.get("protocol") not in protocols:
            continue
        c = p["contracts"]
        for leg in p["legs"]:
            role, asset, raw = leg["role"], low(leg["tokenAddress"]), leg["raw"]
            if p["kind"] == "vault":
                contract = low(c["vault"])
                role = {"shares": "held", "supply": "underlying"}[role]
            elif p["kind"] == "lp-token":
                contract = low(c["pair"])
                role = {"lp-token": "held", "lp": "derived"}[role]
            elif p["kind"] == "lending":
                contract = low(c["pool"])
                role = {"supply": "supplied", "borrow": "borrowed"}[role]
            else:
                continue
            out.append({"contract": contract, "role": role, "asset": asset, "amount": raw})
    return out


def read_case(cid, fid, package, reader, protocols, items=None):
    g = gt(fid)
    exp = expect(g, protocols)
    if items is None:
        items = sorted({e["contract"] for e in exp})
    return {"id": cid, "fixture": fid, "package": package, "reader": reader, "op": "read",
            "chain_id": CHAIN[g["chain"]], "block": g["block"], "wallet": low(g["address"]),
            "items": items, "expect": exp}


cases = []
vault = ("erc4626", "vaults", ["Morpho Vault", "Yearn v3"])
for cid, fid in [("vault-morpho-base-1", "evm-metamorpho-base-1"),
                 ("vault-morpho-base-2", "evm-metamorpho-base-2"),
                 ("vault-morpho-eth", "evm-metamorpho-eth"),
                 ("vault-yearn3-usdc", "evm-yearn3-usdc"),
                 ("vault-safe-2", "ctl-safe-2-aave-morpho")]:
    cases.append(read_case(cid, fid, *vault))

held = cases[-1]["items"]
with open(morpho) as f:
    extra = [low(v["address"]) for v in json.load(f)["data"]["vaults"]["items"]]
extra = [v for v in extra if v not in held]
skip = set(json.load(open(os.path.join(here, "skip_vaults.json")))) if os.path.exists(
    os.path.join(here, "skip_vaults.json")) else set()
extra = [v for v in extra if v not in skip]
for n in (20, 50):
    c = read_case(f"vault-many-{n}", "ctl-safe-2-aave-morpho", *vault,
                  items=held + extra[: n - len(held)])
    cases.append(c)
# Stress: the 50 vaults ten times over (500 items, duplicates allowed), to
# find where one multicall or one evm-read-many chunking stops.
c = read_case("vault-stress-500", "ctl-safe-2-aave-morpho", *vault, items=cases[-1]["items"] * 10)
cases.append(c)

pair =("uniswap-v2", "v2_pairs", ["Uniswap v2"])
for cid, fid in [("univ2-wethusdc", "evm-univ2-wethusdc"), ("univ2-wethusdt", "evm-univ2-wethusdt")]:
    cases.append(read_case(cid, fid, *pair))

block = gt("evm-univ2-wethusdc")["block"]
for cid, addr, want in [
    ("confirm-univ2-wethusdc", "0xb4e16d0168e52d35cacd2c6185b44281ec28c9dc", True),
    ("confirm-univ2-wethusdt", "0x0d4a11d5eeaac28ec3f61d100daf4d40471f1852", True),
    ("confirm-sushi-wethusdc", "0x397ff1542f962076d0bfe58ea045ffa2d347aca0", False),
    ("confirm-usdc-token", "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48", False),
    ("confirm-eoa", "0x7b96d5cd958edac3486e533ff19dd75e96777982", False),
]:
    cases.append({"id": cid, "package": "uniswap-v2", "reader": "v2_pairs", "op": "confirm",
                  "chain_id": 1, "block": block, "items": [addr], "expect_confirm": want})

aave = ("aave-v3", "v3_accounts", ["Aave v3", "Aave v3 (Prime market)"])
core, prime = "0x87870bca3f3fd6335c3f4ce8392d69350b4fa4e2", "0x4e033931ad43597d96d6bcc25c280717730b58b1"
for cid, fid, items in [("aave-base-debt", "evm-aave3-base-sb", None),
                        ("aave-arb-debt", "evm-aave3-arb", None),
                        ("aave-eth-debt", "evm-aave3-eth-sb-1", None),
                        ("aave-eth-safe-2", "ctl-safe-2-aave-morpho", [core, prime]),
                        ("aave-eth-multi", "evm-aave3-multi-market", [core, prime])]:
    cases.append(read_case(cid, fid, *aave, items=items))

with open(os.path.join(here, "cases.json"), "w") as f:
    json.dump(cases, f, indent=1)
    f.write("\n")
print(len(cases), "cases")
