#!/usr/bin/env bash
# Opens the page before there is a server on it, and a way to it from the internet: a tunnel that Cloudflare gives to anybody, without an
# account, under its terms (https://www.cloudflare.com/website-terms/).   page.sh OUT_DIR   Writes the link to OUT_DIR/link/link
set -euo pipefail
O=$1 HERE=$(dirname "$0") PORT=8099; mkdir -p "$O/link"; echo "$(date +%s.%N) tools" >> "$O/stages.txt"
nohup python3 "$HERE/server.py" "$O" $PORT > "$O/page.txt" 2>&1 &
TUNNEL=https://github.com/cloudflare/cloudflared/releases/download/2026.12.2/cloudflared-linux-amd64
curl -fsSL --retry 3 -o /tmp/cloudflared "$TUNNEL"; echo "758796d8fdea3c095a6899865e50a7a80b99d12d63a6e0e881ac14dcb1da51c2  /tmp/cloudflared" | sha256sum -c -; chmod +x /tmp/cloudflared
# The name in the link does not exist at once, but 30 to 50 seconds later. Whoever asks for it before that is told for a minute that there
# is none, also when there is one by then. So nobody gets the link before it is there, and each of the two that are asked here has a rest.
there(){ curl -fsS -m 5 --doh-url "https://$1/dns-query" -o /dev/null "$LINK/" 2> /dev/null; }
for try in 1 2 3; do
  nohup /tmp/cloudflared tunnel --no-autoupdate --url http://127.0.0.1:$PORT > /tmp/tunnel.txt 2>&1 & T=$!
  for _ in $(seq 30); do sleep 1; LINK=$(grep -o 'https://[a-z0-9-]*\.trycloudflare\.com' /tmp/tunnel.txt | head -1) || true; [ -z "$LINK" ] || break; done
  if [ -n "$LINK" ]; then
    sleep 36; for who in 8.8.8.8 1.1.1.1 8.8.8.8 1.1.1.1 8.8.8.8 1.1.1.1; do there $who && { echo "$LINK" > "$O/link/link"; echo "the page is open, after $SECONDS s"; exit; }; sleep $([ $who = 8.8.8.8 ] && echo 14 || echo 52); done
  fi
  kill $T || true; echo "no link at try $try${LINK:+, as $LINK does not answer}"; grep -E "ERR|rror" /tmp/tunnel.txt | cut -c1-300 | tail -5; sleep 5
done
exit 1
