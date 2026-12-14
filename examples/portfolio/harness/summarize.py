"""Summarize Multicall3 reader runs. Pairs are native / sandbox."""
import json
from pathlib import Path

here = Path(__file__).parent
out = here / "out"


def runs(report):
    return {
        row["case"]: {run["runtime"]: run for run in row["runs"]}
        for row in report["results"]
        if row["mode"] == "multicall"
    }


def timings(pair, digits):
    if not pair:
        return "-"
    values = []
    for runtime in ("native", "sandbox"):
        run = pair[runtime]
        value = f"{run['ms']:.{digits}f}"
        if run.get("throttled"):
            value += f"*{run['throttled']}"
        if "error" in run:
            value += " E"
        values.append(value)
    return " / ".join(values)


if not (out / "replay.json").exists():
    raise SystemExit("Run portfolio-harness replay first.")

replay = json.loads((out / "replay.json").read_text())
cases = {case["id"]: case for case in json.loads((here / "cases.json").read_text())}
live = {}
for path in (out / "live.json", out / "live-stress.json"):
    if path.exists():
        live.update(runs(json.loads(path.read_text())))

print("| case | reader | items | correct | reads | RPC calls | live ms (n / s) | replay ms (n / s) |")
print("|---|---|---|---|---|---|---|---|")
for key, pair in runs(replay).items():
    case = cases[key]
    native, sandbox = pair["native"], pair["sandbox"]
    correct = "yes" if native.get("correct") and sandbox.get("correct") else "NO"
    if native.get("correct") and "chain_read_limit" in sandbox.get("error", ""):
        correct = "sandbox read limit"
    print(f"| {key} | {case['reader']} | {len(case['items'])} | {correct} "
          f"| {native['host_reads']} | {native['rpc']} "
          f"| {timings(live.get(key), 0)} | {timings(pair, 2)} |")

print()
print("compile:", json.dumps(replay.get("compile")))
