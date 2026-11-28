"""Exercise the shipped Linux service in a disposable, offline Docker guest."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import shlex
import subprocess
import uuid

ROOT = Path(__file__).resolve().parents[1]
CLIENT_SOURCE = ROOT / "crates/client/src"
DEPLOY_SCRIPT = ((CLIENT_SOURCE / "ssh/sync_path.sh").read_text()
                 + (CLIENT_SOURCE / "servers/deploy.sh").read_text())
DEFAULT_ARTIFACT = ROOT / "target/x86_64-unknown-linux-musl/release/remote-codex-server"
DEFAULT_IMAGES = ("ubuntu:24.04", "almalinux:9")
MOUNT = "/fixture-service"
PROTOCOL = 4


def require(actual, expected, description):
    if actual != expected:
        raise RuntimeError(f"{description}: expected {expected!r}, got {actual!r}")


def command(args, data=None):
    result = subprocess.run(args, input=data, capture_output=True, text=True, timeout=35)
    if result.returncode:
        raise RuntimeError(f"{shlex.join(args)} exited {result.returncode}\n{result.stdout}{result.stderr}")
    return result.stdout.strip()


@contextmanager
def disposable_guest(docker, image, binary):
    endpoint = json.loads(command([*docker, "context", "inspect"]))[0]["Endpoints"]["docker"]["Host"]
    if not endpoint.startswith("unix://"):
        raise RuntimeError("Use a local Docker context for the disposable Linux guest.")
    image_id = command([*docker, "image", "inspect", "--format", "{{.Id}}", image])
    print(f"Image {image} ({image_id})", flush=True)
    container = command([
        *docker, "run", "--detach", "--rm", "--init", "--network", "none",
        "--read-only", "--tmpfs", "/tmp:rw,exec,nosuid,nodev,mode=1777",
        "--user", "65534:65534", "--cap-drop", "ALL",
        "--security-opt", "no-new-privileges",
        "--label", "dev.remotecodex.fixture=linux-service-vm",
        "--mount", f"type=bind,src={binary},dst={MOUNT},readonly",
        "--entrypoint", "/bin/sh", image_id, "-c", "exec sleep 300",
    ])
    try:
        yield [*docker, "exec", "-i", container]
    finally:
        command([*docker, "stop", "--time", "2", container])


def deploy(guest, root, digest, replacement=False):
    incoming = f"{root}/.service-{uuid.uuid4().hex}"
    script = "\n".join([
        "set -eu",
        f"RC_ROOT={shlex.quote(root)}",
        f"RC_INCOMING={shlex.quote(incoming)}",
        f"RC_HASH={shlex.quote(digest)}",
        'umask 077; mkdir -p "$RC_ROOT"; cp /fixture-service "$RC_INCOMING"',
        *(["printf '\\000' >> \"$RC_INCOMING\""] if replacement else []),
        DEPLOY_SCRIPT,
    ])
    require(command([*guest, "sh", "-s"], script), "REMOTE_CODEX_SERVICE_INSTALLED_V1", "package deployment")
    return f"{root}/runtimes/service/{digest}/remote-codex-server"


class Service:
    def __init__(self, guest, state, binary, identity=None):
        self.guest = guest
        self.state = state
        self.binary = binary
        self.identity = identity

    def start(self):
        result = json.loads(command([*self.guest, self.binary, "--state", self.state, "ensure", "--json"]))
        require(result, {"status": "ready"}, "service startup")

    def call(self, method, params=None, fault=None):
        request = {"method": method}
        if params is not None:
            request["params"] = params
        call = {
            "protocol": PROTOCOL,
            "id": str(uuid.uuid4()),
            "profile": "vm-fixture",
            "expected_identity": self.identity,
            "request": request,
        }
        response = json.loads(command(
            [*self.guest, self.binary, "--state", self.state, "relay"], json.dumps(call) + "\n",
        ))
        if fault:
            require(response["type"], "error", f"{method} response")
            require(response["data"]["code"], fault, f"{method} error")
        else:
            require(response["type"], "result", f"{method} response: {response.get('data')}")
        return response["data"]

    def file(self, workspace, action, *, fault=None, **fields):
        return self.call("workspace_files", {"workspace": workspace, "operation": {"action": action, **fields}}, fault)


def exercise(guest, digest, replacement_digest):
    print(command([*guest, "uname", "-sm"]), flush=True)
    release = command([*guest, "cat", "/etc/os-release"]).splitlines()
    print(next(line for line in release if line.startswith("PRETTY_NAME=")).split("=", 1)[1].strip('"'), flush=True)
    print(f"Artifact SHA-256 {digest}", flush=True)
    version_line = command([*guest, MOUNT, "--version"])
    print(version_line, flush=True)
    version = version_line.removeprefix("remote-codex-server ")
    root = "/tmp/raw-service-test"
    workspace = "/tmp/raw-workspace-test"
    state = f"{root}/execution-v3"
    command([*guest, "sh", "-c", 'umask 077; mkdir "$1"; printf original > "$1/note.txt"', "fixture", workspace])

    with ThreadPoolExecutor(max_workers=2) as pool:
        first_deploy = pool.submit(deploy, guest, root, digest)
        second_deploy = pool.submit(deploy, guest, root, digest)
        binary = first_deploy.result()
        require(second_deploy.result(), binary, "concurrent package deployment")
    require(deploy(guest, root, digest), binary, "cached package deployment")
    service = Service(guest, state, binary)
    service.start()
    first = service.call("hello")
    service.identity = first["identity"]
    require(first["version"], version, "packaged service version")
    require(first["protocol"], PROTOCOL, "negotiated protocol")
    require(first["build_id"], digest, "running binary digest")
    require("workspace-files-v1" in first["capabilities"], True, "workspace file capability")
    service.start()
    require(service.call("hello")["service_instance"], first["service_instance"], "same-build startup is idempotent")
    print("PASS concurrent and cached package deployment, handshake and same-build startup", flush=True)

    require(service.call("workspace", {"path": workspace})["path"], workspace, "workspace path")
    original = service.file(workspace, "read", path="note.txt", offset=0, revision=None)
    require(bytes(original["bytes"]), b"original", "fixture contents")
    staged = service.file(workspace, "begin_write", path="note.txt", revision=original["revision"], length=5)
    token = staged["token"]
    service.file(workspace, "write_chunk", token=token, offset=0, bytes=list(b"draft"))
    command([*guest, "sh", "-c", 'printf external > "$1/note.txt"', "fixture", workspace])
    service.file(workspace, "commit_write", token=token, fault="FILE_CONFLICT")
    saved = service.file(workspace, "read", path="note.txt", offset=0, revision=None)
    require(bytes(saved["bytes"]), b"external", "concurrent write survives stale revision")
    staged = service.file(workspace, "begin_write", path="note.txt", revision=saved["revision"], length=5)
    token = staged["token"]
    service.file(workspace, "write_chunk", token=token, offset=0, bytes=list(b"saved"))
    committed = service.file(workspace, "commit_write", token=token)
    require(committed["revision"] != saved["revision"], True, "successful commit advances revision")
    service.file(workspace, "read", path="../outside", offset=0, revision=None, fault="INVALID_FILE_PATH")
    print("PASS separate relay connections, stale-write rejection, commit and workspace boundary", flush=True)

    replacement = deploy(guest, root, replacement_digest, replacement=True)
    upgraded = Service(guest, state, replacement, service.identity)
    busy = json.loads(command([
        *guest, "sh", "-c",
        'umask 077; exec 9>>"$1/transfer.lock"; flock -x 9; "$2" --state "$1" ensure --json',
        "fixture", state, replacement,
    ]))
    require(busy, {"status": "waiting", "details": {"channels": 0, "jobs": 0, "transfers": 1}}, "active transfer blocks replacement")
    require(service.call("hello")["service_instance"], first["service_instance"], "busy service stays online")
    upgraded.start()
    second = upgraded.call("hello")
    require(second["identity"], first["identity"], "installation identity survives replacement")
    require(second["service_instance"] != first["service_instance"], True, "supervisor instance was replaced")
    require(second["build_id"], replacement_digest, "replacement binary is running")
    restored = upgraded.file(workspace, "read", path="note.txt", offset=0, revision=committed["revision"])
    require(bytes(restored["bytes"]), b"saved", "file and revision survive service replacement")
    print("PASS active transfer deferral, changed-build replacement and persisted installation identity", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--docker-context", default="default", help="local Unix-socket Docker context (default: default)")
    parser.add_argument("--image", help="test a single cached Linux image (default: ubuntu:24.04 and almalinux:9)")
    parser.add_argument("artifact", type=Path, nargs="?", default=DEFAULT_ARTIFACT, help="packaged remote-codex-server binary")
    args = parser.parse_args()
    artifact = args.artifact.resolve(strict=True)
    contents = artifact.read_bytes()
    if contents[:4] != b"\x7fELF" or contents[4:6] != b"\x02\x01" or contents[18:20] != b"\x3e\x00":
        parser.error("artifact must be the Linux x86-64 ELF service binary")
    digest = hashlib.sha256(contents).hexdigest()
    # An ELF trailer changes the build digest while keeping the executable behavior deterministic.
    replacement = hashlib.sha256(contents + b"\0").hexdigest()
    docker = ["docker", "--context", args.docker_context]
    for image in (args.image,) if args.image else DEFAULT_IMAGES:
        with disposable_guest(docker, image, artifact) as guest:
            exercise(guest, digest, replacement)


if __name__ == "__main__":
    main()
