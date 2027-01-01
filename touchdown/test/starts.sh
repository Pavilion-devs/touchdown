#!/usr/bin/env bash
# Lands the same server again and again, and keeps what the new one wrote whenever its start was slow.   starts.sh BIN_DIR OUT_DIR SYSTEM TIMES [NUMBER]
# One landing in a thousand took half a minute longer than all others, and nothing was left that says why. NUMBER only tells jobs apart.
SYSTEM=${3:-ubuntu-24.04}; . "$(dirname "$0")/common.sh"
own_address "$SYSTEM"; old_server "$URL" virtio-blk-pci "$CARD"; shop
say "== $SYSTEM, Linux $(old uname -r), ${4:-10} times"; slow=0 stuck=0 all=
for n in $(seq "${4:-10}"); do
  N=shop$n; clients; approach "$N" --open 80 --open 22 --pause 200 > /dev/null; PORT=$(at 22); PORT=${PORT##*:}
  echo rehearse >&3; E=$(event rehearsed 500) || fail "round $n: the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "round $n: the rehearsal does not pass: $E"; up=$(of "$E" up_seconds)
  echo land >&3; E=$(event landed 200) || fail "round $n: the landing"; V=$(event way_on 30) || fail "round $n: nobody is passed on"; wait $T || fail "round $n: touchdown did not end well"; flows 200 || fail "round $n: nobody is served"
  # Why it took long is in these two, if it did.
  for late in "$(grep '"event":"rehearsed"' "$O/events.txt" | tail -1)" "$E"; do [ "$(jq .late <<< "$late")" = null ] || { slow=$((slow + 1)); cp "$O/events.txt" "$O/events-slow-$n.txt"; say "      round $n: the $(of "$late" event) one was slow. By its own clock $(jq -c '.late | [.by_its_clock, .waited_for]' <<< "$late")"; jq -r '.late.wrote[]' <<< "$late" > "$O/wrote-$n.txt"; }; done
  took=$(jq '.steps.start_ms / 1000' <<< "$E"); new 'journalctl -b -o short-monotonic --no-pager' > "$O/new-$n.txt" 2> /dev/null; grep -q "the serial port was stuck" "$O/new-$n.txt" && { stuck=$((stuck + 1)); STUCK=1; } || STUCK=
  all="$all $(printf '%.1f (%.1f)' "$took" "$up")"
  if [ -n "$STUCK" ] || [ "$(echo "$took > 8" | bc)" = 1 ]; then slow=$((slow + 1)); say "      round $n: it took $took s to start${STUCK:+, and its serial port was stuck}"; cp "$O/events.txt" "$O/events-slow-$n.txt"; else rm "$O/new-$n.txt"; fi
  sudo pkill -f test/client.py; judge > /dev/null; [ -z "$BAD" ] || fail "round $n: the orders: $(tail -1 "$R")"
  M=$(of "$E" machine); vx machine stop "$M" --force --wait > /dev/null; vx machine remove "$M" --disks all > /dev/null; tm settle "root@$OLD_AT" --name "$N" --take-back > "$O/back.txt" 2>&1 || fail "round $n: it cannot be taken back: $(cat "$O/back.txt")"
done
say "      seconds that the new server took to start, and in the rehearsal before:$all"
[ "$slow" = 0 ] && ok "none of ${4:-10} starts took more than 8 s" || say "      $slow of ${4:-10} starts took more than 8 s, or had a serial port that was stuck ($stuck)"
end
