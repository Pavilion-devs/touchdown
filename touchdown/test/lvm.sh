#!/usr/bin/env bash
# Lands a server that Ubuntu's own installer made, which puts everything on LVM.   lvm.sh BIN_DIR OUT_DIR
# Its root was made larger later on and lies in two pieces, and it has a second volume. A snapshot and an encrypted volume are refused at
# the start, and so is a landing after the volumes changed.
. "$(dirname "$0")/common.sh"
own_address ubuntu-24.04-lvm; old_server "$URL" virtio-blk-pci "$CARD"; shop
ROOT=$(old findmnt -no SOURCE /); [[ $ROOT == /dev/mapper/* ]] || fail "the server's root is $ROOT, which is not a volume"
old "set -e; lvcreate -qqy -L 64M -n data ubuntu-vg; mkfs.ext4 -q /dev/ubuntu-vg/data; mkdir /data; echo '/dev/ubuntu-vg/data /data ext4 defaults 0 2' >> /etc/fstab; mount /data; echo here > /data/file; lvextend -qqy -L +512M $ROOT; resize2fs $ROOT; sync" > "$O/volumes.txt" 2>&1 || fail "making volumes: $(tail -2 "$O/volumes.txt")"
[ "$(old "dmsetup table $ROOT" | wc -l)" = 2 ] || fail "the root is not in two pieces"; old lsblk | sed 's/^/      /' | tee -a "$R"
refused(){ # what it is, and what has to be said of it
  local s; s=$(tm check root@$OLD_AT 2>&1) && { bad "$1 is not refused: $s"; return; }
  [[ $s == *"$2"* ]] && ok "$1 is refused: $(tail -1 <<< "$s" | jq -r '.why // .' 2> /dev/null || tail -1 <<< "$s")" || bad "$1 is refused with other words: $s"; }

say "== what cannot be moved"
old 'lvcreate -qqy -s -L 64M -n before ubuntu-vg/data' > /dev/null 2>&1 || fail "a snapshot"; refused "a volume with a snapshot" "only plain ones can be moved"; old 'lvremove -qqy ubuntu-vg/before' > /dev/null 2>&1
old 'set -e; lvcreate -qqy -L 64M -n secret ubuntu-vg; echo word | cryptsetup luksFormat -q /dev/ubuntu-vg/secret -; echo word | cryptsetup open --key-file - /dev/ubuntu-vg/secret hidden' > "$O/secret.txt" 2>&1 || fail "an encrypted volume: $(tail -3 "$O/secret.txt")"
refused "an encrypted volume" "hidden is encrypted"; old 'cryptsetup close hidden; lvremove -qqy ubuntu-vg/secret' > /dev/null 2>&1
S=$(tm check root@$OLD_AT) && ok "without both it can be moved" || fail "it cannot be moved: $S"

say "== the landing"; clients
approach shop --open 80 --open 22 --pause 60; PORT=$(at 22); PORT=${PORT##*:}
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"; say "      rehearsed: up $(printf %.1f "$(of "$E" up_seconds)") s after the copy got its disk"; jq -r '.changes[]' <<< "$E" | sed 's/^/      changed: /' | tee -a "$R"
old 'lvcreate -qqy -L 64M -n later ubuntu-vg' > /dev/null 2>&1 || fail "one more volume"
echo land >&3; E=$(event went_around 120) || fail "it lands though the volumes changed: $(tail -1 "$O/events.txt")"; [[ $E == *"volumes of LVM changed"* ]] && ok "after the volumes changed it does not land: $(of "$E" why)" || bad "it does not land for another reason: $E"
flows || fail "nobody is served after that"; old 'lvremove -qqy ubuntu-vg/later' > /dev/null 2>&1
echo land >&3; E=$(event landed 200) || fail "the landing"; steps "$E"; event way_on 30 > /dev/null || fail "nobody is passed on"; wait $T || fail "touchdown did not end well"
flows 200 || fail "nobody is served by the new server: $(tail -3 "$O/clients.txt")"; judge
same(){ [ "$(new findmnt -no SOURCE /)" = "$ROOT" ] && [ "$(new cat /data/file)" = here ] && [ "$(new 'lvs --noheadings -o lv_name,lv_active ubuntu-vg' | xargs)" = "data active ubuntu-lv active" ] && ok "$1" || bad "not so: $1: $(new 'lsblk; lvs; findmnt / /data' 2>&1)"; }
same "the new server has both volumes under their names, and LVM knows them"; new lsblk | sed 's/^/      /' | tee -a "$R"
new 'lvcreate -qqy -L 64M -n more ubuntu-vg && lvremove -qqy ubuntu-vg/more' > /dev/null 2>&1 && ok "it can make new ones, too" || bad "it cannot make a new volume"
WAS=$(new cat /proc/sys/kernel/random/boot_id); new 'systemctl reboot' 2> /dev/null; for _ in $(seq 120); do sleep 1; IS=$(new cat /proc/sys/kernel/random/boot_id 2> /dev/null) && [ "$IS" != "$WAS" ] && break; done
[ -n "$IS" ] && [ "$IS" != "$WAS" ] && flows 400 && same "and after a restart, where LVM finds them by itself" || fail "it does not come back after a restart"
end
