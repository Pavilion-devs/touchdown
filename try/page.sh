#!/usr/bin/env bash
# Opens the page before there is a server on it, and a way to it from the internet: a tunnel that Cloudflare gives to anybody, without an
# account, under its terms (https://www.cloudflare.com/website-terms/).   page.sh OUT_DIR   Writes the link to OUT_DIR/link/link
set -euo pipefail
O=$1 HERE=$(dirname "$0") PORT=8099; mkdir -p "$O/link"; echo "$(date +%s.%N) tools" >> "$O/stages.txt"
nohup python3 "$HERE/server.py" "$O" $PORT > "$O/page.txt" 2>&1 &
TUNNEL=https://github.com/cloudflare/cloudflared/releases/download/2026.12.2/cloudflared-linux-amd64
curl -fsSL --retry 3 -o /tmp/cloudflared "$TUNNEL"; echo "758796d8fdea3c095a6899865e50a7a80b99d12d63a6e0e881ac14dcb1da51c2  /tmp/cloudflared" | sha256sum -c -; chmod +x /tmp/cloudflared
# It sometimes gets no link, or one that leads nowhere.
for try in 1 2 3 4; do
  nohup /tmp/cloudflared tunnel --no-autoupdate --url http://127.0.0.1:$PORT > /tmp/tunnel.txt 2>&1 & T=$!
  for _ in $(seq 45); do sleep 1; LINK=$(grep -o 'https://[a-z0-9-]*\.trycloudflare\.com' /tmp/tunnel.txt | head -1) || true; [ -z "$LINK" ] || break; done
  if [ -n "$LINK" ]; then
    # Asked for too soon, a name that is not there yet is taken for one that does not exist, for minutes.
    sleep 5; for _ in $(seq 20); do sleep 2; curl -fsS -m 5 --doh-url https://1.1.1.1/dns-query -o /dev/null "$LINK/" 2> /dev/null && { echo "$LINK" > "$O/link/link"; echo "the page is open"; exit; }; done
  fi
  kill $T || true; echo "no link at try $try${LINK:+, as $LINK does not answer}"; grep -E "ERR|WRN|failed|rror" /tmp/tunnel.txt | cut -c1-300 | tail -5; sleep 5
done
exit 1
