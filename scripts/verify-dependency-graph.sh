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


reth = source("DogeOS69/reth", "f4d995ad57e4acbe8baae54ab2740e29837e2289")
adapter = source("DogeOS69/dogeos-evm2", "1adc45907e26eebd191d371aeae5d2127aa7c459")
evm2 = source("DogeOS69/evm2", "f69a3eed6ee89b3f48140b9f37e5a9c1d6ee25a9")
alloy = source("Rimeeeeee/alloy", "c0455bf16389f50c80c8e48e381cc19476c150f5")
eips = source("Rimeeeeee/eips", "f95280dda9c7cebea02fc6fe9c783a2780443e13")
core = source("Rimeeeeee/reth-core", "084928c1655c86bd76edc2959064a5e0c39d67dd")
allowed_git = {
    reth, adapter, evm2, alloy, eips, core,
    source("paradigmxyz/rust-rocksdb", "8ce1adc5994df1838d17ae5472997f808648405d"),
    source("awslabs/shuttle", "dd6df3cf67a79f2d0a278ef6f121cce5d508251c"),
    source("leanEthereum/leanVM", "9e2be15fa108cebd2b374f20e7e5955af6cacdbf"),
    source("scroll-tech/da-codec", "54929786434f00efd00431517a332f1ec8ca58d4"),
}
core_names = {"reth-codecs", "reth-codecs-derive", "reth-primitives-traits", "reth-rpc-traits", "reth-zstd-compressors"}
for name in core_names:
    single(name, "0.9.0", core)
single("reth-node-builder", "2.12.1", reth)
single("dogeos-evm2", expected_source=adapter)
single("evm2", expected_source=evm2)
single("evm2-macros", expected_source=evm2)
single("alloy-consensus", "2.9.0", alloy)
single("alloy-eips", "2.9.0", alloy)
single("alloy-eip7928", "0.4.14", eips)
single("alloy-eip8141", "0.3.0", eips)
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
