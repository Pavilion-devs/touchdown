#!/bin/sh
# Installs Touchdown for you alone, or renews it:   curl -fsSL https://usetouchdown.xyz/install.sh | sh
# It goes to ~/.local/share/touchdown, with a link in ~/.local/bin. Nothing else is changed, and nobody's password is needed.
# TOUCHDOWN_VERSION=v0.1.0 takes that version and not the newest. TOUCHDOWN_FROM=URL takes the files from another place.
set -eu
SOURCE=https://github.com/Pavilion-devs/touchdown/releases

stop() { echo "touchdown was not installed: $*" >&2; exit 1; }
# Never by anything but HTTPS, also when it is sent on to elsewhere, unless you name another place yourself.
fetch() { curl -fsSL --proto "$BY" --retry 3 --connect-timeout 15 "$@"; }
BY='=https'; [ -z "${TOUCHDOWN_FROM:-}" ] || BY='=https,http,file'

# All in a function, so that nothing runs if only half of this arrives.
main() {
  [ -n "${HOME:-}" ] || stop "HOME is not set"
  # The files would belong to root, and you could not renew them.
  [ "$(id -u)" != 0 ] || [ -z "${SUDO_USER:-}" ] || stop "it is for you alone, so run it without sudo"
  for tool in curl tar mktemp; do command -v $tool > /dev/null || stop "it needs $tool"; done
  if command -v sha256sum > /dev/null; then hash=sha256sum; elif command -v shasum > /dev/null; then hash='shasum -a 256'; else stop "it needs sha256sum"; fi
  case $(uname -s)-$(uname -m) in
    Linux-x86_64) file=touchdown.tar.gz ;;
    Darwin-arm64) file=touchdown-mac.tar.gz ;;
    Darwin-x86_64) [ "$(/usr/sbin/sysctl -n sysctl.proc_translated 2> /dev/null)" = 1 ] || stop "there is none for Macs with an Intel processor"
      file=touchdown-mac.tar.gz ;;
    *) stop "there is none for $(uname -s) on $(uname -m), only for Linux on x86-64 and for Macs with an Apple processor" ;;
  esac
  if [ -n "${TOUCHDOWN_FROM:-}" ]; then
    from=$TOUCHDOWN_FROM version=${TOUCHDOWN_VERSION:-local}
  else
    # The newest is looked up once, so that the archive and its hash are of the same version.
    version=${TOUCHDOWN_VERSION:-}
    if [ -z "$version" ]; then
      at=$(fetch -o /dev/null -w '%{url_effective}' "$SOURCE/latest") || at=
      case $at in "$SOURCE/tag/"*) version=${at#"$SOURCE/tag/"} ;; esac
    fi
    from=$SOURCE/download/$version
  fi
  case $version in "" | .* | -* | *[!A-Za-z0-9.-]*) stop "no version was found at $SOURCE" ;; esac

  data=$HOME/.local/share/touchdown bin=$HOME/.local/bin
  before=$(readlink "$bin/touchdown" 2> /dev/null) || before=
  case $before in *..*) stop "$bin/touchdown leads elsewhere" ;; "$data/"*/touchdown) ;; *) [ ! -e "$bin/touchdown" ] && [ ! -L "$bin/touchdown" ] || stop "$bin/touchdown is there, and not from here" ;; esac
  [ ! -L "$data" ] || stop "$data is a link to elsewhere"
  mkdir -p "$data" "$bin"
  new=$(mktemp -d "$data/new.XXXXXX")
  link=
  trap 'rm -rf "$new"; [ -z "$link" ] || rm -rf "$link"' EXIT; trap 'exit 1' HUP INT TERM
  echo "Downloading Touchdown $version"
  fetch -o "$new/$file" "$from/$file" || stop "$from/$file could not be downloaded"
  fetch -o "$new/$file.sha256" "$from/$file.sha256" || stop "the hash of $file could not be downloaded"
  got=$($hash < "$new/$file")
  [ "${got%% *}" = "$(cut -d ' ' -f 1 "$new/$file.sha256")" ] || stop "$file is not what its hash says. Try again"
  tar -xzf "$new/$file" -C "$new" || stop "$file could not be unpacked"
  XDG_STATE_HOME=$new "$new/touchdown/touchdown" moves > /dev/null || stop "it does not run on this computer"

  # Each gets a folder of its own, and then one step changes the link. A move that goes on, or an agent, may still need the one before.
  to=$(mktemp -d "$data/$version.XXXXXX"); chmod 755 "$to"
  mv "$new/touchdown/"* "$to/"
  link=$(mktemp -d "$bin/.touchdown.XXXXXX")
  ln -s "$to/touchdown" "$link/touchdown" && mv -f "$link/touchdown" "$bin/" || { rm -rf "$to"; stop "$bin/touchdown could not be made"; }
  for old in "$data"/*; do
    case $old in "$to" | "${before%/*}" | "$data"/new.*) continue ;; esac
    # Only what is surely from here.
    if [ ! -L "$old" ] && [ -f "$old/touchdown-agent" ] && [ -f "$old/touchdown-boot.img" ]; then rm -rf "$old"; fi
  done

  echo "Installed: $bin/touchdown"
  case :$PATH: in *:"$bin":*) ;; *) printf '\nYour shell does not look there yet. Add this line to its profile:\n  export PATH="$HOME/.local/bin:$PATH"\n' ;; esac
  printf '\nSay where your cluster is:\n  export VIRTAX_API=... VIRTAX_API_KEY=...\n\nAsk whether a server can move, which changes nothing on it:\n  touchdown check root@old.example.com\n'
  cluster='VIRTAX_API="$VIRTAX_API" %s VIRTAX_API_KEY="$VIRTAX_API_KEY" -- touchdown mcp\n'
  printf "\nOr have your coding agent do it, Claude Code or Codex:\n  claude mcp add touchdown -e $cluster  codex mcp add touchdown --env $cluster" -e --env
  printf '\nHow it goes on: https://usetouchdown.xyz/docs/\n'
}
main "$@"
