# Position views v1

Check a package's local position directory from the SDK checkout.

```sh
cargo run -p aomi-spec --no-default-features --bin position-check -- ../packages/packages/jupiter-lend/positions/borrow
```

Append a derived JSON object file to check that the script output supplies every referenced field. The checker reads local descriptors only. It never fetches sources, evaluates Starlark, registers a release or authorizes wallet operations. The host must separately approve reads, evaluate the script in its sandbox and validate its result before rendering.

## Directory layout

- `query.json` declares 1–16 ordered sources. A source has a unique id and a dotted host source name. Optional string arguments may refer to `$wallet` or a previous source's `$id.field`. The host controls the available sources and freshness.
- `derive.star` contains a nonempty UTF-8 script. The checker verifies the file envelope only.
- `fixtures/*.json` contains 1–64 synthetic evidence snapshots. Each must be a nonempty object up to 256 KiB. The host's fixture runner checks the source-specific payloads.
- `view.json` declares 1–4 uniquely named tabs with up to 20 blocks each. Holdings and Details belong to the host. Text is plain text. Values beginning with `$name` refer to one derived field, with no expression evaluation. A dollar sign followed by a digit denotes a currency literal.
- Optional `formats.json` maps referenced names to `unit:divisor:decimals`. For example, `{"ltv":"%:100:1"}` displays 3231 as 32.3%. The divisor must be positive and precision may be 0–12.

## Example descriptors

```json
{"version":1,"sources":[{"id":"position","source":"jupiter.borrow","args":{"wallet":"$wallet"}}]}
```

```json
{"version":1,"tabs":[{"label":"Health","blocks":[
  {"type":"gauge","label":"Loan to value","value":"$ltv","limit":90},
  {"type":"rows","rows":[["Status","$status"]]},
  {"type":"note","text":"Illustrative threshold"}
]}]}
```

Other blocks include `metric` (label, value, optional hint), `slider` (unique key, label, min, max, step, initial, unit), `range` (lower, upper, value, points) and `bars` (label, points). Series contain 1–256 nonnegative numbers. Sliders allow up to 10,000 steps. Numeric gauge literals use percentage points. Bound gauge and range values require numeric results.

## Distribution

Register each view under the ID of the reader it describes in the package's
`aomi.yaml`.

```yaml
views:
  positions:
    loans: borrow
```

For reader `loans`, the release includes `positions/borrow/query.json`,
`view.json`, `derive.star` and, when present, `formats.json`. Local fixtures
and preview configuration stay outside the release. Changing any included
bytes changes the digest. The host calls `Bundle::position_view("loans")`
on that release. A missing view leaves the standard position display intact.
