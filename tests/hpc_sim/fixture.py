"""Create the shared filesystem and isolated SSH client credentials."""

from linux_service_vm import command


USER = "hpcuser"
HOME = f"/afs/sim/users/{USER}"
WORK = "/eos/sim/work"
CODEX = f"{WORK}/.codex"
WORKSPACE = f"{HOME}/workspace"
INSTALL = f"{HOME}/.local/share/remote-codex"
EXECUTION = f"{INSTALL}/execution-v3"
CONFIG = 'model = "cluster-demo"\n'
PASSWORD = "hpc-password"
PASSPHRASE = "hpc-passphrase"


def setup(root):
    home = root / "shared/home"
    home.mkdir(mode=0o700, parents=True)
    codex = root / "shared/work/.codex"
    skill = codex / "skills/cluster-demo"
    skill.mkdir(parents=True)
    (codex / "config.toml").write_text(CONFIG)
    (skill / "SKILL.md").write_text(
        "---\nname: cluster-demo\ndescription: Demonstrate skill discovery on the HPC fixture.\n"
        "---\n\nUse the sample workspace to explore the cluster.\n"
    )
    (home / ".codex").symlink_to(CODEX)

    workspace = home / "workspace"
    workspace.mkdir()
    (workspace / "README.md").write_text("# HPC simulation workspace\n")

    ssh = root / "ssh"
    ssh.mkdir(mode=0o700)
    for name, passphrase in (
        ("ssh_host_ed25519_key", ""), ("id_ed25519", ""), ("id_ed25519_locked", PASSPHRASE),
    ):
        command(["ssh-keygen", "-q", "-t", "ed25519", "-N", passphrase, "-f", str(ssh / name)])
    (ssh / "authorized_keys").write_text("".join(
        (ssh / f"{name}.pub").read_text() for name in ("id_ed25519", "id_ed25519_locked")
    ))


def init_workspace(ssh):
    # Creating Git objects through SSH gives them the fixture user's bind-mount ownership.
    command([*ssh, "sh -se"], f"""
cd {WORKSPACE}
git init -q -b main --template=
git add README.md
git -c user.name='HPC Fixture' -c user.email=hpc@sim.invalid commit -qm 'Initialize HPC workspace'
""")


def configure_ssh(root, ports):
    ssh = root / "ssh"
    host_key = " ".join((ssh / "ssh_host_ed25519_key.pub").read_text().split()[:2])
    (ssh / "known_hosts").write_text("".join(
        f"[127.0.0.1]:{port} {host_key}\n" for port in ports.values()
    ))
    hosts = [
        f"Host {name}\n  HostName 127.0.0.1\n  Port {port}" for name, port in ports.items()
    ]
    (ssh / "config").write_text("\n".join([
        *hosts,
        "Host *",
        f"  User {USER}",
        f'  IdentityFile "{ssh / "id_ed25519"}"',
        f'  UserKnownHostsFile "{ssh / "known_hosts"}"',
        "  GlobalKnownHostsFile /dev/null",
        "  StrictHostKeyChecking yes",
        "  IdentitiesOnly yes",
        "  IdentityAgent none",
        "  BatchMode yes",
        "  ConnectTimeout 2",
        "",
    ]))


def set_codex_link(root, target):
    link = root / "shared/home/.codex"
    if link.exists() and not link.is_symlink():
        raise RuntimeError(f"Expected a fixture symlink at {link}")
    link.unlink(missing_ok=True)
    link.symlink_to(target)
