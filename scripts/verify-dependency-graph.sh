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
import tomllib
from pathlib import Path

metadata = json.loads(Path(sys.argv[1]).read_text())
manifest = tomllib.loads(Path("Cargo.toml").read_text())
dependencies = manifest["workspace"]["dependencies"]
packages = metadata["packages"]


def require(condition, message):
    if not condition:
        raise SystemExit(f"dependency provenance violation: {message}")


def immutable_source(dependency, name):
    require("path" not in dependency, f"{name} still uses a development path")
    revision = dependency.get("rev", "")
    require(re.fullmatch(r"[0-9a-f]{40}", revision), f"{name} requires a full immutable git revision")
    require("git" in dependency and "branch" not in dependency and "tag" not in dependency,
            f"{name} must use an immutable remote git source")
    return f'git+{dependency["git"]}?rev={revision}#{revision}'


def single(name, version=None, source=None):
    selected = [package for package in packages if package["name"] == name]
    require(len(selected) == 1, f"expected exactly one {name}, found {len(selected)}")
    package = selected[0]
    if version is not None:
        require(package["version"] == version, f'{name} version {package["version"]}, expected {version}')
    if source is not None:
        require(package["source"] == source, f'{name} source {package["source"]}, expected {source}')


reth = "git+https://github.com/DogeOS69/reth.git?tag=tsuki-v0.14.4-reth-v2.11.0#0d49e1a7227e1ec938ed67cbfbe3656061693c54"
for name, dependency in dependencies.items():
    if isinstance(dependency, dict) and dependency.get("git") == "https://github.com/DogeOS69/reth.git":
        require(dependency.get("tag") == "tsuki-v0.14.4-reth-v2.11.0"
                and not any(key in dependency for key in ("rev", "branch", "path")),
                f"{name} must use the approved Reth tag")
adapter = immutable_source(dependencies["dogeos-evm2"], "dogeos-evm2")
require(adapter == "git+https://github.com/DogeOS69/dogeos-evm2.git?rev=0af9c49f3ca5f9e591730e6aadc6b12368186692#0af9c49f3ca5f9e591730e6aadc6b12368186692", "adapter differs from the reviewed Phase B source")
evm2 = "git+https://github.com/DaniPopes/evm2?rev=66687c18b34d3bdbb899f5eb7605070615c03475#66687c18b34d3bdbb899f5eb7605070615c03475"
core = "git+https://github.com/paradigmxyz/reth-core?rev=275ce4cf5befeb9f1e8acd935ff2882d2d25fc61#275ce4cf5befeb9f1e8acd935ff2882d2d25fc61"
da = "git+https://github.com/scroll-tech/da-codec?rev=54929786434f00efd00431517a332f1ec8ca58d4#54929786434f00efd00431517a332f1ec8ca58d4"
require(immutable_source(dependencies["evm2"], "evm2") == evm2, "evm2 pin differs from Reth's selected release")
require(immutable_source(dependencies["encoder-standard"], "DA encoder") == da, "DA encoder pin changed")
for name in ("evm2", "evm2-inspectors"):
    require(immutable_source(manifest["patch"]["https://github.com/alloy-rs/evm2"][name], name) == evm2,
            f"{name} redirect patch differs from the selected release")
core_names = {"reth-codecs", "reth-codecs-derive", "reth-primitives-traits", "reth-rpc-traits", "reth-zstd-compressors"}
for name in core_names:
    require(immutable_source(manifest["patch"]["crates-io"][name], name) == core, f"{name} root patch differs")
    single(name, "0.8.2", core)
single("reth-node-builder", "2.11.0", reth)
single("dogeos-evm2", source=adapter)
single("evm2", source=evm2)
single("evm2-macros", source=evm2)
single("alloy-consensus", "2.5.0")
single("alloy-primitives", "1.6.1")
single("alloy-trie", "0.9.9")
single("curve25519-dalek", "5.1.0")
single("zstd-sys", "2.1.2+zstd.1.5.7")
require(sorted(package["version"] for package in packages if package["name"] == "zstd") == ["0.13.3", "0.14.3"], "DA/Reth zstd selections changed")
require(sorted(package["version"] for package in packages if package["name"] == "zstd-safe") == ["7.4.0", "8.2.0"], "DA/Reth zstd-safe selections changed")
for name in ("alloy-sol-types", "alloy-sol-macro", "alloy-sol-macro-expander", "alloy-sol-macro-input", "alloy-sol-type-parser", "alloy-dyn-abi", "alloy-json-abi"):
    single(name, "1.6.1")
for name in ("alloy-consensus-any", "alloy-provider", "alloy-pubsub", "alloy-rpc-types", "alloy-rpc-types-admin", "alloy-rpc-types-anvil", "alloy-rpc-types-any", "alloy-rpc-types-beacon", "alloy-rpc-types-mev", "alloy-rpc-types-trace", "alloy-rpc-types-txpool", "alloy-signer", "alloy-signer-local", "alloy-transport-ipc", "alloy-transport-ws", "alloy-tx-macros", "alloy-eips", "alloy-network", "alloy-network-primitives", "alloy-genesis", "alloy-json-rpc", "alloy-rpc-types-engine", "alloy-rpc-types-eth", "alloy-rpc-types-debug", "alloy-rpc-client", "alloy-serde", "alloy-transport", "alloy-transport-http"):
    single(name, "2.5.0")

members = set(metadata["workspace_members"])
allowed_git = {reth, adapter, evm2, core, da}
for package in packages:
    name, source = package["name"], package["source"]
    require(not re.search(r"(^|[-_])revm($|[-_])", name) and name != "alloy-evm",
            f"legacy runtime package {name} is present; A1 is an external oracle only")
    if name.startswith("reth-") or name == "reth":
        require(package["id"] not in members, f"vendored Reth package {name}")
        require(source == (core if name in core_names else reth), f"unexpected Reth source for {name}: {source}")
    if re.search(r"(^|[-_])evm2($|[-_])", name):
        require(source == (adapter if name == "dogeos-evm2" else evm2), f"unexpected evm2 source for {name}: {source}")
    require(source is not None or package["id"] in members, f"non-workspace path package {name}")
    if source and source.startswith("git+"):
        require(source in allowed_git, f"unreviewed git source {source}")
require({package["source"] for package in packages if package["source"] and package["source"].startswith("git+")} == allowed_git,
        "selected git source set is incomplete")
print("dependency graph verified: Reth 2.11 / one native evm2 + reth-core family / no REVM or alloy-evm / immutable remote sources")
PY
