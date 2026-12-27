#!/usr/bin/env bash
# Sets up all that the video shows, and leaves it running until Enter is pressed: an old server at its own address with a shop, and
# a Virtax to move it to.   demo.sh BIN_DIR OUT_DIR [SYSTEM]
# The shop is then at port 8080 of this machine. Whoever goes there comes to the old address, as somebody from another network.
# In another shell, `. ~/demo.env` puts touchdown in the path and tells it where Virtax is. The old server is called `old-server`.
SYSTEM=${3:-debian-12}; HERE=$(realpath "$(dirname "$0")"); . "$HERE/../test/common.sh"
own_address "$SYSTEM"; old_server "$URL" virtio-blk-pci "$CARD"
old 'apt-get install -y -qq python3-psycopg2 > /dev/null 2>&1; mkdir -p /srv/shop' || fail "the shop's parts"
tar -C "$HERE" -cf - shop.py shop.html type.woff2 | old 'tar -C /srv/shop -xf -'
old 'printf "[Unit]\nAfter=postgresql.service\n[Service]\nUser=postgres\nAmbientCapabilities=CAP_NET_BIND_SERVICE\nExecStart=/usr/bin/python3 /srv/shop/shop.py /srv/shop\nRestart=always\n[Install]\nWantedBy=multi-user.target\n" > /etc/systemd/system/shop.service
  printf "[Service]\nExecStart=/bin/sleep 1000000\n[Install]\nWantedBy=multi-user.target\n" > /etc/systemd/system/reports.service
  systemctl daemon-reload; systemctl enable -q --now shop.service; systemctl start reports.service' # nobody enabled that one, as it happens
cp "$W/key" ~/.ssh/old-server; printf 'Host old-server\n  HostName %s\n  User root\n  IdentityFile ~/.ssh/old-server\n  StrictHostKeyChecking no\n  UserKnownHostsFile /dev/null\n  LogLevel ERROR\n' "$OLD_AT" > ~/.ssh/config; chmod 600 ~/.ssh/config
{ cat ~/virtax-one/env; echo "export PATH=$BIN:\$PATH PS1='\\$ '"; } > ~/demo.env
command -v socat > /dev/null || sudo apt-get install -y -qq socat > /dev/null 2>&1
socat TCP-LISTEN:8080,fork,reuseaddr EXEC:"sudo ip netns exec street socat - TCP\:$OLD_AT\:80" 2> /dev/null &
for _ in $(seq 100); do curl -s -m 5 -X POST http://127.0.0.1:8080/ | grep -q number && break; sleep .2; done; curl -s -m 5 -X POST http://127.0.0.1:8080/ || fail "the shop does not answer"
echo; say "READY"; [ -t 0 ] && read -r || sleep "${STAYS:-7200}"
