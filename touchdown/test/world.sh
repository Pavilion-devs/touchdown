#!/usr/bin/env bash
# Makes an outside world on this machine: a place of its own (a network namespace called `world`) that reaches this
# machine's cluster at 203.0.113.1 over a link with a delay, as over the internet.   world.sh DELAY_MS_EACH_WAY
set -euo pipefail
ip netns add world; ip -n world link set lo up
ip link add wan0 type veth peer name wan1 netns world
ip addr add 203.0.113.1/24 dev wan0; ip link set wan0 up
ip -n world addr add 203.0.113.2/24 dev wan1; ip -n world link set wan1 up
tc qdisc add dev wan0 root netem delay "$1ms" limit 20000; ip netns exec world tc qdisc add dev wan1 root netem delay "$1ms" limit 20000
# What lives there gets its packages from the real internet, past the cluster.
ip link add up0 type veth peer name up1 netns world
ip addr add 10.99.0.1/30 dev up0; ip link set up0 up
ip -n world addr add 10.99.0.2/30 dev up1; ip -n world link set up1 up; ip -n world route add default via 10.99.0.1
sysctl -qw net.ipv4.ip_forward=1
iptables -t nat -A POSTROUTING -s 10.99.0.0/30 -j MASQUERADE; iptables -I FORWARD -i up0 -j ACCEPT; iptables -I FORWARD -o up0 -j ACCEPT
mkdir -p /etc/netns/world; echo "nameserver 1.1.1.1" > /etc/netns/world/resolv.conf
