#!/usr/bin/env bash
# Opens the page before there is a server on it, and a link to it.   page.sh OUT_DIR   The link is in OUT_DIR/link/link afterwards,
# or there is OUT_DIR/link/none, and the run presses the buttons itself.
set -euo pipefail
O=$1 HERE=$(dirname "$0") PORT=8099; mkdir -p "$O/link"; echo "$(date +%s.%N) tools" >> "$O/stages.txt"
nohup python3 "$HERE/server.py" "$O" $PORT > "$O/page.txt" 2>&1 &
curl -fsSL --retry 3 -o /tmp/cloudflared https://github.com/cloudflare/cloudflared/releases/download/2026.12.2/cloudflared-linux-amd64
echo "758796d8fdea3c095a6899865e50a7a80b99d12d63a6e0e881ac14dcb1da51c2  /tmp/cloudflared" | sha256sum -c -; chmod +x /tmp/cloudflared
python3 "$HERE/tunnel.py" /tmp/cloudflared $PORT > "$O/link.txt" && mv "$O/link.txt" "$O/link/link" && exit
touch "$O/link/none"; nohup bash -c 'python3 "$1/alone.py" "$2" > "$3/alone.txt" 2> "$3/alone.err"; touch "$3/alone"' - "$HERE" $PORT "$O" > /dev/null 2>&1 &
