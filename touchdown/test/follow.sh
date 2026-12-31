#!/usr/bin/env bash
# Lands a server on real Virtax whose new one starts before the landing, and has its database follow the old one's.   follow.sh BIN_DIR OUT_DIR SYSTEM
# Eight visitors order without a pause. Before the landing a file changes, and that is noticed.
SYSTEM=${3:-debian-12}; . "$(dirname "$0")/common.sh"
own_address "$SYSTEM"; old_server "$URL" virtio-blk-pci "$CARD"; shop
# One that starts with whatever a start goes for, by no other name than that, and wants to write to the database. And the database
# listens at the old address, which the new server has as one of its own.
old "AT=$OLD_AT bash -s" > "$O/early.txt" 2>&1 << 'END' || fail "the service that starts early: $(tail -2 "$O/early.txt")"
  set -e; cd /; for conf in /etc/postgresql/*/main/postgresql.conf; do echo "listen_addresses = 'localhost, $AT'" >> $conf; done
  systemctl restart postgresql; for _ in $(seq 100); do sleep .1; pg_isready -q -h "$AT" && break; done
  su postgres -c "psql -qc 'create table starts (at timestamptz default now())'"
  printf '[Unit]\nAfter=postgresql.service\n[Service]\nType=oneshot\nRemainAfterExit=yes\nUser=postgres\nExecStart=/usr/bin/psql -qc "insert into starts default values"\n[Install]\nWantedBy=default.target\n' > /etc/systemd/system/early.service
  systemctl enable -q --now early; systemctl restart orders; sync
END
clients
say "== $SYSTEM, Linux $(old uname -r), PostgreSQL $(old 'ls /usr/lib/postgresql')"
follows(){ E=$(event "$1" "$2" "${3:-1}") || fail "no $1: $(tail -3 "$O/events.txt")"; }
RULES="{ nft list ruleset; iptables-save; } 2> /dev/null | grep -q 'port 5432' && echo 1 || echo 0"
slots(){ old "cd /; su postgres -c \"psql -qAtc 'select count(*) from pg_replication_slots'\""; }
approach shop --open 80 --open 22 --pause 60 --follow; PORT=$(at 22); PORT=${PORT##*:}
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"; t=$(now)
follows following 200; ok "$(since "$t") s after the rehearsal the new server's database follows"; [ "$(slots)" = 1 ] && ok "the old one keeps its log for it" || bad "the old one has $(slots) slots"

echo 'a note' | old 'cat > /srv/note'; follows not_following 30; grep -q /srv/note <<< "$E" && ok "a file changed on the old server, and that is noticed: $(of "$E" why)" || fail "why it no longer follows: $E"
sleep 2; [ "$(slots)" = 0 ] && ok "the old one keeps nothing for it any more" || bad "the old one still has $(slots) slots"
echo rehearse >&3; E=$(event rehearsed 500 2) || fail "the second rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the second rehearsal does not pass: $E"; follows following 200 2; sleep 3
flows || fail "nobody is served while the new one follows"

t=$(now); echo land >&3; E=$(event landed 200) || fail "the landing"; say "      over $(since "$t") s after the word for it"; steps "$E"; [ "$(of "$E" steps.take_over_ms)" != null ] && ok "the database that followed took over" || bad "it landed the other way: $(grep not_following "$O/events.txt" | tail -1)"
V=$(event way_on 30) || fail "nobody is passed on: $(grep no_way_on "$O/events.txt")"; wait $T || fail "touchdown did not end well"
flows 200 || fail "nobody who comes to the old address is served: $(tail -3 "$O/clients.txt")"; ok "visitors go on by the old address, and the longest wait was $(w=$(grep "^# waited" "$O/clients.txt" | cut -d' ' -f3 | sort -n | tail -1); echo "${w:-less than 1}") s"
sleep 5; judge; new "systemctl show --property=Id,InactiveExitTimestampMonotonic,ActiveEnterTimestampMonotonic '*'; journalctl -b -o short-monotonic --no-pager | tail -400" > "$O/started.txt"
# It tidies up once it has said six times how it is, which takes twelve seconds.
S=$(new 'for _ in $(seq 60); do [ -e /etc/systemd/system/touchdown-follow.target ] || break; sleep .5; done; systemctl is-active multi-user.target; cd /; su postgres -c "psql -qAtc \"select pg_is_in_recovery()\""; ls -d /etc/systemd/system/touchdown-follow* /etc/touchdown/follow.json /run/touchdown-follow /var/lib/postgresql/*/main/standby.signal 2> /dev/null; cat /srv/note'); [ "$S" = $'active\nf\na note' ] && ok "the new server started all it has, and nothing of the following is left on it" || bad "the new server: $S"
S=$(new "systemctl is-active early; cd /; su postgres -c \"psql -qAtc 'select count(*) from starts'\"; ss -Hltn 'sport = :5432' | grep -c '$OLD_AT:'; systemctl is-active default.target; $RULES"); [ "$S" = $'active\n2\n1\nactive\n1' ] && ok "what starts with the default target started once and with the whole system, and the database listens at the old address, where people are led to" || bad "what starts with the default target: $S"
N=$(new "cd /; su postgres -c \"psql -qAtc 'select max(id) - count(*) from orders'\""); say "      numbers of orders that nobody got: $N"
new 'systemctl reboot' 2> /dev/null; sleep 5; flows 1200 && [ "$(new "$RULES")" = 1 ] && ok "after another start it serves as before" || fail "after another start nobody is served"; judge
end
