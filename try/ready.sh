#!/usr/bin/env bash
# What a machine of GitHub needs before it can have an old server and a Virtax cluster on it.   ready.sh OUT_DIR
# OUT_DIR/begun is there as soon as an old server can start, and OUT_DIR/ready says how it ended with Virtax.
set -euo pipefail
trap 'echo $? > "$1/ready"; touch "$1/begun"' EXIT
sh release/install.sh; dirname "$(readlink -f ~/.local/bin/touchdown)" > /tmp/bin
uname -r; nproc; free -h | sed -n 2p; df -h / | tail -1; sudo chmod 666 /dev/kvm
# space for the pool, freed while the next steps run
sudo nohup rm -rf /usr/local/lib/android /usr/share/dotnet /opt/ghc /usr/local/.ghcup > /dev/null 2>&1 &
get() { sudo timeout -k 5 $((30 + try * 30)) apt-get -qq -o Acquire::Retries=3 -o Acquire::http::Timeout=15 -o DPkg::Lock::Timeout=60 "$@" > /dev/null; }
# GitHub's own mirror hangs at times. Ubuntu's servers are the next ones in that list
for try in 1 2 3 4 5; do get update && get install -y openssh-server jq bc qemu-system-x86 qemu-utils mtools dosfstools fdisk && break; sudo dpkg --configure -a; sudo sed -i '/azure/d' /etc/apt/apt-mirrors.txt; done
for tool in qemu-system-x86_64 qemu-img mcopy jq; do command -v $tool > /dev/null || { echo "Ubuntu's packages did not come. Run it again"; exit 1; }; done
sudo chmod 666 /dev/kvm # which installing QEMU sets back
sudo bash touchdown/test/world.sh 10; touch "$1/begun"
CARD=wan0 ADDRESS=203.0.113.1 bash gate/install.sh
