#!/usr/bin/env bash
# Nobody gets the image that our machines on Virtax start from, as when Docker Hub refuses after many downloads. Touchdown has to say so
# soon, leave nothing behind, and go through with an image from another registry.   refused.sh BIN_DIR OUT_DIR
. "$(dirname "$0")/common.sh"
CARD="user,model=virtio-net-pci,hostfwd=tcp:203.0.113.2:2222-:22"; NOBODY=203.0.114.9 # Virtax asks only public addresses, and this one is refused below
again(){ sudo sed -i "/^$NOBODY /d" /etc/hosts; sudo iptables -D OUTPUT -d $NOBODY -j REJECT 2> /dev/null; }
refuse(){ echo "$NOBODY index.docker.io registry-1.docker.io auth.docker.io docker.io $*" | sudo tee -a /etc/hosts > /dev/null; sudo iptables -I OUTPUT -d $NOBODY -j REJECT; }
trap "again; $(trap -p EXIT | sed "s/^trap -- '//; s/' EXIT\$//")" EXIT
old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 virtio-blk-pci "$CARD"; orders; refuse

t=$(now); timeout 150 "$BIN/touchdown" approach "root@$OLD_AT" --name refused --ssh "ssh $KEY -p $OLD_PORT" --from "$FROM/32" --parts "$BIN" < /dev/null > "$O/refused.txt" 2>&1; end=$?; took=$(since "$t")
grep -q "does not get the image docker.io/library/busybox:1.37: .*refused.*--image" "$O/refused.txt" && [ "${took%.*}" -ge 55 ] && [ "${took%.*}" -le 90 ] && ok "it gave up after $took s, and told why" || bad "after $took s it ended with $end: $(tail -3 "$O/refused.txt")"
[ "$(left refused)" = 0 ] && ok "nothing is left on Virtax" || bad "$(left refused) things are left on Virtax"
[ -z "$(traces)" ] && moving && ok "nothing is left on the old server, which serves" || bad "the old server is not as before: $(traces)"

t=$(now); approach elsewhere --image mirror.gcr.io/library/busybox:1.37 && ok "with an image from another registry the copy was made, while Docker Hub still refused"
# The first rehearsal needs a machine too, and has to get over it when that one cannot be made.
# Virtax 0.1.29 keeps a registry's answer for 5 minutes, and until then it makes a disk without asking again. Before that version, 2 minutes were
# enough, and half a minute was not, maybe because of a connection from before.
again; refuse mirror.gcr.io; took=$(since "$t"); [ "${took%.*}" -ge 330 ] || sleep $((330 - ${took%.*})); echo rehearse >&3; E=$(event rehearsed 200); [ "$(of "$E" passed)" = false ] && grep -q "does not get the image mirror.gcr.io" <<< "$E" && ok "when that one refused as well, the rehearsal told why" || bad "the rehearsal without an image: $E"
kill -0 $T && moving && ok "the move went on, and the old server served" || bad "the move ended, or the old server does not serve"
again; echo rehearse >&3; E=$(event rehearsed 500 2) && [ "$(of "$E" passed)" = true ] && ok "and once it answered again, the next rehearsal passed" || bad "the rehearsal: $E"
echo stop >&3; event removed 60 > /dev/null || bad "it does not clean up"; [ "$(left elsewhere)" = 0 ] || bad "$(left elsewhere) things are left on Virtax"; end
