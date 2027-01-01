#!/usr/bin/env bash
# Runs several tests one after another on one server, such as a rented one that has nothing on it yet, and installs Virtax first.
#   in-a-row.sh BIN_DIR OUT_DIR TEST...     with + for a space in a test: in-a-row.sh bin out old-address+ubuntu-24.04 kills+10+7
# Each test gets a folder of its own in OUT_DIR, and row.txt there says how each ended. On GitHub every test has a machine of its own
# instead. Here the outside world of world.sh stays, as Virtax has its card there, and what a test put into it is taken away again.
set -uo pipefail
cd "$(dirname "$0")/../.."; BIN=$(realpath "$1"); mkdir -p "$2"; OUT=$(realpath "$2"); shift 2; ROW=$OUT/row.txt
say(){ echo "$(date -u +%T) $*" | tee -a "$ROW"; }
ready(){
  export DEBIAN_FRONTEND=noninteractive
  for _ in 1 2 3; do sudo apt-get -qq update && sudo -E apt-get -qq install -y curl openssh-server jq bc qemu-system-x86 qemu-utils mtools dosfstools fdisk wireguard-tools iptables > /dev/null && break; sleep 5; done
  for tool in qemu-system-x86_64 qemu-img mcopy jq bc wg iptables; do command -v $tool > /dev/null || { say "$tool did not come"; exit 1; }; done
  sudo chmod 666 /dev/kvm || exit 1
  sudo ip netns list | grep -q '^world' || sudo bash touchdown/test/world.sh "${DELAY:-10}" || exit 1
  [ -s "$HOME/virtax-one/env" ] || CARD=wan0 ADDRESS=203.0.113.1 bash gate/install.sh > "$OUT/install.txt" 2>&1 || { tail -5 "$OUT/install.txt"; exit 1; }
}
tidy(){ # what own_address() and road() in common.sh, and refused.sh, leave behind
  sudo ip netns del street; sudo ip -n world link del lan0; sudo ip -n world link del road; sudo ip route del 198.51.100.0/24
  while sudo ip netns exec world iptables -t nat -D POSTROUTING -o up1 -j MASQUERADE; do :; done
  while sudo ip netns exec world iptables -t nat -D POSTROUTING -o wan1 -j MASQUERADE; do :; done
  for card in wan0 wan1; do in=; [ $card = wan1 ] && in="ip netns exec world"; sudo $in tc qdisc replace dev $card root netem delay "${DELAY:-10}ms" limit 20000; done
  # A test that failed leaves its things on Virtax, and the next one wants its names and the room.
  sudo sed -i '/^203\.0\.114\.9 /d' /etc/hosts; while sudo iptables -D OUTPUT -d 203.0.114.9 -j REJECT; do :; done
  ( . "$HOME/virtax-one/env"; for what in machine port disk network; do for one in $(vx $what list --json | jq -r '.. | objects | select(.labels? | tostring | contains("touchdown")) | .id? // empty'); do
    [ $what = machine ] && vx machine stop "$one" --force --wait; [ $what = port ] && vx port release "$one" || vx $what remove "$one"; done; done )
} > /dev/null 2>&1
ready
# What it runs on, as a virtual machine is slower than a server, and one inside another slower still.
say "$(. /etc/os-release; echo "$PRETTY_NAME"), Linux $(uname -r), $(sed -n 's/^model name.*: //p' /proc/cpuinfo | head -1), $(nproc) processors, $(free -g | awk '/^Mem/ { print $2 }') GiB. Inside a virtual machine: $(systemd-detect-virt --vm || true)"
say "Virtax $(sed -n 's/^version = "\(.*\)"/\1/p' "$HOME/virtax-one/cluster.toml")"; bad=0
for test in "$@"; do
  read -r name ways <<< "${test//+/ }"; O=$OUT/$(date -u +%Y%m%dT%H%M)-${test//+/-}; mkdir -p "$O"; tidy; t=$SECONDS
  timeout "${LIMIT:-3600}" bash "touchdown/test/$name.sh" "$BIN" "$O" $ways > "$O/log.txt" 2>&1; code=$?; [ $code = 0 ] || bad=$((bad + 1))
  sudo journalctl -u virtax-worker -u virtax-storage -u virtax-control -u virtax-ingress --since "-$((SECONDS - t + 5)) s" --no-pager > "$O/journal.txt" 2>&1
  say "$name $ways: $([ $code = 0 ] && echo well || echo "ended with $code, $(grep -h FAILED "$O/results.txt" | head -1 | cut -c1-200)"), $((SECONDS - t)) s. $(grep -hoE "nobody was served for [0-9.]+ s" "$O/results.txt" | grep -oE "[0-9.]+" | tr '\n' ' ')"
done
tidy; say "$# tests, $bad of them not well"; [ $bad = 0 ]
