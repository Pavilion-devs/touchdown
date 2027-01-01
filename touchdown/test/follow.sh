#!/usr/bin/env bash
# Lands a server on real Virtax whose new one starts before the landing, and has its database follow the old one's.   follow.sh BIN_DIR OUT_DIR SYSTEM [busy|early|late]
# Eight visitors order without a pause. Before the landing a file changes, and that is noticed.
# With `busy` the old database writes some 20 MB to its log each second meanwhile, until the end. With `early` the shop
# runs on the new server before the landing too. With `late` nobody comes by SSH for more than a minute before the landing, and then
# Ubuntu writes down anew what it greets a login with, as Touchdown comes for its last look.
SYSTEM=${3:-debian-12}; . "$(dirname "$0")/common.sh"
own_address "$SYSTEM"; old_server "$URL" virtio-blk-pci "$CARD"; shop
# One that starts with whatever a start goes for, by no other name than that, and wants to write to the database. And the database
# listens at the old address, which the new server has as one of its own.
old "AT=$OLD_AT bash -s" > "$O/early.txt" 2>&1 << 'END' || fail "the service that starts early: $(tail -2 "$O/early.txt")"
  set -e; cd /; for conf in /etc/postgresql/*/main/postgresql.conf; do echo "listen_addresses = 'localhost, $AT'" >> $conf; done
  # It was brought back from a backup once, so its log has a second beginning.
  systemctl stop postgresql; for data in /var/lib/postgresql/*/main; do install -o postgres -g postgres -m 600 /dev/null $data/standby.signal; done
  systemctl start postgresql; for _ in $(seq 100); do sleep .1; pg_isready -q -h "$AT" && break; done
  su postgres -c "psql -qAtc 'select pg_promote()' -c checkpoint"; [ "$(su postgres -c "psql -qAtc 'select timeline_id from pg_control_checkpoint()'")" = 2 ]
  su postgres -c "psql -qc 'create table starts (at timestamptz default now())'"
  printf '[Unit]\nAfter=postgresql.service\n[Service]\nType=oneshot\nRemainAfterExit=yes\nUser=postgres\nExecStart=/usr/bin/psql -qc "insert into starts default values"\n[Install]\nWantedBy=default.target\n' > /etc/systemd/system/early.service
  systemctl enable -q --now early; systemctl restart orders; sync
END
[ "${4:-}" != busy ] || old 'bash -s' << 'END' || fail "the service that writes much"
  set -e; cd /; su postgres -c "psql -qc 'create table junk (what text)'"
  cat > /usr/local/bin/junk << 'JUNK'
while psql -qc "truncate junk" -c "insert into junk select repeat(md5(i::text), 30) from generate_series(1, 4000) i"; do sleep .15; done
JUNK
  printf "[Unit]\nAfter=postgresql.service\n[Service]\nUser=postgres\nExecStart=/bin/bash /usr/local/bin/junk\nRestart=always\n[Install]\nWantedBy=multi-user.target\n" > /etc/systemd/system/junk.service; systemctl enable -q --now junk
END
sql(){ echo "$1" | old 'cd /; su postgres -c "psql -qAt"'; }
clients
say "== $SYSTEM${4:+, $4}, Linux $(old uname -r), PostgreSQL $(old 'ls /usr/lib/postgresql')"
follows(){ E=$(event "$1" "$2" "${3:-1}") || fail "no $1: $(tail -3 "$O/events.txt")"; }
RULES="{ nft list ruleset; iptables-save; } 2> /dev/null | grep -q 'port 5432' && echo 1 || echo 0"
slots(){ sql 'select count(*) from pg_replication_slots'; }
approach shop --open 80 --open 22 --pause 60 --follow $([ "${4:-}" != early ] || echo --early orders); PORT=$(at 22); PORT=${PORT##*:}
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"
# This comes as the copy of the server that is to follow is being cut, or just after that.
echo rehearse >&3; E=$(event rehearsed 500 2) || fail "the second rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the second rehearsal does not pass: $E"; t=$(now)
grep -q '"event":"ignored"' "$O/events.txt" && bad "an order was ignored" || ok "an order that comes while the copy of the new server is cut is done after that"
follows following 200; ok "$(since "$t") s after the rehearsal the new server's database follows"; [ "$(slots)" = 1 ] && ok "the old one keeps its log for it" || bad "the old one has $(slots) slots"

if [ "${4:-}" != late ]; then
  echo 'a note' | old 'cat > /srv/note'; follows not_following 30; grep -q /srv/note <<< "$E" && ok "a file changed on the old server, and that is noticed: $(of "$E" why)" || fail "why it no longer follows: $E"
else
  # A slot for replication is made in no log, so the new server would know nothing of it.
  sql "select pg_create_physical_replication_slot('theirs', true)" > /dev/null; follows not_following 30; sql "select pg_drop_replication_slot('theirs')" > /dev/null
  echo 'a note' | old 'cat > /srv/note'
  grep -q pg_replslot/theirs <<< "$E" && ok "somebody else's slot for replication is noticed: $(of "$E" why)" || fail "why it no longer follows: $E"
  # Somebody makes a copy of the database as it tries again, and is done a while later.
  old 'install -d -o postgres /tmp/theirs; systemd-run -q --uid=postgres --unit=theirs pg_receivewal -D /tmp/theirs'; follows not_following 60 2; old 'systemctl stop theirs'
  grep -q "others follow this PostgreSQL already" <<< "$E" && ok "who follows without a slot is noticed: $(of "$E" why)" || fail "why it does not follow: $E"
fi
sleep 2; [ "$(slots)" = 0 ] && ok "the old one keeps nothing for it any more" || bad "the old one still has $(slots) slots"
follows following 200 2; [ "$(slots)" = 1 ] && ok "after a while it tries again by itself, with a new copy" || bad "the old one has $(slots) slots"; sleep 3
flows || fail "nobody is served while the new one follows"

[ "${4:-}" != busy ] || { log(){ sql "select pg_wal_lsn_diff(pg_current_wal_lsn(), '0/0')::bigint"; }; A=$(log); sleep 3; B=$(log); say "      the log of the old database grows by some $(((B - A) / 3000000)) MB a second"; }
[ "${4:-}" != late ] || { N=$(grep -c '"event":"not_following"' "$O/events.txt"); sleep 70; }
t=$(now); echo land >&3; E=$(event landed 200) || fail "the landing"; say "      over $(since "$t") s after the word for it"; steps "$E"; say "      after the start of all else its ports were open and all was there after: $(jq -c .fitting <<< "$E") s"; [ "$(of "$E" steps.take_over_ms)" != null ] && ok "the database that followed took over" || bad "it landed the other way: $(grep not_following "$O/events.txt" | tail -1)"
[ "${4:-}" != late ] || { [ "$(grep -c '"event":"not_following"' "$O/events.txt")" = "$N" ] && ok "a login after more than a minute without one keeps nothing from following" || bad "$(grep '"event":"not_following"' "$O/events.txt" | tail -1)"; }
V=$(event way_on 30) || fail "nobody is passed on: $(grep no_way_on "$O/events.txt")"; wait $T || fail "touchdown did not end well"
flows 200 || fail "nobody who comes to the old address is served: $(tail -3 "$O/clients.txt")"; ok "visitors go on by the old address, and the longest wait was $(w=$(grep "^# waited" "$O/clients.txt" | cut -d' ' -f3 | sort -n | tail -1); echo "${w:-less than 1}") s"
sleep 5; judge; new "systemctl show --property=Id,InactiveExitTimestampMonotonic,ActiveEnterTimestampMonotonic '*'; journalctl -b -o short-monotonic --no-pager | tail -400" > "$O/started.txt"
[ "${4:-}" != early ] || { N=$(new 'for unit in orders early; do systemctl show --value -p ActiveEnterTimestampMonotonic $unit; done' | xargs); [ "${N% *}" -gt 0 ] && [ $((${N#* } - ${N% *})) -gt 1000000 ] && ok "the shop ran on the new server $(((${N#* } - ${N% *}) / 1000000)) s before the landing" || bad "when the shop and the rest started: $N"; }
# It tidies up once it has said six times how it is, which takes twelve seconds.
S=$(new 'for _ in $(seq 60); do [ -e /etc/systemd/system/touchdown-follow.target ] || break; sleep .5; done; systemctl is-active multi-user.target; cd /; su postgres -c "psql -qAtc \"select pg_is_in_recovery()\""; ls -d /etc/systemd/system/touchdown-follow* /etc/touchdown/follow.json /run/touchdown-follow /var/lib/postgresql/*/main/standby.signal 2> /dev/null; cat /srv/note'); [ "$S" = $'active\nf\na note' ] && ok "the new server started all it has, and nothing of the following is left on it" || bad "the new server: $S"
S=$(new "systemctl is-active early; cd /; su postgres -c \"psql -qAtc 'select count(*) from starts'\"; ss -Hltn 'sport = :5432' | grep -c '$OLD_AT:'; systemctl is-active default.target; $RULES"); [ "$S" = $'active\n2\n1\nactive\n1' ] && ok "what starts with the default target started once and with the whole system, and the database listens at the old address, where people are led to" || bad "what starts with the default target: $S"
N=$(new "cd /; su postgres -c \"psql -qAtc 'select max(id) - count(*) from orders'\""); say "      numbers of orders that nobody got: $N"
new 'systemctl reboot' 2> /dev/null; sleep 5; flows 1200 && [ "$(new "$RULES")" = 1 ] && ok "after another start it serves as before" || fail "after another start nobody is served"; judge
end
