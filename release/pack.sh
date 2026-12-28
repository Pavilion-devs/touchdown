#!/usr/bin/env bash
# Makes the download out of programs that were built, with every licence that belongs to it.   pack.sh PROGRAMS OUT TARGET [+TOOLCHAIN]
# With MAC=PROGRAM, the touchdown that was built for Macs with an Apple processor, there is a download for these too: only that program differs, as
# the others run on servers. In OUT there are touchdown.tar.gz, its hash, and the source of the GRUB in the boot disk, as its licence asks for. Needs what fitter/boot/make.sh needs.
set -euo pipefail
P=$(realpath "$1"); mkdir -p "$2"; O=$(realpath "$2"); TARGET=$3; shift 3; cd "$(dirname "$0")/.."; W=$(mktemp -d); trap 'rm -rf "$W"' EXIT; mkdir "$W/touchdown"
for part in touchdown touchdown-agent touchdown-receiver touchdown-fitter; do strip -o "$W/touchdown/$part" "$P/$part"; done
bash fitter/boot/make.sh "$W/touchdown/touchdown-boot.img"
cp LICENSE NOTICE README.md /usr/share/common-licenses/GPL-3 "$W/touchdown/"; python3 release/licenses.py "$TARGET" "$@" > "$W/touchdown/LICENSES.txt"
{ printf '%0.s=' {1..100}; printf '\n- musl\n\n'; cat /usr/share/doc/musl/copyright; } >> "$W/touchdown/LICENSES.txt"
pack(){ tar -C "$W" --sort=name --owner 0 --group 0 -czf "$O/$1" touchdown; (cd "$O"; sha256sum "$1" | tee "$1.sha256"; tar tvzf "$1"); }
pack touchdown.tar.gz; cp release/install.sh "$O/"
if [ -n "${MAC:-}" ]; then
  install -m 755 "$MAC" "$W/touchdown/touchdown"
  { printf '%0.s=' {1..100}; printf '\nFor touchdown on a Mac:\n\n'; python3 release/licenses.py aarch64-apple-darwin "$@"; } >> "$W/touchdown/LICENSES.txt"; pack touchdown-mac.tar.gz
fi
# Exactly the source of the package that is installed here. With lists of its own, so nothing changes on this computer.
grub=$(dpkg-query -W -f '${source:Package}=${source:Version}' grub-efi-amd64-bin); . /etc/os-release; mkdir -p "$W/lists/partial" "$W/grub-source"
printf 'deb-src http://archive.ubuntu.com/ubuntu %s main universe\n' "$VERSION_CODENAME" "$VERSION_CODENAME-updates" "$VERSION_CODENAME-security" > "$W/sources.list"
get() { apt-get -qq -o "Dir::State::lists=$W/lists" -o "Dir::Etc::sourcelist=$W/sources.list" -o Dir::Etc::sourceparts=- -o "Dir::Cache=$W" -o Acquire::Retries=3 -o APT::Sandbox::User= "$@"; }
get update; (cd "$W/grub-source" && get source --download-only "$grub"); [ "$(ls "$W/grub-source"/*.dsc | wc -l)" = 1 ]; tar -C "$W" --owner 0 --group 0 -cf "$O/grub-source.tar" grub-source
tar tvf "$O/grub-source.tar"
