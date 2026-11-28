"""Exercise the packaged execution service over real SSH."""

import hashlib
import json
import shlex
import time
import uuid

from linux_service_vm import CLIENT_SOURCE, DEFAULT_ARTIFACT, DEPLOY_SCRIPT, PROTOCOL, Service, command, require

from . import fixture
from .cluster import BALANCER, Cluster, DATABASE, IDENTITY_QUERY, NODES, STATE_ROOT


def deploy(cluster, artifact, root=fixture.INSTALL):
    digest = hashlib.sha256(artifact.read_bytes()).hexdigest()
    incoming = f"{root}/.service-{uuid.uuid4().hex}"
    node = NODES[0]
    ssh = cluster.ssh(node)
    command([*ssh, f"umask 077; mkdir -p {shlex.quote(root)}"])
    command(["scp", "-F", str(cluster.root / "ssh/config"), str(artifact), f"{node}:{incoming}"])
    bindings = "\n".join([
        f"RC_ROOT={shlex.quote(root)}",
        f"RC_INCOMING={shlex.quote(incoming)}",
        f"RC_HASH={digest}",
        "",
    ])
    require(
        command([*ssh, "sh -s"], bindings + DEPLOY_SCRIPT),
        "REMOTE_CODEX_SERVICE_INSTALLED_V1", "SSH package deployment",
    )
    return f"{root}/runtimes/service/{digest}/remote-codex-server"


def exercise_install_faults(cluster, artifact):
    key = cluster.root / "ssh/install-fallback-key"
    command(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "hpc-sim", "-f", str(key)])
    public = key.with_suffix(".pub").read_text().strip()
    key_script = ((CLIENT_SOURCE / "ssh/install_lock.sh").read_text()
                  + (CLIENT_SOURCE / "servers/key.sh").read_text())
    ssh = cluster.ssh(NODES[1])
    cluster.fault("break-flock")
    try:
        # A fresh install exercises both scoped sync attempts with the legacy sync stub.
        deploy(cluster, artifact, root=f"{fixture.INSTALL}/flock-fallback")
        for revoke in (0, 1):
            command([*ssh, "PATH=/usr/local/bin:/usr/bin:/bin sh -s"],
                    f"RC_PUBLIC={shlex.quote(public)}\nRC_REVOKE={revoke}\n" + key_script)
            authorized_keys = command([*ssh, 'cat "$HOME/.ssh/authorized_keys"']).splitlines()
            require(public in authorized_keys, revoke == 0, "SSH key presence after add or revoke")
        cluster.exec(NODES[0], "sh", "-eu", "-c",
                     "printf '#!/bin/sh\\nexit 1\\n' > /usr/local/bin/flock")
        deploy(cluster, artifact, root=f"{fixture.INSTALL}/silent-flock")
    finally:
        cluster.fault("restore-flock")
    print("PASS deployment with failing or silent flock and legacy sync, plus SSH key lock fallback", flush=True)


def dotfile_query(cluster, node, query):
    # Inspect the live database using the same lock protocol as both supervisors.
    return cluster.exec(
        node, "sqlite3", "-readonly", f"file:{DATABASE}?vfs=unix-dotfile", query,
        user=fixture.USER,
    ).stdout.strip()


def exercise_dotfile_storage(cluster, login_one, login_two):
    for revision, (writer, reader, node) in enumerate(
        [(login_one, login_two, NODES[0]), (login_two, login_one, NODES[1])], start=1,
    ):
        configure = {"revision": revision, "values": {"background": "true"}}
        require(writer.call("configure", configure), {"revision": revision}, f"{node} saves configuration")
        # The peer must load the saved configuration before rejecting the stale revision.
        reader.call("open_execution", {
            "channel": str(uuid.uuid4()), "runtime": {"path": "/fixture-codex"},
            "revision": revision - 1, "mcp": [],
        }, fault="REVISION_CONFLICT")
        require(dotfile_query(cluster, node, "PRAGMA journal_mode"), "delete", f"{node} journal mode")
    print("PASS both login nodes save and read shared configuration with unix-dotfile and DELETE", flush=True)


def wait_for_state(read, expected, description):
    deadline = time.monotonic() + 10
    while True:
        result = read()
        if result.get("state") == expected:
            return result
        if time.monotonic() >= deadline:
            require(result.get("state"), expected, description)
        time.sleep(0.1)


def exercise_shared_boot_execution(login_one, login_two, boot_id):
    program = f"{fixture.WORKSPACE}/fixture-executor"
    command([*login_one.guest, "sh -se"], f"cat > {shlex.quote(program)} <<'EOF'\n" + r'''#!/bin/sh
while IFS= read -r line; do
    case "$line" in
        *'"method":"process/start"'*)
            id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
            printf '{"id":"%s","result":{"started":true}}\n' "$id"
            ;;
        *'"method":"process/terminate"'*)
            printf '%s\n' '{"method":"process/exited","params":{"processId":"fixture-job","seq":1,"exitCode":143}}'
            ;;
    esac
done
EOF
''' + f"chmod 700 {shlex.quote(program)}\n")
    login_one.call("configure", {
        "revision": 0, "values": {"execution.codex_path": program, "background": "true"},
    })
    channel = str(uuid.uuid4())
    inspect = {"channel": channel}
    login_one.call("open_execution", {
        **inspect, "runtime": {"path": program}, "revision": 0, "mcp": [],
    })
    frames = [
        {
            "protocol": PROTOCOL, "id": str(uuid.uuid4()), "profile": "vm-fixture",
            "expected_identity": login_one.identity,
            "request": {"method": "attach_execution", "params": {**inspect, "after": 0}},
        },
        {
            "type": "execute", "data": {
                "operation": str(uuid.uuid4()),
                "message": {"id": 1, "method": "process/start", "params": {
                    "processId": "fixture-job",
                    "cwd": f"file://{fixture.WORKSPACE}",
                    "env": {"CODEX_THREAD_ID": channel},
                    "sandbox": {"permissions": {"type": "managed", "file_system": {"type": "restricted"}}},
                }},
            },
        },
        {"type": "detach"},
    ]
    replies = command(
        [*login_one.guest, login_one.binary, "--state", login_one.state, "relay"],
        "".join(json.dumps(frame) + "\n" for frame in frames),
    ).splitlines()
    require(json.loads(replies[0]), {"type": "result", "data": {**inspect, "cursor": 0}}, "execution attach")

    def job_on(service):
        return next(iter(service.call("jobs", {"thread": channel})), {})

    running = wait_for_state(lambda: job_on(login_one), "running", "fixture job startup")
    login_two.start()
    other = login_two.call("hello")
    login_two.identity = login_one.identity
    require(bool(boot_id), True, "nonempty Linux boot ID")
    require(other["boot_id"], boot_id, "shared kernel boot ID")
    remote = login_two.call("inspect_execution", inspect)
    require((remote["state"], remote["reason"]), ("other_node", "other_node"), "peer execution")
    require(login_one.call("inspect_execution", inspect)["state"], "running", "owner execution")
    require(job_on(login_two), running, "live job survives peer startup")

    require(login_one.call("cancel_job", {"id": running["id"]})["cancelled"], True, "fixture job cancellation")
    wait_for_state(lambda: job_on(login_one), "failed", "fixture job exit")
    login_one.call("prepare_update")
    retired = wait_for_state(lambda: login_one.call("inspect_execution", inspect), "lost", "fixture retirement")
    require(retired["reason"], "executor_stopped", "fixture executor cleanup")
    print("PASS shared-boot login nodes preserve live peer execution and jobs", flush=True)
    return other


def exercise(cluster, artifact):
    for node in NODES:
        require(
            command([*cluster.ssh(BALANCER), "cat /proc/sys/kernel/hostname"]),
            node, "SSH proxy rotation",
        )
    program = deploy(cluster, artifact)
    login_one, login_two = [
        Service([*cluster.ssh(node), "env", "REMOTE_CODEX_SQLITE_VFS=unix-dotfile"],
                fixture.EXECUTION, program) for node in NODES
    ]
    login_one.start()
    hello = login_one.call("hello")
    identity = hello["identity"]
    require(bool(identity), True, "initial service identity")
    require(hello["hostname"], NODES[0], "service on first login node")
    require(dotfile_query(cluster, NODES[0], IDENTITY_QUERY), identity, "initial persisted identity")
    login_one.identity = identity

    require(
        login_one.call("remote_user_config"),
        {"path": fixture.HOME, "config": fixture.CONFIG}, "external Codex config",
    )
    catalog = login_one.call("list_remote_skills", {"workspace": fixture.WORKSPACE})
    skills = [(skill["name"], skill["scope"], skill["path"]) for skill in catalog["skills"]]
    require(
        skills, [("cluster-demo", "remote_user", f"{fixture.CODEX}/skills/cluster-demo/SKILL.md")],
        "external Codex skill",
    )
    print("PASS external Codex symlink exposes config and skill", flush=True)

    config = cluster.root / "shared/work/.codex/config.toml"
    saved = config.with_suffix(".saved")
    config.rename(saved)
    try:
        config.symlink_to(f"{fixture.CODEX}/missing-config.toml")
        require(
            login_one.call("remote_user_config"),
            {"path": fixture.HOME, "config": None}, "dangling config symlink",
        )
    finally:
        saved.replace(config)
    print("PASS dangling config symlink returns null", flush=True)

    for node in NODES:
        command([*cluster.ssh(node), 'touch "${XDG_RUNTIME_DIR:?}/hpc-sim-marker"'])
    cluster.fault("wipe-run")
    command([*cluster.ssh(NODES[0]), 'test ! -e "$XDG_RUNTIME_DIR/hpc-sim-marker"'])
    command([*cluster.ssh(NODES[1]), 'test -f "$XDG_RUNTIME_DIR/hpc-sim-marker"'])
    login_one.start()
    resumed = login_one.call("hello")
    require(resumed["identity"], identity, "identity after logind runtime wipe")
    print("PASS runtime wipe on login-1 preserves service identity", flush=True)

    other = exercise_shared_boot_execution(login_one, login_two, resumed["boot_id"])
    require(other["hostname"], NODES[1], "service on second login node")
    require(other["identity"], identity, "identity on second login node")
    require(dotfile_query(cluster, NODES[1], IDENTITY_QUERY), identity, "shared persisted identity on login-2")
    require(other["service_instance"] != resumed["service_instance"], True, "distinct supervisors")
    require(
        login_one.call("hello")["service_instance"], resumed["service_instance"],
        "login-1 supervisor survived login-2 startup",
    )
    print("PASS both login nodes run concurrently with the same persisted identity", flush=True)
    exercise_dotfile_storage(cluster, login_one, login_two)

    cluster.fault("reset-identity")
    login_two.start()
    login_two.identity = None
    new_identity = login_two.call("hello")["identity"]
    require(bool(new_identity) and new_identity != identity, True, "new service identity")
    require(dotfile_query(cluster, NODES[1], IDENTITY_QUERY), new_identity, "persisted reset identity")
    login_two.identity = identity
    login_two.call("remote_user_config", fault="REMOTE_IDENTITY_CHANGED")
    print("PASS identity reset rejects calls carrying the old identity", flush=True)

    exercise_install_faults(cluster, artifact)


def run():
    artifact = DEFAULT_ARTIFACT.resolve(strict=True)
    cluster = Cluster(STATE_ROOT / f"test-{uuid.uuid4().hex}", ephemeral=True)
    try:
        cluster.up()
        exercise(cluster, artifact)
    finally:
        cluster.down()
