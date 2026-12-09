"""Loopback-only process, JSON-RPC and persistence helpers."""

import base64
from contextlib import ExitStack, contextmanager
import hashlib
import hmac
import http.client
import json
import os
from pathlib import Path
import re
import secrets
import socket
import subprocess
import time
from urllib.parse import urlsplit


LOOPBACK = "127.0.0.1"
RPC_TIMEOUT = 15


class HarnessError(Exception):
    """The harness could not perform a check."""


class RpcError(HarnessError):
    def __init__(self, method, error):
        super().__init__(f"{method} returned an RPC error")
        self.details = {"method": method, "rpcError": error}


@contextmanager
def reserve_ports(count):
    # Hold distinct TCP ports through allocation. The child must bind its own sockets after
    # release. Startup checks the process, chain ID and the node's announced listening port.
    with ExitStack() as stack:
        reservations = []
        for _ in range(count):
            listener = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_STREAM))
            listener.bind((LOOPBACK, 0))
            reservations.append(listener)
        yield [listener.getsockname()[1] for listener in reservations]


def jwt_token(secret):
    def encode(data):
        return base64.urlsafe_b64encode(data).rstrip(b"=")

    header = encode(b'{"alg":"HS256","typ":"JWT"}')
    claims = encode(json.dumps({"iat": int(time.time())}).encode())
    message = header + b"." + claims
    signature = encode(hmac.digest(secret, message, "sha256"))
    return (message + b"." + signature).decode()


def command_output(argv, timeout=RPC_TIMEOUT, *, raw_input=None):
    try:
        result = subprocess.run(argv, input=raw_input, capture_output=True, timeout=timeout)
    except subprocess.TimeoutExpired as error:
        raise HarnessError(f"{Path(argv[0]).name} timed out after {timeout}s") from error
    if result.returncode:
        detail = result.stderr.decode(errors="replace").strip()
        raise HarnessError(f"{Path(argv[0]).name} exited {result.returncode}: {detail}")
    return result.stdout


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def wait_for(description, timeout, poll):
    deadline = time.monotonic() + timeout
    last_error = None
    while time.monotonic() < deadline:
        try:
            result = poll()
        except (OSError, http.client.HTTPException) as error:
            last_error = str(error)
        else:
            if result is not None:
                return result
        time.sleep(0.2)
    reason = f" ({last_error})" if last_error else ""
    raise HarnessError(f"Timed out waiting for {description}{reason}")


def local_enode(enode, port):
    endpoint = urlsplit(enode)
    if (
        endpoint.scheme != "enode"
        or endpoint.hostname != LOOPBACK
        or endpoint.port != port
        or not re.fullmatch(r"[0-9a-fA-F]{128}", endpoint.username or "")
    ):
        raise HarnessError(f"Unexpected enode endpoint for loopback port {port}")
    return enode


def persistence_entry(log_path, offset, number, block_hash):
    """Read a completed persistence result from the engine tree's JSON stdout."""
    with log_path.open("rb") as log:
        log.seek(offset)
        for line in log:
            try:
                entry = json.loads(line)
            except (UnicodeError, ValueError):
                continue
            if not isinstance(entry, dict) or entry.get("target") != "engine::tree":
                continue
            fields = entry.get("fields", {})
            if fields.get("message") != "Finished persisting, calling finish":
                continue
            if (
                fields.get("last_persisted_block_number") in (number, str(number))
                and fields.get("last_persisted_block_hash") == block_hash
            ):
                return entry
            # Both split frontiers must be committed on versions with state masking.
            if all(
                isinstance(fields.get(key), str)
                and re.search(rf"\bnumber:\s*{number}\b", fields[key])
                and re.search(rf"\b{re.escape(block_hash)}\b", fields[key])
                for key in ("last_block", "last_state_trie_block")
            ):
                return entry
    return None


class Node:
    def __init__(self, name, binary, root, output, ports, genesis, state_masking):
        self.name = name
        self.root = root
        self.output = output
        self.rpc_port, self.auth_port, self.p2p_port = ports
        self.secret = secrets.token_bytes(32)
        self.process = None
        self.log = None
        self.sessions = []
        self.next_rpc_id = 0
        root.mkdir(mode=0o700)
        jwt_path = root / "jwt.hex"
        with open(jwt_path, "x", opener=_private_file) as jwt:
            jwt.write(self.secret.hex())
        self.argv = [
            str(binary), "node", "--chain", str(genesis), "--datadir", str(root / "data"),
            "--http", "--http.addr", LOOPBACK, "--http.port", str(self.rpc_port),
            "--http.api", "eth,debug,net,web3,admin", "--ipcdisable",
            "--authrpc.addr", LOOPBACK, "--authrpc.port", str(self.auth_port),
            "--authrpc.jwtsecret", str(jwt_path), "--disable-discovery", "--addr", LOOPBACK,
            "--port", str(self.p2p_port), "--nat", "none", "--network.scroll-wire=false",
            "--disable-tx-gossip", "--rpc.eth-proof-window", "1024", "--rpc.pending-block", "full",
            "--engine.always-process-payload-attributes-on-canonical-head",
            "--engine.allow-unwind-canonical-header",
            "--engine.persistence-threshold", "0", "--engine.memory-block-buffer-target", "0",
            "--log.stdout.format", "json", "--log.stdout.filter", "info,engine::tree=debug",
            "--log.file.max-files", "0",
        ]
        if state_masking:
            self.argv.extend(["--engine.num-state-masking-blocks", "0"])

    def assert_alive(self):
        if self.process is None or self.process.poll() is not None:
            code = self.process.returncode if self.process else None
            raise HarnessError(f"{self.name} exited ({code}); see {self.log}")

    def start(self, label):
        if self.process is not None:
            raise HarnessError(f"{self.name} is already started")
        self.log = self.output / f"{self.name}-{label}.log"
        with self.log.open("xb") as log:
            self.process = subprocess.Popen(
                self.argv,
                stdin=subprocess.DEVNULL,
                stdout=log,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )
        self.sessions.append({"log": self.log.name})

    def stop(self):
        if self.process is None:
            return None
        process = self.process
        forced = False
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=15)
            except subprocess.TimeoutExpired:
                forced = True
                process.kill()
                process.wait(timeout=5)
        self.process = None
        result = {"returnCode": process.returncode, "forcedKill": forced}
        self.sessions[-1]["exit"] = result
        return result

    def rpc(self, method, *params, engine=False, timeout=RPC_TIMEOUT):
        self.assert_alive()
        self.next_rpc_id += 1
        call_id = self.next_rpc_id
        headers = {"Content-Type": "application/json"}
        if engine:
            headers["Authorization"] = "Bearer " + jwt_token(self.secret)
        port = self.auth_port if engine else self.rpc_port
        conn = http.client.HTTPConnection(LOOPBACK, port, timeout=timeout)
        try:
            conn.request(
                "POST", "/", json.dumps({
                    "jsonrpc": "2.0", "id": call_id, "method": method, "params": params
                }), headers,
            )
            response = conn.getresponse()
            payload = response.read()
            if response.status != 200:
                raise HarnessError(f"{method} returned HTTP {response.status}")
        finally:
            conn.close()
        result = json.loads(payload)
        if result.get("id") != call_id:
            raise HarnessError(f"{method} returned an unexpected JSON-RPC response ID")
        if "error" in result:
            raise RpcError(method, result["error"])
        return result["result"]

    def ready(self, timeout):
        def poll():
            chain_id = self.rpc("eth_chainId", timeout=2)
            node_info = self.rpc("admin_nodeInfo", timeout=2)
            return {
                "chainId": chain_id,
                "id": node_info["id"],
                "enode": local_enode(node_info["enode"], self.p2p_port),
                "client": self.rpc("web3_clientVersion", timeout=2),
                "engineCapabilities": self.rpc("engine_exchangeCapabilities", [], engine=True, timeout=2),
            }

        return wait_for(f"{self.name} RPC and Engine API readiness", timeout, poll)

    def wait_persisted(self, offset, number, block_hash, timeout):
        def poll():
            self.assert_alive()
            return persistence_entry(self.log, offset, number, block_hash)

        return wait_for(f"{self.name} persistence of block {number} {block_hash}", timeout, poll)


def _private_file(path, flags):
    return os.open(path, flags, 0o600)
