#!/usr/bin/env sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$repo_root"
metadata_file=$(mktemp)
trap 'rm -f "$metadata_file"' EXIT
cargo metadata --locked --offline --format-version 1 > "$metadata_file"

python3 - "$metadata_file" <<'PY'
import json
import re
import subprocess
import sys
from pathlib import Path

metadata = json.loads(Path(sys.argv[1]).read_text())
root = Path.cwd()
reth_root = root.parent / "reth"
adapter_root = root.parent / "dogeos-evm2"
base = "5f26a52e15d2dd52d823fc44ad76138868de2cd0"
packages = metadata["packages"]
members = set(metadata["workspace_members"])


def require(condition, message):
    if not condition:
        raise SystemExit(f"dependency provenance violation: {message}")


def source(repository, revision):
    return f"git+https://github.com/{repository}?rev={revision}#{revision}"


def single(name, version=None, expected_source=None, checkout=None):
    selected = [p for p in packages if p["name"] == name]
    require(len(selected) == 1, f"expected exactly one {name}, found {len(selected)}")
    package = selected[0]
    if version:
        require(package["version"] == version, f"unexpected {name} version {package['version']}")
    if checkout:
        require(package["source"] is None and Path(package["manifest_path"]).resolve().is_relative_to(checkout.resolve()),
                f"{name} must come from the sibling experiment checkout")
    else:
        require(package["source"] == expected_source, f"unexpected {name} source {package['source']}")


subprocess.run(["git", "-C", str(reth_root), "merge-base", "--is-ancestor", base, "HEAD"], check=True)
branch = subprocess.check_output(["git", "-C", str(reth_root), "branch", "--show-current"], text=True).strip()
require(branch == "codex/kasei-hegota", "Reth is not on the Kasei Hegota patch branch")
evm2 = source("Rimeeeeee/evm2", "9678cbdf55c18aad0b7bee902043e511ba789cd6")
alloy = source("Rimeeeeee/alloy", "d63a3aaa21c33ae488f09e56641bc4303be43110")
eips = source("Rimeeeeee/eips", "9e16adc80c86fb941b5ac51bbbcda50901e6e31a")
core = source("Rimeeeeee/reth-core", "306c376a3aff2a290eb6e2b3ee982fcf398667bb")
allowed_git = {
    evm2, alloy, eips, core,
    source("awslabs/shuttle", "dd6df3cf67a79f2d0a278ef6f121cce5d508251c"),
    source("leanEthereum/leanVM", "c61a17c4349fc810cb3715cf6d7ae71a871da365"),
    source("scroll-tech/da-codec", "54929786434f00efd00431517a332f1ec8ca58d4"),
}
core_names = {"reth-codecs", "reth-codecs-derive", "reth-primitives-traits", "reth-rpc-traits", "reth-zstd-compressors"}
for name in core_names:
    single(name, "0.9.0", core)
single("reth-node-builder", "2.12.1", checkout=reth_root)
single("dogeos-evm2", checkout=adapter_root)
single("evm2", expected_source=evm2)
single("evm2-macros", expected_source=evm2)
single("alloy-consensus", "2.8.0", alloy)
single("alloy-eips", "2.8.0", alloy)
single("alloy-eip7928", "0.4.13", eips)
single("alloy-eip8141", "0.2.0", eips)
for package in packages:
    name, selected = package["name"], package["source"]
    require(not re.search(r"(^|[-_])revm($|[-_])", name) and name != "alloy-evm",
            f"legacy runtime package {name} is present")
    if name.startswith("reth-") or name == "reth":
        single(name, expected_source=core if name in core_names else None,
               checkout=None if name in core_names else reth_root)
    if re.search(r"(^|[-_])evm2($|[-_])", name):
        single(name, expected_source=evm2 if name != "dogeos-evm2" else None,
               checkout=adapter_root if name == "dogeos-evm2" else None)
    if selected is None and package["id"] not in members:
        path = Path(package["manifest_path"]).resolve()
        require(path.is_relative_to(reth_root.resolve()) or path.is_relative_to(adapter_root.resolve()),
                f"unexpected local package {name}: {path}")
    if selected and selected.startswith("git+"):
        require(selected in allowed_git, f"unreviewed git source {selected}")
print("dependency graph verified: local Kasei/Hegota patch queue / one evm2 / pinned upstream PQ dependencies / no REVM")
PY
