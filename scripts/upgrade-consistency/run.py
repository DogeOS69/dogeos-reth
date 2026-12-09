#!/usr/bin/env python3
"""Compare three built DogeOS nodes against the original Tsuki baseline corpus."""

import argparse
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import shutil
import signal
import sys
import tempfile

from local_node import (
    HarnessError, Node, RpcError, command_output, reserve_ports, sha256, wait_for,
)


BASELINE_WRAPPER = "304bef877139b24ce9713c84c67949913e090be0"
RETH_SOURCES = {
    "baseline": (
        "git+https://github.com/DogeOS69/reth.git?tag=tsuki-v0.14#005acc083ccad7c6d76b28e2da8cbe7593cc3a14",
    ),
    "a1": (
        "git+https://github.com/DogeOS69/reth.git?rev=a4fa1c2dc4a97264af1078b6f412f27db07cb53c#a4fa1c2dc4a97264af1078b6f412f27db07cb53c",
        "git+https://github.com/DogeOS69/reth.git?tag=tsuki-v0.14.4-reth-v2.8.1#490ae46caecc12850ef0fc5e8c2737a2025ddbad",
    ),
    "b": (
        "git+https://github.com/DogeOS69/reth.git?rev=a5c9d8806d2aba65b95154dcc3d512ec92bf1fe5#a5c9d8806d2aba65b95154dcc3d512ec92bf1fe5",
        "git+https://github.com/DogeOS69/reth.git?tag=tsuki-v0.14.4-reth-v2.11.0#0d49e1a7227e1ec938ed67cbfbe3656061693c54",
    ),
}
GENERATOR = "scripts/tsuki-witness-corpus"
SENDER = "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266"
RECIPIENT = "0x70997970c51812dc3a010c7d01b50e0d17dc79c8"
OVERHEAD_SLOT = "0x65"
NEW_OVERHEAD = 200_000_000
BLOCKS = range(1, 8)
ENGINE_METHODS = {
    "engine_forkchoiceUpdatedV1", "engine_getPayloadV1", "engine_newPayloadV1",
}
PAYLOAD_HEADER_FIELDS = {
    "blockHash": "hash",
    "blockNumber": "number",
    "feeRecipient": "miner",
    "prevRandao": "mixHash",
    **{key: key for key in (
        "parentHash", "stateRoot", "receiptsRoot", "logsBloom", "gasLimit", "gasUsed",
        "timestamp", "extraData", "baseFeePerGas",
    )},
}
CHECK_ERRORS = (HarnessError, OSError, http.client.HTTPException, ValueError, TypeError, KeyError)
MISSING = object()


def require(condition, message):
    if not condition:
        raise HarnessError(message)


def json_file(path):
    return json.loads(path.read_bytes())


def digest(data):
    return hashlib.sha256(data).hexdigest()


def git_show(repo, revision, path):
    return command_output(["git", "-C", str(repo), "show", f"{revision}:{path}"])


def witness_for_comparison(witness):
    # Keep the original RPC response in the report. Only these three fields have unordered items.
    return {
        key: sorted(value) if key in {"state", "codes", "keys"} else value
        for key, value in witness.items()
    }


def difference_paths(expected, actual, path=""):
    """Return JSON Pointer paths. Raw observations retain all values and missing fields."""
    if type(expected) is not type(actual):
        yield path
    elif isinstance(expected, dict):
        for key in sorted(expected.keys() | actual.keys()):
            segment = key.replace("~", "~0").replace("/", "~1")
            yield from difference_paths(
                expected.get(key, MISSING), actual.get(key, MISSING), f"{path}/{segment}"
            )
    elif isinstance(expected, list):
        for index in range(max(len(expected), len(actual))):
            left = expected[index] if index < len(expected) else MISSING
            right = actual[index] if index < len(actual) else MISSING
            yield from difference_paths(left, right, f"{path}/{index}")
    elif expected != actual:
        yield path


class Report:
    def __init__(self, output):
        self.output = output
        self.data = {
            "schemaVersion": 1, "status": "INCONCLUSIVE", "provenance": {},
            "nodes": {}, "checks": [], "errors": [],
        }

    def check(self, name, nodes, observe, *, validate=None, fixtures=None, compare=None):
        row = {"check": name, "observations": {}, "failures": [], "differences": [], "errors": {}}
        values = row["observations"]
        self.data["checks"].append(row)
        for node in nodes:
            try:
                observation = observe(node)
                values[node.name] = observation
                if validate is not None:
                    row["failures"].extend(
                        {"node": node.name, "reason": reason}
                        for reason in validate(observation)
                    )
            except CHECK_ERRORS as error:
                row["errors"][node.name] = (
                    error.details if isinstance(error, RpcError) else str(error)
                )

        if compare:
            references = dict(fixtures or {})
            if "baseline" in values:
                references["baseline"] = values["baseline"]
            for reference, expected in references.items():
                for node, actual in values.items():
                    if node == reference:
                        continue
                    paths = list(difference_paths(compare(expected), compare(actual)))
                    if paths:
                        row["differences"].append({
                            "reference": reference, "node": node, "paths": paths,
                        })
            if fixtures:
                row["fixtures"] = fixtures

        outcomes = sum(map(len, (row["failures"], row["differences"], row["errors"])))
        print(f"{name} {'OK' if outcomes == 0 else f'{outcomes} issue(s)'}", flush=True)
        return values

    def write(self, complete):
        rows = self.data["checks"]
        if any(row["failures"] or row["differences"] for row in rows):
            self.data["status"] = "FAIL"
        elif complete and not self.data["errors"] and not any(row["errors"] for row in rows):
            self.data["status"] = "PASS"
        self.data["completed"] = complete
        path = self.output / "comparison.json"
        with path.open("x") as destination:
            json.dump(self.data, destination, indent=2, sort_keys=True, allow_nan=False)
            destination.write("\n")
        print(f"{self.data['status']} {path}", flush=True)
        return {"PASS": 0, "FAIL": 1, "INCONCLUSIVE": 2}[self.data["status"]]


def node_inputs(label, spec, report):
    binary, repo = (Path(path).resolve(strict=True) for path in spec[:2])
    revision = spec[2]
    require(re.fullmatch(r"[0-9a-f]{40}", revision), f"{label} needs a full wrapper commit SHA")
    if label == "baseline":
        require(revision == BASELINE_WRAPPER, f"Baseline wrapper must be {BASELINE_WRAPPER}")
    actual_commit = command_output(["git", "-C", str(repo), "rev-parse", f"{revision}^{{commit}}"])
    require(actual_commit.decode().strip() == revision, f"{label} wrapper commit could not be verified")
    require(binary.is_file() and os.access(binary, os.X_OK), f"{label} binary is not executable")
    lock = git_show(repo, revision, "Cargo.lock")
    pins = sorted(set(re.findall(
        r'^source = "(git\+https://github\.com/DogeOS69/reth(?:\.git)?[^"]*)"$',
        lock.decode(), flags=re.MULTILINE | re.IGNORECASE,
    )))
    binary_hash = sha256(binary)
    identity = {
        "binary": str(binary), "binarySha256": binary_hash, "wrapperRepository": str(repo),
        "wrapperCommit": revision, "cargoLockSha256": digest(lock), "rethLockSources": pins,
    }
    report.data["provenance"]["binaries"][label] = identity
    require(
        len(pins) == 1 and pins[0] in RETH_SOURCES[label],
        f"{label} committed Cargo.lock has an unapproved Reth source: {pins}",
    )
    identity["rethCommit"] = pins[0].rsplit("#", 1)[-1]
    identity["expectedRethCommit"] = identity["rethCommit"]
    identity["binaryVersion"] = command_output([str(binary), "--version"]).decode().strip()
    compiled = re.search(r"(?m)^Commit SHA:\s*([0-9a-f]{40})$", identity["binaryVersion"])
    require(compiled and compiled[1] == identity["rethCommit"],
            f"{label} binary's embedded Reth commit does not match committed Cargo.lock")
    identity["binaryRethCommit"] = compiled[1]
    help_text = command_output([str(binary), "node", "--help"]).decode()
    flags = set(re.findall(r"(?m)^\s+(?:-\w,\s+)?(--[a-z][\w.-]+)", help_text))
    required = {
        "--addr", "--port", "--nat", "--disable-discovery", "--disable-tx-gossip",
        "--network.scroll-wire", "--http", "--http.addr", "--http.port", "--http.api", "--ipcdisable",
        "--authrpc.addr", "--authrpc.port", "--authrpc.jwtsecret", "--rpc.eth-proof-window",
        "--rpc.pending-block", "--engine.persistence-threshold", "--engine.memory-block-buffer-target",
        "--engine.always-process-payload-attributes-on-canonical-head",
        "--engine.allow-unwind-canonical-header", "--log.stdout.format",
        "--log.stdout.filter", "--log.file.max-files",
    }
    require(required <= flags, f"{label} binary lacks required flags: {sorted(required - flags)}")
    state_masking = "--engine.num-state-masking-blocks" in flags
    identity["engineSettings"] = {
        "persistenceThreshold": 0, "memoryBlockBufferTarget": 0, "unwindCanonicalHeader": True,
        "alwaysProcessPayloadAttributesOnCanonicalHead": True,
        **({"numStateMaskingBlocks": 0} if state_masking else {}),
    }
    require(sha256(binary) == binary_hash, f"{label} binary changed during preflight")
    return binary, repo, revision, state_masking


def verify_build_receipt(label, path, identity):
    path = path.resolve(strict=True)
    content = path.read_bytes()
    receipt = json.loads(content)
    require(receipt["schemaVersion"] == 1, f"{label} build receipt has an unsupported schema")
    for key in ("binarySha256", "wrapperCommit", "cargoLockSha256", "rethCommit"):
        require(receipt[key] == identity[key], f"{label} build receipt differs at {key}")
    log = (path.parent / receipt["buildLog"]).resolve(strict=True)
    log_hash = sha256(log)
    require(receipt["buildLogSha256"] == log_hash, f"{label} build log checksum differs")
    identity["buildReceipt"] = {"path": str(path), "sha256": digest(content)}
    identity["buildLog"] = {"path": str(log), "sha256": log_hash}


def load_corpus(directory, genesis_bytes, report):
    witnesses, payloads = {}, {}
    hashes = {}
    report.data["provenance"]["corpus"] = {"directory": str(directory), "sha256": hashes}
    manifest = directory / "SHA256SUMS"
    manifest_bytes = manifest.read_bytes()
    hashes["SHA256SUMS"] = digest(manifest_bytes)
    expected = {}
    for line in manifest_bytes.decode().splitlines():
        checksum, filename = line.split(maxsplit=1)
        filename = filename.removeprefix("*").removeprefix("./")
        require(filename not in expected, f"Duplicate corpus manifest entry {filename}")
        expected[filename] = checksum
    witness_names = {f"{number}.json" for number in BLOCKS}
    require(set(expected) == witness_names | {"provenance.json"}, "Unexpected corpus manifest entries")

    def read(filename):
        data = (directory / filename).read_bytes()
        hashes[filename] = digest(data)
        if filename in expected:
            require(hashes[filename] == expected[filename], f"Corpus checksum differs for {filename}")
        return json.loads(data)

    provenance = read("provenance.json")
    genesis = json.loads(genesis_bytes)
    config = genesis["config"]
    system = config["scroll"]["l1Config"]["l2SystemConfigAddress"].lower()
    require(
        provenance["dogeos_reth_commit"] == BASELINE_WRAPPER
        and provenance["generator"] == f"{GENERATOR}/generate.sh"
        and provenance["genesis"] == f"{GENERATOR}/genesis.json"
        and int(provenance["blocks"]) == 7
        and int(provenance["chain_id"]) == config["chainId"]
        and provenance["l2_system_config_address"].lower() == system
        and provenance["overhead_slot"] == int(OVERHEAD_SLOT, 16)
        and provenance["overhead_after_change"] == NEW_OVERHEAD
        and provenance["overhead_changed_in_block"] == 4,
        "Corpus provenance does not match the expected baseline and seven-block fixture",
    )
    for number in BLOCKS:
        witnesses[number] = read(f"{number}.json")
        payload = read(f"node/payloads/{number}.json")
        require(int(payload["blockNumber"], 16) == number, f"Invalid corpus block number {number}")
        require(
            int(payload["timestamp"], 16) == int(genesis["timestamp"], 16) + number,
            f"Unexpected corpus block timestamp at {number}",
        )
        if number > 1:
            require(payload["parentHash"] == payloads[number - 1]["blockHash"],
                    f"Broken corpus parent at {number}")
        payloads[number] = payload
    counts = [len(payloads[number]["transactions"]) for number in BLOCKS]
    require(counts == [3, 3, 1, 1, 1, 1, 0], f"Unexpected corpus transaction counts {counts}")
    require(payloads[3]["transactions"][0].startswith("0x7e"), "Block 3 lacks its L1 message")
    return genesis, payloads, witnesses


def keccak(cast, hex_data):
    result = command_output([cast, "keccak"], raw_input=hex_data.encode()).decode().strip()
    require(re.fullmatch(r"0x[0-9a-f]{64}", result), "cast keccak returned an invalid hash")
    return result


def wrong_fee_payload(cast, helper, payload):
    def header_hash(override):
        encoded = command_output([
            sys.executable, str(helper), json.dumps(payload), *override,
        ])
        return keccak(cast, encoded.decode().strip())

    require(header_hash([]) == payload["blockHash"], "Baseline header RLP did not reproduce block 7")
    bad_fee = hex(int(payload["baseFeePerGas"], 16) + 1)
    return {**payload, "baseFeePerGas": bad_fee, "blockHash": header_hash([bad_fee])}


def unchanged(value):
    return value


def expect(condition, message):
    return [] if condition else [message]


def forkchoice(node, head, final, attrs=None):
    return node.rpc("engine_forkchoiceUpdatedV1", {
        "headBlockHash": head, "safeBlockHash": final, "finalizedBlockHash": final,
    }, attrs, engine=True)


def attrs_for(payload):
    return {
        "payloadAttributes": {
            "timestamp": payload["timestamp"],
            "prevRandao": payload["prevRandao"],
            "suggestedFeeRecipient": payload["feeRecipient"],
        },
        "transactions": payload["transactions"], "noTxPool": True, "blockDataHint": {},
        "gasLimit": None,
    }


def run_mesh(nodes, ready, timeout):
    for index, left in enumerate(nodes):
        for right in nodes[index + 1:]:
            require(left.rpc("admin_addPeer", ready[right.name]["enode"]) is True,
                    f"{left.name} failed to request a connection to {right.name}")

    def poll(node):
        seen = node.rpc("admin_peers", timeout=2)
        ids = {ready[other.name]["id"] for other in nodes if other is not node}
        if {peer["id"] for peer in seen} != ids:
            return None
        if all(
            any(cap.startswith("eth/") for cap in peer["caps"])
            and peer["protocols"].get("eth", {}).get("version", 0) > 0
            and not any(cap.startswith("scroll") for cap in peer["caps"])
            and peer["network"]["localAddress"].startswith("127.0.0.1:")
            and peer["network"]["remoteAddress"].startswith("127.0.0.1:")
            for peer in seen
        ):
            return seen
        return None

    return lambda node: wait_for(f"{node.name} RLPx/eth handshakes", timeout, lambda: poll(node))


def snapshot(node, tag, genesis, system):
    block = node.rpc("eth_getBlockByNumber", tag, False)
    require(isinstance(block, dict), f"Missing canonical block at {tag}")
    hashes = block["transactions"]
    receipts = [node.rpc("eth_getTransactionReceipt", tx_hash) for tx_hash in hashes]
    addresses = sorted({address.lower() for address in genesis["alloc"]} | {block["miner"], system})
    accounts = {
        address: {
            "balance": node.rpc("eth_getBalance", address, tag),
            "nonce": node.rpc("eth_getTransactionCount", address, tag),
        }
        for address in addresses
    }
    slots = {
        (address.lower(), hex(int(slot, 16)))
        for address, account in genesis["alloc"].items()
        for slot in account.get("storage", {})
    }
    slots.add((system, OVERHEAD_SLOT))
    for address, slot in sorted(slots):
        accounts[address].setdefault("storage", {})[slot] = node.rpc(
            "eth_getStorageAt", address, slot, tag,
        )
    return {
        "block": block, "receipts": receipts, "accounts": accounts,
        "logs": node.rpc("eth_getLogs", {"blockHash": block["hash"]}),
        "systemConfigProof": node.rpc("eth_getProof", system, [OVERHEAD_SLOT], tag),
    }


def check_snapshot(value, payload, tx_hashes, system, number):
    block, receipts, logs = (value[key] for key in ("block", "receipts", "logs"))
    errors = []
    if payload is not None:
        for key, field in PAYLOAD_HEADER_FIELDS.items():
            errors.extend(expect(block.get(field, MISSING) == payload[key], f"Block differs at {field}"))
        errors.extend(expect(block["transactions"] == tx_hashes, "Unexpected transaction hashes or order"))
    errors.extend(expect(block["number"] == hex(number), f"Expected head at block {number}"))
    errors.extend(expect(len(receipts) == len(tx_hashes), "Wrong receipt count"))
    if any(receipt is None for receipt in receipts):
        errors.append("Missing transaction receipt")
    else:
        for tx_hash, receipt in zip(tx_hashes, receipts):
            errors.extend(expect(
                receipt.get("transactionHash") == tx_hash and receipt.get("blockHash") == block["hash"],
                f"Wrong receipt identity for {tx_hash}",
            ))
        errors.extend(expect(
            logs == [log for receipt in receipts for log in receipt["logs"]],
            "eth_getLogs differs from the ordered receipt logs",
        ))
    account = value["accounts"][system]
    overhead = account["storage"][OVERHEAD_SLOT]
    wanted = NEW_OVERHEAD if number >= 4 else 0
    errors.extend(expect(int(overhead, 16) == wanted, f"Wrong system overhead, expected {wanted}"))
    proof = value["systemConfigProof"]
    errors.extend(expect(
        bool(proof["accountProof"]) and len(proof["storageProof"]) == 1
        and int(proof["storageProof"][0]["key"], 16) == int(OVERHEAD_SLOT, 16)
        and int(proof["storageProof"][0]["value"], 16) == wanted
        and proof["balance"] == account["balance"] and proof["nonce"] == account["nonce"],
        "eth_getProof does not match the system account and overhead storage",
    ))
    return errors


class Testnet:
    def __init__(self, report, inputs, root, genesis_path, genesis, payloads, witnesses, bad, cast, timeout):
        self.report = report
        self.inputs = inputs
        self.root = root
        self.genesis_path = genesis_path
        self.genesis = genesis
        self.payloads = payloads
        self.witnesses = witnesses
        self.bad = bad
        self.timeout = timeout
        self.system = genesis["config"]["scroll"]["l1Config"]["l2SystemConfigAddress"].lower()
        self.tx_hashes = {
            number: [keccak(cast, raw) for raw in payload["transactions"]]
            for number, payload in payloads.items()
        }
        self.tx_hashes[0] = []
        self.final = payloads[1]["parentHash"]

    def collect(self, name, nodes, observe, *, compare=unchanged, validate=None, fixtures=None,
                required=False):
        results = self.report.check(
            name, nodes, observe, compare=compare, validate=validate, fixtures=fixtures,
        )
        if required:
            row = self.report.data["checks"][-1]
            require(not row["errors"] and not row["failures"], f"Cannot continue after {name}")
        return results

    def start(self, nodes, label):
        self.collect(
            f"{label}/launch", nodes, lambda node: node.start(label), compare=None, required=True,
        )
        ready = self.collect(
            f"{label}/ready", nodes, lambda node: node.ready(self.timeout), compare=None, required=True,
            validate=lambda value: (
                expect(int(value["chainId"], 16) == self.genesis["config"]["chainId"], "Wrong chain ID")
                + expect(ENGINE_METHODS <= set(value["engineCapabilities"]), "Missing Engine V1 methods")
            ),
        )
        require(len({node["id"] for node in ready.values()}) == len(nodes), "Duplicate node identities")
        self.collect(f"{label}/peers", nodes, run_mesh(nodes, ready, self.timeout), compare=None)

    def stop(self, nodes, label, *, required=False):
        running = [node for node in nodes if node.process is not None]
        if running:
            self.collect(
                f"{label}/stop", running, lambda node: node.stop(), compare=None, required=required,
                validate=lambda result: expect(
                    result == {"returnCode": 0, "forcedKill": False}, "Node did not shut down cleanly",
                ),
            )

    def exercise(self, name, scenario):
        with reserve_ports(3 * len(self.inputs)) as ports:
            nodes = []
            for index, (label, (binary, _, _, masking)) in enumerate(self.inputs.items()):
                node = Node(
                    label, binary, self.root / f"{name}-{label}", self.report.output,
                    ports[index * 3 : index * 3 + 3], self.genesis_path, masking,
                )
                self.report.data["nodes"][f"{name}/{label}"] = {
                    "httpPort": node.rpc_port, "enginePort": node.auth_port, "p2pPort": node.p2p_port,
                    "sessions": node.sessions,
                }
                nodes.append(node)
        try:
            scenario(nodes)
        except CHECK_ERRORS as error:
            self.report.data["errors"].append({"scenario": name, "reason": str(error)})
            return False
        finally:
            self.stop(nodes, name)
        return True

    def build(self, nodes, number, stage):
        payload = self.payloads[number]
        attrs = attrs_for(payload)

        def build_head(node):
            return forkchoice(node, payload["parentHash"], self.final, attrs)

        rows = self.collect(
            f"{stage}/{number}/build-forkchoice", nodes, build_head,
            compare=lambda result: result["payloadStatus"],
            validate=lambda result: expect(
                result["payloadStatus"]["status"] == "VALID" and result["payloadId"] is not None,
                "Engine did not start building a payload",
            ),
        )
        building = [node for node in nodes if rows.get(node.name, {}).get("payloadId") is not None]
        if building:
            self.collect(
                f"{stage}/{number}/built-payload", building,
                lambda node: node.rpc("engine_getPayloadV1", rows[node.name]["payloadId"], engine=True),
                fixtures={"corpus": payload},
            )

    def import_payload(self, nodes, number, stage):
        self.collect(
            f"{stage}/{number}/new-payload", nodes,
            lambda node: node.rpc("engine_newPayloadV1", self.payloads[number], engine=True),
            validate=lambda result: expect(result["status"] == "VALID", "Corpus payload rejected"),
            required=True,
        )

    def select(self, nodes, number, stage):
        self.collect(
            f"{stage}/{number}/forkchoice", nodes,
            lambda node: forkchoice(node, self.payloads[number]["blockHash"], self.final),
            validate=lambda result: expect(
                result["payloadStatus"]["status"] == "VALID", "Forkchoice did not return VALID",
            ),
            required=True,
        )

    def sample(self, nodes, number, stage, *, tag=None, fixtures=None, required=False):
        return self.collect(
            f"{stage}/{number}/canonical-state", nodes,
            lambda node: snapshot(node, tag or hex(number), self.genesis, self.system),
            fixtures=fixtures, required=required,
            validate=lambda value: check_snapshot(
                value, self.payloads.get(number), self.tx_hashes[number], self.system, number,
            ),
        )

    def witness(self, nodes, number, stage):
        def observe(node):
            witness = node.rpc("debug_executionWitness", hex(number))
            proof = node.rpc("eth_getProof", self.system, [OVERHEAD_SLOT], hex(number - 1))
            return {"witness": witness, "parentProof": proof}

        def validate(result):
            witness = result["witness"]
            proof = result["parentProof"]
            proof_nodes = proof["accountProof"] + proof["storageProof"][0]["proof"]
            # Hex case is irrelevant to proof coverage. RPC parity below compares bytes as reported.
            state = {item.lower() for item in witness["state"]}
            return expect(
                all(item.lower() in state for item in proof_nodes),
                "Witness is missing the parent system-config proof path",
            )

        def compare(result):
            return {
                **result, "witness": witness_for_comparison(result["witness"]),
            }

        proof_and_witness = self.collect(f"{stage}/{number}/witness", nodes, observe,
                                         compare=compare, validate=validate)
        # The generator stores witnesses only. Compare those independently of the live proof.
        self.collect(
            f"{stage}/{number}/corpus-witness",
            [node for node in nodes if node.name in proof_and_witness],
            lambda node: proof_and_witness[node.name]["witness"],
            fixtures={"corpus": self.witnesses[number]}, compare=witness_for_comparison,
        )

    def bad_fee(self, nodes, stage):
        self.collect(
            f"{stage}/7/wrong-fee", nodes,
            lambda node: node.rpc("engine_newPayloadV1", self.bad, engine=True),
            validate=lambda result: expect(
                result["status"] == "INVALID"
                and "invalid base fee" in (result.get("validationError") or "").lower(),
                "Rehashed wrong-fee payload was not rejected for its base fee",
            ),
        )

    def pool(self, nodes):
        raw = self.payloads[1]["transactions"][0]
        wanted = self.tx_hashes[1][0]

        def observe(node):
            return {"acceptedHash": node.rpc("eth_sendRawTransaction", raw),
                    "transaction": node.rpc("eth_getTransactionByHash", wanted)}

        self.collect(
            "canonical/txpool", nodes, observe,
            validate=lambda result: expect(
                result["acceptedHash"] == wanted and result["transaction"] is not None
                and result["transaction"]["hash"] == wanted
                and result["transaction"].get("blockHash") is None,
                "Signed corpus transaction was not accepted and visible in the local pool",
            ),
        )

    def pending_and_simulate(self, nodes):
        parent_timestamp = self.payloads[7]["timestamp"]
        self.collect(
            "canonical/pending", nodes, lambda node: node.rpc("eth_getBlockByNumber", "pending", False),
            validate=lambda value: expect(
                isinstance(value, dict) and value["number"] == "0x8"
                and value["parentHash"] == self.payloads[7]["blockHash"]
                and value["timestamp"] == parent_timestamp,
                "Pending RPC did not build a successor with the fixture parent's hash and timestamp",
            ),
        )

        def validate_simulation(value):
            if len(value) != 1 or len(value[0]["calls"]) != 1:
                return ["Expected one simulated block with one call"]
            block = value[0]
            return expect(
                block["calls"][0]["status"] == "0x1", "The simulated call did not succeed",
            ) + expect(
                block["timestamp"] == parent_timestamp,
                f"Expected legacy simulation timestamp {parent_timestamp}, got {block['timestamp']}",
            )

        self.collect(
            "canonical/simulate", nodes,
            lambda node: node.rpc("eth_simulateV1", {
                "blockStateCalls": [{"calls": [{"from": SENDER, "to": RECIPIENT, "value": "0x1"}]}],
                "validation": False,
            }, "latest"),
            validate=validate_simulation,
        )

    def persistence(self, nodes, number, stage, offsets):
        self.collect(
            f"{stage}/{number}/persisted", nodes,
            lambda node: node.wait_persisted(
                offsets[node.name], number, self.payloads[number]["blockHash"], self.timeout,
            ),
            compare=None, required=True,
        )

    def rewind_state(self, nodes, stage, block4):
        before = {"beforeRewind": block4} if block4 is not None else None
        self.sample(nodes, 4, stage, tag="latest", fixtures=before, required=True)
        self.collect(
            f"{stage}/removed-canonical-data", nodes,
            lambda node: {
                "heights": [node.rpc("eth_getBlockByNumber", hex(n), False) for n in range(5, 8)],
                "receipts": [
                    node.rpc("eth_getTransactionReceipt", tx_hash)
                    for n in range(5, 8) for tx_hash in self.tx_hashes[n]
                ],
            },
            validate=lambda value: expect(
                all(item is None for entries in value.values() for item in entries),
                "An unwound canonical height or receipt is still visible",
            ),
        )

    def canonical(self, nodes):
        self.start(nodes, "canonical")
        self.collect(
            "canonical/genesis-hash", nodes, lambda node: node.rpc("eth_getBlockByNumber", "0x0", False),
            validate=lambda block: expect(block["hash"] == self.final, "Genesis does not match corpus parent"),
            required=True,
        )
        self.sample(nodes, 0, "canonical", tag="latest")
        self.pool(nodes)
        initial = {}
        for number in BLOCKS:
            self.build(nodes, number, "canonical")
            if number == 7:
                self.bad_fee(nodes, "canonical")
            self.import_payload(nodes, number, "canonical")
            self.select(nodes, number, "canonical")
            initial[number] = self.sample(nodes, number, "canonical")
            self.witness(nodes, number, "canonical")
        self.pending_and_simulate(nodes)
        self.persistence(nodes, 7, "canonical", {node.name: 0 for node in nodes})
        offsets = {node.name: node.log.stat().st_size for node in nodes}
        self.select(nodes, 4, "rewind")
        self.persistence(nodes, 4, "rewind", offsets)
        self.rewind_state(nodes, "rewind", initial[4].get("baseline"))
        self.stop(nodes, "rewind", required=True)

        self.start(nodes, "restart-at-4")
        self.rewind_state(nodes, "restart-at-4", initial[4].get("baseline"))
        for number in range(5, 8):
            self.build(nodes, number, "replay")
            self.import_payload(nodes, number, "replay")
            self.select(nodes, number, "replay")
            before = {"beforeRewind": initial[number]["baseline"]} if "baseline" in initial[number] else None
            self.sample(nodes, number, "replay", tag="latest", fixtures=before)
            self.witness(nodes, number, "replay")
        self.persistence(nodes, 7, "replay", {node.name: 0 for node in nodes})
        self.stop(nodes, "replay", required=True)

        self.start(nodes, "restart-at-7")
        before = {"beforeRewind": initial[7]["baseline"]} if "baseline" in initial[7] else None
        self.sample(nodes, 7, "restart-at-7", tag="latest", fixtures=before, required=True)
        self.witness(nodes, 7, "restart-at-7")

    def noncanonical(self, nodes):
        self.start(nodes, "noncanonical")
        for number in BLOCKS:
            if number == 7:
                self.bad_fee(nodes, "noncanonical")
            self.import_payload(nodes, number, "noncanonical")
            self.collect(
                f"noncanonical/{number}/head", nodes, lambda node: node.rpc("eth_blockNumber"),
                validate=lambda value: expect(value == "0x0", "Imported payload became canonical early"),
                required=True,
            )
        self.select(nodes, 7, "noncanonical")
        self.sample(nodes, 7, "noncanonical", tag="latest", required=True)
        for number in BLOCKS:
            self.witness(nodes, number, "noncanonical")


def preflight(args, report, root):
    provenance = report.data["provenance"]
    provenance["binaries"] = {}
    provenance["harnessSha256"] = {
        name: sha256(Path(__file__).with_name(name)) for name in ("run.py", "local_node.py")
    }
    inputs = {}
    for name in RETH_SOURCES:
        inputs[name] = node_inputs(name, getattr(args, name), report)
        identity = provenance["binaries"][name]
        verify_build_receipt(name, args.build_receipts / f"{name}.json", identity)
    cast = shutil.which("cast")
    require(cast, "Foundry cast is required for Keccak-256")
    provenance["cast"] = {"path": cast, "version": command_output([cast, "--version"]).decode().strip()}
    _, repo, revision, _ = inputs["baseline"]
    genesis_input = args.genesis.resolve(strict=True)
    genesis_bytes = genesis_input.read_bytes()
    provenance["genesis"] = {"path": str(genesis_input), "sha256": digest(genesis_bytes)}
    require(genesis_bytes == git_show(repo, revision, f"{GENERATOR}/genesis.json"),
            "Explicit genesis differs from the baseline generator's committed genesis")
    genesis_path = root / "genesis.json"
    genesis_path.write_bytes(genesis_bytes)
    helper = root / "header_rlp.py"
    helper_bytes = git_show(repo, revision, f"{GENERATOR}/header_rlp.py")
    provenance["baselineHeaderRlpSha256"] = digest(helper_bytes)
    helper.write_bytes(helper_bytes)
    genesis, payloads, witnesses = load_corpus(args.corpus.resolve(strict=True), genesis_bytes, report)
    bad = wrong_fee_payload(cast, helper, payloads[7])
    provenance["wrongFeeProbe"] = {
        "blockNumber": bad["blockNumber"], "blockHash": bad["blockHash"], "baseFeePerGas": bad["baseFeePerGas"],
    }
    return Testnet(report, inputs, root, genesis_path, genesis, payloads, witnesses, bad, cast, args.timeout)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in RETH_SOURCES:
        parser.add_argument(
            f"--{name}", nargs=3, required=True, metavar=("BINARY", "WRAPPER_REPO", "WRAPPER_SHA"),
        )
    parser.add_argument("--genesis", type=Path, required=True)
    parser.add_argument("--corpus", type=Path, required=True)
    parser.add_argument("--build-receipts", type=Path, required=True,
                        help="Directory containing baseline.json, a1.json and b.json")
    parser.add_argument("--out", type=Path, required=True, help="New directory for logs and comparison JSON")
    parser.add_argument("--timeout", type=float, default=60, help="Seconds per readiness/persistence check")
    args = parser.parse_args()
    if not 1 <= args.timeout <= 600:
        parser.error("--timeout must be between 1 and 600 seconds")
    # Leave an existing path entirely alone. The temporary data and keys are owned by this run.
    output = args.out.absolute()
    try:
        output.mkdir(mode=0o700)
    except OSError as error:
        parser.exit(2, f"Could not allocate output directory: {error}\n")
    report = Report(output)
    complete = False

    def interrupt(_number, _frame):
        raise KeyboardInterrupt

    signal.signal(signal.SIGTERM, interrupt)
    try:
        with tempfile.TemporaryDirectory(prefix="upgrade-data-", dir=output) as root:
            testnet = preflight(args, report, Path(root))
            canonical = testnet.exercise("canonical", testnet.canonical)
            noncanonical = testnet.exercise("noncanonical", testnet.noncanonical)
            for name, (binary, _, _, _) in testnet.inputs.items():
                expected = report.data["provenance"]["binaries"][name]["binarySha256"]
                require(sha256(binary) == expected, f"{name} binary changed during the run")
            complete = canonical and noncanonical
    except (KeyboardInterrupt, *CHECK_ERRORS) as error:
        report.data["errors"].append({"reason": str(error) or "Interrupted"})
    return report.write(complete)


if __name__ == "__main__":
    raise SystemExit(main())
