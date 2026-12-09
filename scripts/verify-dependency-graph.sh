#!/usr/bin/env sh
set -eu

metadata_file=$(mktemp)
trap 'rm -f "$metadata_file"' EXIT

cargo metadata --locked --offline --format-version 1 > "$metadata_file"

python3 - <<'PYTHON'
import tomllib
from pathlib import Path

dependencies = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["dependencies"]
for name, dependency in dependencies.items():
    if isinstance(dependency, dict) and dependency.get("git") == "https://github.com/DogeOS69/reth.git":
        if dependency.get("tag") != "tsuki-v0.14.4-reth-v2.8.1" or any(
            key in dependency for key in ("rev", "branch", "path")
        ):
            raise SystemExit(f"dependency provenance violation: {name} must use the approved Reth tag")
PYTHON

# `DogeOS69/reth` is the clean upstream-lineage patch fork. Exact source
# allowlisting also excludes the legacy, heavily modified `DogeOS69/scroll-reth`.
reth_source="git+https://github.com/DogeOS69/reth.git?tag=tsuki-v0.14.4-reth-v2.8.1#490ae46caecc12850ef0fc5e8c2737a2025ddbad"
revm_scroll_source="git+https://github.com/DogeOS69/dogeos-revm.git?rev=77a60901f189bce47d9dcc69df7d471293acdabf#77a60901f189bce47d9dcc69df7d471293acdabf"
discv5_source="git+https://github.com/sigp/discv5?rev=7663c00#7663c00ee0837ea98547caaedede95d9d6736f4d"
da_codec_source="git+https://github.com/scroll-tech/da-codec?rev=54929786434f00efd00431517a332f1ec8ca58d4#54929786434f00efd00431517a332f1ec8ca58d4"

single_package() {
    name=$1
    version=$2
    jq -e --arg name "$name" --arg version "$version" '
        [.packages[] | select(.name == $name)]
        | length == 1 and .[0].version == $version
    ' "$metadata_file" > /dev/null
}

single_package revm 43.0.3
single_package alloy-evm 0.39.0
single_package alloy-consensus 2.5.0
single_package alloy-primitives 1.6.1
for package in alloy-sol-types alloy-sol-macro alloy-sol-macro-expander alloy-sol-macro-input alloy-sol-type-parser; do
    single_package "$package" 1.6.1
done

# Reth 2.8.1 requires one reviewed registry compatibility family and one Alloy API family.
for package in reth-codecs reth-codecs-derive reth-primitives-traits reth-rpc-traits reth-zstd-compressors; do
    single_package "$package" 0.8.2
done
for package in alloy-consensus-any alloy-provider alloy-pubsub alloy-rpc-types alloy-rpc-types-admin alloy-rpc-types-anvil alloy-rpc-types-any alloy-rpc-types-beacon alloy-rpc-types-mev alloy-rpc-types-trace alloy-rpc-types-txpool alloy-signer alloy-signer-local alloy-transport-ipc alloy-transport-ws alloy-tx-macros alloy-eips alloy-network alloy-network-primitives alloy-genesis alloy-json-rpc alloy-rpc-types-engine alloy-rpc-types-eth alloy-rpc-types-debug alloy-rpc-client alloy-serde alloy-transport alloy-transport-http; do
    single_package "$package" 2.5.0
done
single_package alloy-dyn-abi 1.6.1
single_package alloy-json-abi 1.6.1
single_package alloy-trie 0.9.8

# No dependency or selected feature may introduce the alternate evm2 execution stack.
jq -e '
    ([.packages[].name | select(test("(^|[-_])evm2($|[-_])"))] | length == 0)
    and ([.resolve.nodes[].features[] | select(test("(^|[-_/])evm2($|[-_/])"))] | length == 0)
' "$metadata_file" > /dev/null

jq -e --arg source "$revm_scroll_source" '
    [.packages[] | select(.name == "revm-scroll") | .source]
    == [$source]
' "$metadata_file" > /dev/null

jq -e --arg source "$reth_source" '
    [.packages[] | select(.name == "reth-node-builder") | .source]
    == [$source]
' "$metadata_file" > /dev/null

# Reth registry compatibility crates are allowed, but every git-sourced Reth
# crate must come from the selected reviewed commit. A null source here would
# indicate a vendored or path-overridden Reth crate.
jq -e --arg source "$reth_source" '
    [.packages[]
     | select(.name | test("^reth(-|$)"))
     | select(.source == null or (.source | startswith("git+")))
     | .source] as $sources
    | ($sources | length > 0) and all($sources[]; . == $source)
' "$metadata_file" > /dev/null

jq -e \
    --arg reth "$reth_source" \
    --arg revm_scroll "$revm_scroll_source" \
    --arg discv5 "$discv5_source" \
    --arg da_codec "$da_codec_source" '
    ([.packages[].source | select(. != null and startswith("git+"))] | unique | sort)
    == ([$reth, $revm_scroll, $da_codec, $discv5] | sort)
' "$metadata_file" > /dev/null

jq -e '
    .workspace_members as $members
    | [.packages[]
       | select(.id as $id | $members | index($id))
       | .name
       | select(test("^reth(-|$)"))]
    | length == 0
' "$metadata_file" > /dev/null

echo "dependency graph verified: Reth 2.8.1 / REVM 43.0.3 / Alloy 2.5.0 / DogeOS revm-scroll / no evm2"
