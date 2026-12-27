#!/usr/bin/env bash
# Lands a server like those in a small company, with everything on it in one go.   company.sh BIN_DIR OUT_DIR SYSTEM
# PostgreSQL with a web service, MariaDB, Redis, a web server, a queue of mails that wait to be sent, a timer, a firewall, and three
# containers: one with a volume and a port, one that is privileged, and one that shares the server's own network and processes.
# People order by the old address all the time. A program on the server writes to MariaDB and Redis, and tells somebody outside of
# each write that was confirmed. It goes on doing so on the old server after the landing, but nobody may hear of that.
SYSTEM=${3:-debian-12}; OLD_MEMORY=2048; . "$(dirname "$0")/common.sh"
own_address "$SYSTEM"; old_server "$URL" virtio-blk-pci "$CARD"; shop
say "== $SYSTEM, Linux $(old uname -r)"
old 'cat > /usr/local/bin/ledger.py; export DEBIAN_FRONTEND=noninteractive; set -e
  echo "postfix postfix/main_mailer_type select Internet Site" | debconf-set-selections; echo "postfix postfix/mailname string old.example.com" | debconf-set-selections
  apt-get install -y -qq mariadb-server redis-server nginx-light postfix ufw docker.io python3-pymysql python3-redis attr acl libcap2-bin > /dev/null 2>&1
  mysql -e "create database shop; create table shop.sales (id bigint auto_increment primary key, note text); create user ledger@localhost identified by \"ledger\"; grant all on shop.* to ledger@localhost"
  sed -i "s/^appendonly no/appendonly yes/; s/^appendfsync everysec/appendfsync always/" /etc/redis/redis.conf; systemctl restart redis-server; systemctl enable -q redis-server
  sed -i "s/listen 80 default_server/listen 8080 default_server/; s/listen \[::\]:80 default_server/listen [::]:8080 default_server/" /etc/nginx/sites-available/default; echo "the page of old-server" > /var/www/html/index.html; systemctl restart nginx
  postconf -e "defer_transports = smtp"; systemctl restart postfix; for n in $(seq 25); do echo "mail $n" | sendmail someone$n@example.com; done
  printf "[Service]\nType=oneshot\nExecStart=/bin/sh -c \"date +%%s >> /var/log/ticks\"\n" > /etc/systemd/system/tick.service; printf "[Timer]\nOnCalendar=*:*:0/5\nAccuracySec=1s\n[Install]\nWantedBy=timers.target\n" > /etc/systemd/system/tick.timer; systemctl daemon-reload; systemctl enable -q --now tick.timer
  useradd -m -s /bin/bash -G sudo ada; echo "ada:not-a-secret-1815" | chpasswd; cd /home/ada; echo hers > notes; ln notes also-notes; setfattr -n user.colour -v blue notes; setfacl -m u:www-data:r notes; cp /bin/ping my-ping; setcap cap_net_raw=ep my-ping; truncate -s 3G sparse; cd /
  docker run -d --name web --restart always -p 8081:80 -v pages:/usr/share/nginx/html nginx:alpine > /dev/null; docker exec web sh -c "echo from the volume > /usr/share/nginx/html/index.html"
  docker run -d --name keeper --restart always --privileged alpine:3 sh -c "while :; do sleep 1; done" > /dev/null
  docker run -d --name watcher --restart always --network host --pid host alpine:3 sh -c "while :; do echo watching | nc -l -p 9100; done" > /dev/null
  for port in 22 80 8080 8081; do ufw allow $port/tcp > /dev/null; done; ufw --force enable > /dev/null; systemctl start ufw; sync' > "$O/setup.txt" 2>&1 <<'P' || fail "setting it up: $(tail -5 "$O/setup.txt")"
"""Writes to MariaDB and to Redis without a pause, and tells somebody outside of each number once it is confirmed."""
import socket
import sys
import threading

import pymysql
import redis


def sales():
    database = pymysql.connect(user="ledger", password="ledger", database="shop", autocommit=True)
    cursor = database.cursor()
    while True:
        cursor.execute("insert into sales (note) values (uuid())")
        outside.sendall(b"mariadb %d\n" % cursor.lastrowid)


def visits():
    store = redis.Redis()
    while True:
        outside.sendall(b"redis %d\n" % store.incr("visits"))


outside = socket.create_connection((sys.argv[1], 9999))
threading.Thread(target=sales).start()
visits()
P
clients; street python3 -c 'import shutil, socket, sys; shutil.copyfileobj(socket.create_server(("", 9999)).accept()[0].makefile("rb", 0), sys.stdout.buffer.raw)' > "$O/ledger.txt" 2> /dev/null & sleep 1
old "nohup python3 /usr/local/bin/ledger.py $VISITOR > /tmp/ledger.err 2>&1 < /dev/null &"
last(){ sed '$d' "$O/ledger.txt" | grep "^$1 " | tail -1 | cut -d' ' -f2; }; sleep 3; [ -n "$(last mariadb)" ] && [ -n "$(last redis)" ] || fail "nothing is written: $(old cat /tmp/ledger.err)"
things(){ # what has to be the same on both
  "$@" 'cd /home/ada; echo "mails that wait: $(mailq | grep -c someone)"; echo "ada: $(getent shadow ada | md5sum | cut -c1-12) $(id -nG ada)"; echo "her file: $(stat -c %h notes) names, $(getfattr --only-values -n user.colour notes) $(getfacl -c notes 2> /dev/null | grep www-data) $(getcap my-ping) $(stat -c "%s bytes in %b blocks" sparse)"
    echo "containers: $(docker ps --format "{{.Names}} {{.State}}" | sort | tr "\n" " ")"; echo "privileged: $(docker inspect -f "{{.HostConfig.Privileged}} {{.HostConfig.NetworkMode}} {{.HostConfig.PidMode}}" keeper watcher | tr "\n" " ")"
    echo "firewall: $(ufw status | sort | md5sum | cut -c1-12)"; echo "services: $(systemctl is-active postgresql mariadb redis-server nginx postfix docker orders tick.timer ufw | tr "\n" " ")"'; }
things old > "$O/things-old.txt"; sed 's/^/      /' "$O/things-old.txt" | tee -a "$R"; WAS=$(old cat /proc/sys/kernel/random/boot_id)

approach shop --open 80 --open 22 --pause 90; PORT=$(at 22); PORT=${PORT##*:}
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"; jq -r '.changes[]' <<< "$E" | sed 's/^/      changed: /' | tee -a "$R"
flows || fail "nobody is served during the approach"; A=$(last mariadb); B=$(last redis)
echo land >&3; E=$(event landed 300) || fail "the landing"; steps "$E"; event way_on 30 > /dev/null || fail "nobody is passed on"; wait $T || fail "touchdown did not end well"
flows 200 || fail "nobody who comes to the old address is served: $(tail -3 "$O/clients.txt")"; judge
[ "$(new 'cat /proc/sys/kernel/random/boot_id')" != "$WAS" ] || fail "that is the old server"
things new > "$O/things-new.txt"; diff "$O/things-old.txt" "$O/things-new.txt" > "$O/things.diff" && ok "the mails that wait, the users, the links, attributes and rights of files, the firewall, 9 services and 3 containers are as they were" || bad "it is not the same: $(cat "$O/things.diff")"
new 'mysql -N shop -e "select id from sales"' | sort > "$O/sales.txt"; S=$(grep '^mariadb ' "$O/ledger.txt" | cut -d' ' -f2 | sort | comm -23 - "$O/sales.txt" | wc -l)
[ "$S" = 0 ] && [ "$(last mariadb)" -gt "$A" ] && ok "MariaDB has all $(grep -c '^mariadb ' "$O/ledger.txt") rows that it confirmed on the old server" || bad "$S rows that MariaDB confirmed are gone"
V=$(new 'redis-cli get visits'); [ "$V" -ge "$(last redis)" ] && [ "$(last redis)" -gt "$B" ] && ok "Redis counts on from $V, and confirmed $(last redis) on the old server" || bad "Redis is at $V, and had confirmed $(last redis)"
get(){ street curl -s -m 5 "http://$OLD_AT:$1/"; }
[ "$(get 8080)" = "the page of old-server" ] && [ "$(get 8081)" = "from the volume" ] && ok "the web server and the container with a volume answer at the old address, though nobody named their ports" || bad "at the old address port 8080 says '$(get 8080)' and port 8081 '$(get 8081)'"
said(){ "$@" 'timeout 3 bash -c "exec 3<> /dev/tcp/127.0.0.1/9100; head -1 <&3"' 2> /dev/null; }; OUTSIDE=$(street timeout 3 bash -c "exec 3<> /dev/tcp/$OLD_AT/9100; head -1 <&3" 2> /dev/null)
[ "$(said new)" = watching ] && [ -z "$OUTSIDE" ] && ok "the container on the server's own network answers there, and the firewall still keeps others out" || bad "port 9100 says '$(said new)' on the server, and '$OUTSIDE' to others"
a=$(new 'wc -l < /var/log/ticks'); sleep 7; [ "$(new 'wc -l < /var/log/ticks')" -gt "$a" ] && ok "the timer goes on" || bad "the timer stands still"
end
