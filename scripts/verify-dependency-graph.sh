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
import sys
from pathlib import Path

metadata = json.loads(Path(sys.argv[1]).read_text())
packages = metadata["packages"]
members = set(metadata["workspace_members"])


def require(condition, message):
    if not condition:
        raise SystemExit(f"dependency provenance violation: {message}")


def source(repository, revision):
    return f"git+https://github.com/{repository}?rev={revision}#{revision}"


def single(name, version=None, expected_source=None):
    selected = [p for p in packages if p["name"] == name]
    require(len(selected) == 1, f"expected exactly one {name}, found {len(selected)}")
    package = selected[0]
    if version:
        require(package["version"] == version, f"unexpected {name} version {package['version']}")
    require(package["source"] == expected_source, f"unexpected {name} source {package['source']}")


reth = source("DogeOS69/reth", "1c35135572cb6799effb7b586b7c1320c9d70df6")
adapter = source("DogeOS69/dogeos-evm2", "0e4321f5feb5987b00d24a3f6f3c748556e38bf5")
evm2 = source("Rimeeeeee/evm2", "9678cbdf55c18aad0b7bee902043e511ba789cd6")
alloy = source("Rimeeeeee/alloy", "d63a3aaa21c33ae488f09e56641bc4303be43110")
eips = source("Rimeeeeee/eips", "9e16adc80c86fb941b5ac51bbbcda50901e6e31a")
core = source("Rimeeeeee/reth-core", "306c376a3aff2a290eb6e2b3ee982fcf398667bb")
allowed_git = {
    reth, adapter, evm2, alloy, eips, core,
    source("awslabs/shuttle", "dd6df3cf67a79f2d0a278ef6f121cce5d508251c"),
    source("leanEthereum/leanVM", "c61a17c4349fc810cb3715cf6d7ae71a871da365"),
    source("scroll-tech/da-codec", "54929786434f00efd00431517a332f1ec8ca58d4"),
}
core_names = {"reth-codecs", "reth-codecs-derive", "reth-primitives-traits", "reth-rpc-traits", "reth-zstd-compressors"}
for name in core_names:
    single(name, "0.9.0", core)
single("reth-node-builder", "2.12.1", reth)
single("dogeos-evm2", expected_source=adapter)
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
        single(name, expected_source=core if name in core_names else reth)
    if name == "jsonrpsee" or name.startswith("jsonrpsee-"):
        single(name, expected_source=reth)
    if re.search(r"(^|[-_])evm2($|[-_])", name):
        single(name, expected_source=adapter if name == "dogeos-evm2" else evm2)
    if selected is None:
        require(package["id"] in members,
                f"unexpected local package {name}: {package['manifest_path']}")
    if selected and selected.startswith("git+"):
        require(selected in allowed_git, f"unreviewed git source {selected}")
print("dependency graph verified: pinned remote Kasei/Hegota patch queue / one evm2 / pinned upstream PQ dependencies / no REVM")
PY
