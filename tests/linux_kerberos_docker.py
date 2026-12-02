"""Verify terminal SSH aliases and RAW reconnects against an offline Docker KDC.

The already cached Linux/amd64 image must contain Kerberos client/KDC tools and
OpenSSH client/server. Python 3 and the official Codex CLI must be in PATH; pass
``--codex`` to mount a local Codex runtime read-only when the image lacks one.
No image is pulled or modified. Supplied binaries are mounted read-only; the
disposable guest has no network and maps no host ports.

Example: ``python3 tests/linux_kerberos_docker.py --image LOCAL_IMAGE --codex /path/to/codex /path/to/remote-codex``.
"""

import argparse
import hashlib
import json
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import uuid

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_ARTIFACT = ROOT / "target/x86_64-unknown-linux-musl/release/remote-codex"
MOUNT = "/fixture-cli"


def command(args, *, timeout=20, env=None):
    result = subprocess.run(args, capture_output=True, text=True, timeout=timeout, env=env)
    if result.returncode:
        raise RuntimeError(
            f"{shlex.join(args)} exited {result.returncode}\n"
            f"{result.stdout}{result.stderr}"
        )
    return result.stdout.strip()


def validate_x64_elf(parser, artifact, description):
    contents = artifact.read_bytes()
    if (
        contents[:4] != b"\x7fELF"
        or contents[4:6] != b"\x02\x01"
        or contents[18:20] != b"\x3e\x00"
    ):
        parser.error(f"{description} must be a Linux x86-64 ELF binary")
    return hashlib.sha256(contents).hexdigest()


def development_client_environment(node):
    source = {
        "HOME": "/home/rawaccept",
        "PATH": "/usr/local/bin:/usr/bin:/bin",
        "REMOTE_CODEX_DEV_PROFILE_DIR": "/tmp/dev-profile",
        "REMOTE_CODEX_SSH_HOME": "/tmp/dev-profile",
        "KRB5_CONFIG": "/tmp/krb5.conf",
        "KRB5CCNAME": "FILE:/tmp/raw-dev.ccache",
        "VITE_SYNTHETIC_FRONTEND_KEY": "removed-by-helper",
        "OPENAI_API_KEY": "removed-by-helper",
    }
    javascript = """
import { join } from 'node:path';
import { developmentEnvironment, developmentProfileDirectory } from './apps/desktop/scripts/development-environment.mjs';
const source = JSON.parse(process.argv[1]);
const profile = developmentProfileDirectory(source, '/tmp/default-profile');
const environment = developmentEnvironment(source);
delete environment.REMOTE_CODEX_DEV_PROFILE_DIR;
environment.REMOTE_CODEX_DATA_DIR = join(profile, 'state');
environment.REMOTE_CODEX_DESKTOP_STATE_DIR = join(profile, 'preferences');
environment.CODEX_HOME = join(profile, 'codex');
environment.REMOTE_CODEX_DEV_ENV_DIR = join(profile, 'frontend');
environment.VITE_REMOTE_CODEX_DEV = '1';
if (environment.OPENAI_API_KEY || environment.VITE_SYNTHETIC_FRONTEND_KEY || environment.REMOTE_CODEX_DEV_PROFILE_DIR) {
  throw new Error('development helper retained a stripped variable');
}
process.stdout.write(JSON.stringify(environment));
"""
    result = subprocess.run(
        [node, "--input-type=module", "-e", javascript, json.dumps(source)],
        cwd=ROOT,
        env={},
        capture_output=True,
        text=True,
        timeout=20,
    )
    if result.returncode:
        raise RuntimeError(f"development environment helper failed\n{result.stderr}")
    environment = json.loads(result.stdout)
    if environment.get("REMOTE_CODEX_SSH_HOME") != "/tmp/dev-profile":
        raise RuntimeError("development helper did not retain the isolated SSH profile")
    if environment.get("KRB5CCNAME") != "FILE:/tmp/raw-dev.ccache":
        raise RuntimeError("development helper did not retain the isolated FILE cache")
    return environment


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--docker-context",
        default="default",
        help="local Unix-socket Docker context (default: default)",
    )
    parser.add_argument("--image", required=True, help="already cached local Linux test image")
    parser.add_argument(
        "--codex",
        type=Path,
        help="optional official Linux x86-64 Codex CLI to mount read-only at /usr/local/bin/codex",
    )
    parser.add_argument(
        "--log-file",
        type=Path,
        help="write a successful, credential-free version/hash/PASS summary to this path",
    )
    parser.add_argument("artifact", type=Path, nargs="?", default=DEFAULT_ARTIFACT)
    args = parser.parse_args()
    artifact = args.artifact.resolve(strict=True)
    digest = validate_x64_elf(parser, artifact, "RAW CLI artifact")
    codex_artifact = args.codex.resolve(strict=True) if args.codex else None
    codex_digest = (
        validate_x64_elf(parser, codex_artifact, "Codex artifact") if codex_artifact else None
    )
    node = shutil.which("node")
    if node is None:
        parser.error("Node.js must be available in PATH")
    node_version = command([node, "--version"], env={})
    dev_environment = development_client_environment(node)
    docker = ["docker", "--context", args.docker_context]
    endpoint = json.loads(command([*docker, "context", "inspect"]))[0]["Endpoints"]["docker"]["Host"]
    if not endpoint.startswith("unix://"):
        parser.error("use a local Docker context with a Unix socket")
    image_id = command([*docker, "image", "inspect", "--format", "{{.Id}}", args.image])
    platform = command(
        [*docker, "image", "inspect", "--format", "{{.Os}}/{{.Architecture}}", image_id]
    )
    if platform != "linux/amd64":
        parser.error(f"offline test image must be linux/amd64, got {platform}")
    print(f"Local image {args.image} ({platform}, {image_id})", flush=True)
    print(f"CLI SHA-256 {digest}", flush=True)
    if codex_digest:
        print(f"Codex SHA-256 {codex_digest}", flush=True)
    print(f"Dev helper Node {node_version}", flush=True)
    container_name = f"raw-kerberos-{uuid.uuid4().hex}"
    run = [
        *docker,
        "run",
        "--pull",
        "never",
        "--rm",
        "--name",
        container_name,
        "--init",
        "--interactive",
        "--network",
        "none",
        "--platform",
        "linux/amd64",
        "--security-opt",
        "no-new-privileges",
        "--cap-drop",
        "ALL",
        "--cap-add",
        "SETUID",
        "--cap-add",
        "SETGID",
        "--cap-add",
        "SYS_CHROOT",
        "--cap-add",
        "CHOWN",
        "--cap-add",
        "DAC_OVERRIDE",
        "--cap-add",
        "FOWNER",
        "--cap-add",
        "AUDIT_WRITE",
        "--tmpfs",
        "/tmp:rw,exec,nosuid,nodev,mode=1777",
        "--tmpfs",
        "/run:rw,exec,nosuid,nodev,mode=755",
        "--label",
        "dev.remotecodex.fixture=linux-kerberos-acceptance",
        "--env",
        "RAW_ISOLATED_KERBEROS_FIXTURE=1",
        "--mount",
        f"type=bind,src={artifact},dst={MOUNT},readonly",
    ]
    if codex_artifact:
        run.extend(
            [
                "--mount",
                f"type=bind,src={codex_artifact},dst=/usr/local/bin/codex,readonly",
            ]
        )
    run.extend(
        ["--env", f"RAW_DEV_ENV_JSON={json.dumps(dev_environment, separators=(',', ':'))}"]
    )
    run.extend(
        [
        "--entrypoint",
        "/bin/sh",
        image_id,
        "-c",
        "cat > /tmp/linux-kerberos-acceptance.sh && exec /bin/sh /tmp/linux-kerberos-acceptance.sh",
        ]
    )
    print("Starting a new network-isolated container with read-only binary mounts.", flush=True)
    container_script = Path(__file__).with_suffix(".sh").read_text(encoding="utf-8")
    try:
        result = subprocess.run(
            run,
            input=container_script,
            capture_output=True,
            text=True,
            timeout=360,
        )
    except BaseException:
        subprocess.run(
            [*docker, "rm", "--force", container_name],
            capture_output=True,
            text=True,
            timeout=20,
        )
        raise
    if result.stdout:
        print(result.stdout, end="" if result.stdout.endswith("\n") else "\n", flush=True)
    if result.returncode:
        raise RuntimeError(
            f"offline Docker acceptance exited {result.returncode}\n{result.stderr}"
        )
    required = (
        "PASS local Codex runtime ",
        "PASS isolated KDC ticket acquired into container FILE cache",
        "PASS terminal used alias, Codex PATH and fresh GSSAPI authentication",
        "PASS RAW installation and service handshake used GSSAPI",
        "PASS first RAW reconnect reached ready service with unchanged identity",
        "PASS second RAW reconnect reached ready service with unchanged identity",
        "PASS RAW reported SSH/Kerberos authentication failure after kdestroy without password fallback",
        "PASS RAW reconnected after external kinit with unchanged service identity",
        "PASS Dev environment / CLI preserved isolated SSH and Kerberos environment",
        "PASS Dev environment / CLI add used the terminal alias and preserved service identity",
        "PASS Dev environment / CLI list reconnected with GSSAPI and unchanged identity",
        "PASS Dev environment / CLI reconnected after sshd restart with unchanged identity",
    )
    if missing := [marker for marker in required if marker not in result.stdout]:
        raise RuntimeError(f"container exited successfully but omitted checks: {missing}")
    accept_line = next(
        (line for line in result.stdout.splitlines() if line.startswith("ACCEPTED_GSSAPI_CONNECTIONS=")),
        None,
    )
    try:
        accepted = int(accept_line.split("=", 1)[1]) if accept_line else 0
    except ValueError:
        accepted = 0
    if accepted < 8:
        raise RuntimeError(
            "container omitted evidence of eight fresh GSSAPI acceptances "
            f"(reported {accepted})"
        )
    if result.stderr:
        print(result.stderr, file=sys.stderr, end="" if result.stderr.endswith("\n") else "\n")
    summary = [
        f"IMAGE_VERSION={args.image}",
        f"IMAGE_PLATFORM={platform}",
        f"IMAGE_SHA256={image_id.removeprefix('sha256:')}",
        f"RAW_CLI_SHA256={digest}",
        f"DEV_HELPER_NODE_VERSION={node_version}",
    ]
    if codex_digest:
        summary.append(f"CODEX_SHA256={codex_digest}")
    summary.extend(result.stdout.splitlines())
    report = "\n".join(summary) + "\n"
    if args.log_file:
        args.log_file.parent.mkdir(parents=True, exist_ok=True)
        with args.log_file.open("x", encoding="utf-8") as stream:
            stream.write(report)
    print(report, end="", flush=True)


if __name__ == "__main__":
    main()
