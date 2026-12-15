"""The converter proof: `aomi-build-core migrate` on a 1.x project root
(its `aomi.toml` and every package under it, in one pass) into <out>/root;
the checkout is only read.

    python3 -I build-core/tests/migrate_proof.py <aomi-build-core> <project root> <out dir>

Per package: whether the descriptor the old aomi.toml compiles to and the
one the new aomi.yaml compiles to are byte-identical (both with this SDK),
and, where the checkout has a committed generated/descriptor.json, whether
the new one equals it, token entries included. The project root is
migrated as a whole because packages inherit `aomi-sdk` from its Cargo
workspace, whose pin migrate moves. Writes <out>/proof.json and prints one
line per package.
"""
import json
import os
import subprocess
import sys

binary, src, out = sys.argv[1], sys.argv[2], sys.argv[3]
copy = os.path.join(out, "root")
r = subprocess.run([binary, "migrate", src, "--out", copy], capture_output=True, text=True)
try:
    report = json.loads(r.stdout)
except ValueError:
    sys.exit("migrate: " + (r.stdout + r.stderr)[:500])
if "packages" not in report:
    sys.exit("migrate: %s" % report.get("error"))
rows = []
for entry in report["packages"]:
    path, row = entry["path"], dict(entry["result"])
    if "error" in row:
        row["failure"] = row["error"]["message"]
    committed = os.path.join(src, path, "generated", "descriptor.json")
    after = os.path.join(copy, path, "generated", "descriptor.json")
    anchor = None
    # A package that did not convert keeps its old files in the copy.
    if "error" not in row and os.path.isfile(committed) and os.path.isfile(after):
        theirs, ours = json.load(open(committed)), json.load(open(after))
        anchor = theirs == ours
        if not anchor:
            diff = []
            for k in sorted(set(theirs["contracts"]) | set(ours["contracts"])):
                a, b = theirs["contracts"].get(k) or {}, ours["contracts"].get(k) or {}
                if a != b:
                    diff.append([k, sorted(x for x in set(a) | set(b) if a.get(x) != b.get(x))])
            row["anchor_diff"] = diff[:5]
    row["committed_descriptor_matches"] = anchor
    row["name"] = os.path.basename(path)
    rows.append(row)
os.makedirs(out, exist_ok=True)
with open(os.path.join(out, "proof.json"), "w") as f:
    json.dump({"project_identical": report.get("project_identical"),
               "error": report.get("error"), "packages": rows}, f, indent=1)
print("project", "identical" if report.get("project_identical") else "DIFF",
      (report.get("error") or {}).get("message", ""))
for row in rows:
    print(row["name"], "identical" if row.get("identical") else "DIFF",
          "committed=%s" % row.get("committed_descriptor_matches"),
          (row.get("failure") or "")[:200], row.get("anchor_diff", ""))
