"""Manage fixture containers, the SSH proxy, and manual fault injection."""

from dataclasses import asdict
from contextlib import closing
import json
from pathlib import Path
import shutil
import sqlite3
import subprocess
import time
import uuid

from linux_service_vm import ROOT, command

from . import fixture, proxy
from .docker import Docker, PLATFORM, select_image


STATE_ROOT = ROOT / ".artifacts/hpc-sim"
NODES = ("login-1", "login-2")
BALANCER = "hpc-sim"
FAULTS = (
    "wipe-run", "reset-identity", "break-codex-link", "restore-codex-link",
    "break-flock", "restore-flock",
)
LABEL = "dev.remotecodex.hpc-sim"
DATABASE = f"{fixture.EXECUTION}/execution.sqlite3"
IDENTITY_QUERY = "SELECT id FROM identity WHERE singleton=1;"
SERVICE = r"(^|/)remote-codex-server( |$)"
SUPERVISOR = r"(^|/)remote-codex-server .* serve$"


class Cluster:
    def __init__(self, root, *, ephemeral=False):
        self.root = root
        self.ephemeral = ephemeral
        self.manifest = root / "cluster.json"
        self.database = root / "shared/home" / Path(DATABASE).relative_to(fixture.HOME)
        self.child = None
        self.state = {}
        if self.manifest.is_file():
            self.state = json.loads(self.manifest.read_text())
            self.docker = Docker(**self.state["docker"])

    def save(self):
        temporary = self.manifest.with_suffix(".tmp")
        temporary.write_text(json.dumps(self.state, indent=2) + "\n")
        temporary.replace(self.manifest)

    def up(self):
        self.root.mkdir(mode=0o700, parents=True)
        try:
            self.docker, image = select_image()
            token = uuid.uuid4().hex
            suffix = f"-{token[:12]}" if self.ephemeral else ""
            self.state = {
                "docker": asdict(self.docker),
                "token": token,
                "nodes": {node: f"raw-hpc-sim-{node}{suffix}" for node in NODES},
            }
            self.save()
            fixture.setup(self.root)
            ports = {}
            for index, node in enumerate(NODES, start=1):
                port = "" if self.ephemeral else str(2220 + index)
                self.start_node(node, image, port)
                address = self.docker.output("port", self.state["nodes"][node], "22/tcp")
                ports[node] = int(address.rsplit(":", 1)[1])
            fixture.configure_ssh(self.root, ports)
            for node in NODES:
                self.wait_for_ssh(node)
            fixture.init_workspace(self.ssh(NODES[0]))
            self.child, ports[BALANCER] = proxy.start(
                self.root, token, 0 if self.ephemeral else 2220, [ports[node] for node in NODES],
            )
            self.state.update(ports=ports, proxy_pid=self.child.pid)
            fixture.configure_ssh(self.root, ports)
            self.save()
        except BaseException:
            self.down()
            raise

    def start_node(self, node, image, port):
        def bind(source, destination, readonly=False):
            return [
                "--mount",
                f"type=bind,src={source},dst={destination}" + (",readonly" if readonly else ""),
            ]

        self.docker.output(
            "run", "--detach", "--init", "--pull=never", "--platform", PLATFORM,
            "--name", self.state["nodes"][node], "--hostname", node,
            "--label", f"{LABEL}={self.state['token']}",
            "--publish", f"{proxy.LOOPBACK}:{port}:22",
            "--tmpfs", "/tmp:rw,mode=1777", "--tmpfs", "/run/user:rw,mode=0755",
            *bind(self.root / "shared/home", fixture.HOME),
            *bind(self.root / "shared/work", fixture.WORK),
            *bind(self.root / "ssh/ssh_host_ed25519_key", "/fixture-host-key", readonly=True),
            *bind(self.root / "ssh/authorized_keys", "/fixture-authorized-keys", readonly=True),
            *bind(Path(__file__).with_name("node.sh"), "/fixture-node.sh", readonly=True),
            "--user", "root", "--entrypoint", "/bin/sh", image,
            "/fixture-node.sh", fixture.HOME, fixture.WORK, fixture.PASSWORD,
        )

    def ssh(self, node):
        return ["ssh", "-F", str(self.root / "ssh/config"), node]

    def wait_for_ssh(self, node):
        name = self.state["nodes"][node]
        deadline = time.monotonic() + 180
        while True:
            result = subprocess.run(
                [*self.ssh(node), "true"], capture_output=True, text=True, timeout=5,
            )
            if result.returncode == 0:
                return
            if (self.docker.output("inspect", "--format", "{{.State.Running}}", name) != "true"
                    or time.monotonic() >= deadline):
                log = self.docker.run("logs", "--tail", "40", name)
                raise RuntimeError(f"{name} SSH startup failed\n{result.stderr}{log.stdout}{log.stderr}")
            time.sleep(0.5)

    def containers(self, field):
        return self.docker.output(
            "ps", "-a", "--filter", f"label={LABEL}={self.state['token']}", "--format", field,
        ).splitlines()

    def down(self):
        if not self.root.exists():
            return
        try:
            if self.child is not None or "proxy_pid" in self.state:
                pid = self.child.pid if self.child is not None else self.state["proxy_pid"]
                proxy.stop(pid, self.state["token"], self.child)
                self.child = None
        finally:
            if self.state:
                containers = self.containers("{{.ID}}")
                if containers:
                    self.docker.run("rm", "--force", *containers)
        shutil.rmtree(self.root)

    def exec(self, node, *args, user="root", check=True):
        return self.docker.run("exec", "--user", user, self.state["nodes"][node], *args, check=check)

    def pids(self, node, pattern=SERVICE):
        result = self.exec(node, "pgrep", "-u", fixture.USER, "-f", pattern, check=False)
        if result.returncode not in (0, 1) or result.stderr:
            raise RuntimeError(f"{node} process lookup failed\n{result.stderr}")
        return result.stdout.split()

    def identity(self, node=None):
        if node is not None:
            return self.exec(
                node, "sqlite3", "-readonly", DATABASE, IDENTITY_QUERY, user=fixture.USER,
            ).stdout.strip()
        with closing(sqlite3.connect(f"{self.database.as_uri()}?mode=ro", uri=True)) as database:
            return database.execute(IDENTITY_QUERY).fetchone()[0]

    def status(self):
        if not self.state:
            print("HPC simulator is down.")
            return
        containers = dict(
            row.split("\t", 1) for row in self.containers("{{.Names}}\t{{.Status}}")
        )
        running_nodes = []
        for node, name in self.state["nodes"].items():
            status = containers.get(name, "missing")
            pids = []
            if status.startswith("Up "):
                running_nodes.append(node)
                pids = self.pids(node)
            print(f"{name}: {status}. remote-codex-server PIDs: {', '.join(pids) or 'none'}")
        pid = self.state.get("proxy_pid")
        if pid and proxy.running(pid, self.state["token"]):
            print(f"SSH proxy: up on {proxy.LOOPBACK}:{self.state['ports'][BALANCER]} (PID {pid})")
        else:
            print("SSH proxy: down")
        node = next(iter(running_nodes), None)
        identity = self.identity(node) if self.database.is_file() else "unavailable"
        print(f"Persisted identity: {identity}")

    def fault(self, name):
        if not self.state:
            raise RuntimeError("Start the HPC simulator before injecting a fault.")
        if name == "wipe-run":
            self.exec(
                "login-1", "sh", "-eu", "-c",
                'uid=$(id -u hpcuser); runtime=/run/user/$uid; rm -rf "$runtime"; '
                'install -d -o "$uid" -m 0700 "$runtime"',
            )
        elif name == "reset-identity":
            self.reset_identity()
        elif name == "break-codex-link":
            fixture.set_codex_link(self.root, f"{fixture.CODEX}-missing")
        elif name == "restore-codex-link":
            fixture.set_codex_link(self.root, fixture.CODEX)
        elif name == "break-flock":
            for node in NODES:
                self.exec(node, "sh", "-eu", "-c", """
cat > /usr/local/bin/flock <<'EOF'
#!/bin/sh
echo 'flock: 9: No locks available' >&2
exit 1
EOF
cat > /usr/local/bin/sync <<'EOF'
#!/bin/sh
if [ "${1-}" = -f ]; then
    echo "sync: invalid option -- 'f'" >&2
    exit 1
fi
exec /usr/bin/sync "$@"
EOF
chmod 755 /usr/local/bin/flock /usr/local/bin/sync
""")
        elif name == "restore-flock":
            for node in NODES:
                self.exec(node, "rm", "-f", "/usr/local/bin/flock", "/usr/local/bin/sync")

    def reset_identity(self):
        if not self.database.is_file():
            raise RuntimeError("Deploy and start the execution service before resetting its identity.")
        for node in NODES:
            if pids := self.pids(node, SUPERVISOR):
                self.exec(node, "kill", "-TERM", *pids)
        deadline = time.monotonic() + 10
        while any(self.pids(node, SUPERVISOR) for node in NODES):
            if time.monotonic() >= deadline:
                raise RuntimeError("Execution supervisors are still running after SIGTERM.")
            time.sleep(0.1)
        identity = str(uuid.uuid4())
        self.exec(
            "login-1", "sqlite3", DATABASE, f"UPDATE identity SET id='{identity}' WHERE singleton=1;",
            user=fixture.USER,
        )

    def print_connection_info(self):
        port = self.state["ports"][BALANCER]
        print("Run npm --prefix apps/desktop run dev:app and add this SSH server.")
        print(f"Host {proxy.LOOPBACK}, port {port}, user {fixture.USER}")
        print(f"Workspace {fixture.WORKSPACE}")
        print(f"Unlocked key {self.root / 'ssh/id_ed25519'}")
        print(f"Locked key {self.root / 'ssh/id_ed25519_locked'} (passphrase {fixture.PASSPHRASE})")
        print(f"Password {fixture.PASSWORD}")
        print(f"Host key {command(['ssh-keygen', '-lf', str(self.root / 'ssh/ssh_host_ed25519_key.pub')])}")
        print(f"To connect directly, use ports {', '.join(str(self.state['ports'][node]) for node in NODES)}.")
