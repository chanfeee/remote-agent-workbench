#!/bin/sh
set -eu

home=$1
work=$2
password=$3
if ! command -v sshd >/dev/null || ! command -v sqlite3 >/dev/null ||
    ! command -v pgrep >/dev/null || ! command -v git >/dev/null; then
    if command -v apt-get >/dev/null; then
        apt-get update
        DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
            openssh-server sqlite3 git procps
    else
        dnf -y --setopt=install_weak_deps=False install openssh-server sqlite git-core procps-ng shadow-utils
    fi
fi

uid=$(stat -c %u "$home")
if [ "$uid" -eq 0 ]; then
    uid=10001
    chown -Rh "$uid" "$home" "$work"
fi
useradd -M -o -u "$uid" -d "$home" -s /bin/bash hpcuser
printf 'hpcuser:%s\n' "$password" | chpasswd
install -d -m 0755 /run/sshd
runtime=/run/user/$uid
install -d -o "$uid" -m 0700 "$runtime"
install -m 0600 /fixture-host-key /etc/ssh/hpc-sim-host-key
install -m 0644 /fixture-authorized-keys /etc/ssh/hpc-sim-authorized-keys

set -- "XDG_RUNTIME_DIR=$runtime" SLURM_CLUSTER_NAME=sim-hpc \
    HTCONDOR_SCHEDD=schedd01.sim EOS_MGM_URL=root://eos.sim
printf 'export %s\n' "$@" > /etc/profile.d/hpc-sim.sh
cat >/etc/ssh/hpc-sim.conf <<'EOF'
Port 22
HostKey /etc/ssh/hpc-sim-host-key
AuthorizedKeysFile /etc/ssh/hpc-sim-authorized-keys
PermitRootLogin no
AllowUsers hpcuser
PubkeyAuthentication yes
PasswordAuthentication yes
KbdInteractiveAuthentication no
UsePAM no
Subsystem sftp internal-sftp
EOF
printf 'SetEnv %s\n' "$*" >> /etc/ssh/hpc-sim.conf
exec /usr/sbin/sshd -D -e -f /etc/ssh/hpc-sim.conf
