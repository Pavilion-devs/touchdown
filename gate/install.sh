#!/usr/bin/env bash
# Installs a one-server Virtax cluster on this machine. Meant for a throwaway machine, such as a CI runner.
set -euo pipefail
V=${VIRTAX_VERSION:-0.1.27}; D=$HOME/virtax-one; R=https://github.com/boxd-sh/virtax/releases/download/v$V
mkdir -p "$D" "$HOME/.local/bin"; cd "$D"
# An update in the middle of a test would restart Virtax.
sudo systemctl stop apt-daily.timer apt-daily-upgrade.timer apt-daily.service apt-daily-upgrade.service unattended-upgrades.service 2> /dev/null || true
# OVERCOMMIT=2.0 lets it promise twice the memory it has, as it did by itself before 0.1.25.
# The card and address that the outside reaches the cluster at: this machine's own, unless CARD and ADDRESS say others.
read -r NIC IP < <(ip route get 1.1.1.1 | sed -nE 's/.* dev ([^ ]+) .*src ([^ ]+).*/\1 \2/p')
NIC=${CARD:-$NIC}; IP=${ADDRESS:-$IP}
free(){ df --output=avail -BG /var/lib | tail -1 | tr -dc 0-9; }
for _ in $(seq 180); do [ "$(free)" -ge 30 ] && break; sleep 1; done # on a runner, space is still being cleared
FREE=$(free); POOL=40 # a sparse file: it takes what is written
echo "card $NIC, free disk ${FREE} GiB, pool ${POOL} GiB, kernel $(uname -r)"
[ "$FREE" -ge 30 ] || { echo "too little free disk"; exit 1; }

# the installer reaches the machine over SSH, even when it is this one
sudo systemctl start ssh; mkdir -p -m 700 ~/.ssh
[ -f ~/.ssh/id_ed25519 ] || ssh-keygen -q -t ed25519 -N '' -f ~/.ssh/id_ed25519
cat ~/.ssh/id_ed25519.pub >> ~/.ssh/authorized_keys; chmod 600 ~/.ssh/authorized_keys
ssh-keyscan "$IP" >> ~/.ssh/known_hosts 2>/dev/null

curl -fsSL --retry 3 -O "$R/SHA256SUMS" -O "$R/virtax-install-linux-x86_64" -O "$R/vx-linux-x86_64.tar.gz"
grep -E '  (virtax-install-linux-x86_64|vx-linux-x86_64.tar.gz)$' SHA256SUMS | sha256sum -c -
install -m 755 virtax-install-linux-x86_64 virtax-install; tar -xzf vx-linux-x86_64.tar.gz -C ~/.local/bin

cat > cluster.toml <<T
[release]
url = "https://storage.googleapis.com/virtax-releases"
version = "$V"
[cluster]
ssh = "$USER@$IP"
at = "$IP"
name_servers = ["1.1.1.1", "8.8.8.8"]
[[cluster.ranges]]
name = "ports"
use = "ports"
blocks = ["$IP/32"]
only = [{ from = 30000, to = 32767 }]
[[cluster.ranges]]
name = "hosts"
use = "hosts"
blocks = ["$IP/32"]
[cluster.worker]
outside = "$NIC"
${OVERCOMMIT:+overcommit = $OVERCOMMIT}
[[control]]
name = "ctl-0"
[[worker]]
name = "worker-0"
[worker.storage.pools.local]
file = "/var/lib/virtax/pool.img"
size = "${POOL}GiB"
[[ingress]]
name = "ingress-0"
addresses = ["$IP"]
T
# Docker sets the FORWARD policy to DROP, which cuts machines off (boxd-sh/virtax#2369)
sudo iptables -I FORWARD -s 10.64.0.0/10 -j ACCEPT
sudo iptables -I FORWARD -d 10.64.0.0/10 -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT
./virtax-install up cluster.toml
umask 077; printf 'export VIRTAX_API=%s\nexport VIRTAX_API_KEY=%s\nexport PATH=%s:$PATH\n' "$IP" "$(cat .virtax-state/api-key)" "$HOME/.local/bin" > env
. ./env; vx node list
