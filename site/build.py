"""Puts the pages together into `out`, which any web server can serve as it is.   build.py"""
import html
import json
import pathlib
import re
import shutil

HERE = pathlib.Path(__file__).parent
OUT, SITE = HERE / "out", "https://usetouchdown.xyz"
OPEN = False  # whether everyone can read the code and get the download. Until then the pages say that they can't, and link to neither
MENU = [("replay", "Replay"), ("tests", "Tests"), ("architecture", "Architecture"), ("docs", "Docs")]
MARK = '<svg width="38" height="38" viewBox="0 0 38 38" aria-hidden="true"><rect width="38" height="38" rx="11" fill="#2b2f2f"/><path d="M7 28h24" stroke="#d4ee24" stroke-width="3" stroke-linecap="round" stroke-dasharray="5.500 4.500"/><path d="M8 9.500l4 .6 3 4 11.500 3.200a3 3 0 0 1-1.300 5.800L11 19.500a3 3 0 0 1-2-2Z" fill="#fff"/></svg>'
COPY = '<svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.700" aria-hidden="true"><rect x="5.500" y="5.500" width="8.500" height="8.500" rx="2"/><path d="M10.500 5.500V4a2 2 0 0 0-2-2H4a2 2 0 0 0-2 2v4.500a2 2 0 0 0 2 2h1.500"/></svg>'


def usage():
    """What `touchdown` says of itself, from its source."""
    return html.escape(re.search(r'const USAGE: &str = "(.*?)";', (HERE.parent / "touchdown/src/main.rs").read_text(), re.S)[1])


def recorded(which, short):
    """What a person saw in a real landing: the parts FROM-TO of the last recording, each of which begins with what they typed.
    In short, without what is changed on the copy."""
    file = sorted((HERE.parent / "results").glob("*-words-*/words.txt"))[-1]
    parts = []
    for line in file.read_text().splitlines():
        seconds, kind, words = line.split(" ", 2) if line.count(" ") > 1 else (*line.split(" "), "")
        if kind != "|":
            parts.append([])
        if not re.search(r"^ *\d+% copied" + (r"|^ *changed: " if short else ""), words):
            parts[-1].append((float(seconds), kind, words))
    first, _, last = which.partition("-")
    lines = [line for part in parts[int(first) : int(last or first) + 1] for line in part]
    began = lines[0][0]
    rows = (f'<span class="{"typed" if kind != "|" else "said"}"><i>{seconds - began:.0f} s</i><span>{"$ " if kind == "$" else ""}{html.escape(words) or " "}</span></span>' for seconds, kind, words in lines)
    return f'<pre class="recorded">{"".join(rows)}</pre>'


shutil.rmtree(OUT, ignore_errors=True)
for folder in ("fonts", "drawings"):
    shutil.copytree(HERE / folder, OUT / folder)
for name in ("style.css", "scene.js", "tests.json", "replays.json"):
    shutil.copy(HERE / name, OUT)
shutil.copy(HERE.parent / "release/install.sh", OUT)
# For Vercel, where the site is: that the script can be read in the browser too, and is never an old one.
(OUT / "vercel.json").write_text(json.dumps({"headers": [
    {"source": "/install.sh", "headers": [{"key": "Content-Type", "value": "text/plain; charset=utf-8"}, {"key": "Cache-Control", "value": "no-cache"}]},
    {"source": "/fonts/(.*)", "headers": [{"key": "Cache-Control", "value": "public, max-age=31536000, immutable"}]},
]}))
for page in sorted((HERE / "pages").glob("*.html")):
    head, body = page.read_text().split("\n---\n", 1)
    about = dict(line.split(": ", 1) for line in head.splitlines())
    # A command to copy: <copy>words</copy>, or a sentence, which can be read whole: <copy whole>words</copy>
    body = re.sub(r"<copy( whole)?>(.*?)</copy>", lambda m: f'<div class="command{m[1] or ""}"><code>{m[2]}</code><button type="button" class="copy">{COPY}<span>Copy</span></button></div>', body, flags=re.S)
    body = re.sub(r"<recorded( short)?>(.*?)</recorded>", lambda m: recorded(m[2], m[1]), body).replace("<usage/>", usage())
    body = re.sub(r"\s*<closed>(.*?)</closed>", "" if OPEN else r"\1", body, flags=re.S)
    if not OPEN:
        body = re.sub(r'<a href="https://github.com/Pavilion-devs/touchdown[^"]*">(.*?)</a>', r"\1", body)
    code = '<a href="https://github.com/Pavilion-devs/touchdown">Read the code</a>' if OPEN else "The code opens soon"
    where = "" if page.stem in ("home", "404") else page.stem
    menu = "".join(f'<a href="/{to}/"{" aria-current=page" if to == page.stem else ""}>{word}</a>' for to, word in MENU)
    title = about["title"] if page.stem == "home" else f"{about['title']}, Touchdown"
    whole = f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="theme-color" content="#8fbdf1">
<title>{title}</title>
<meta name="description" content="{about['about']}">
<meta property="og:title" content="{title}">
<meta property="og:description" content="{about['about']}">
<link rel="canonical" href="{SITE}/{where + '/' if where else ''}">
<link rel="icon" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'%3E%3Crect width='32' height='32' rx='9' fill='%232b2f2f'/%3E%3Cpath d='M6 21h20' stroke='%23d4ee24' stroke-width='3' stroke-linecap='round' stroke-dasharray='5 4'/%3E%3Cpath d='M6 9l16 5a3 3 0 0 1-1 4L9 15Z' fill='%23fff'/%3E%3C/svg%3E">
<link rel="preload" href="/fonts/wix-madefor-display-latin-wght-normal.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="/style.css">
</head>
<body>
<a class="skip dark" href="#main">Skip to the page</a>
<header class="top wide">
  <a class="logo" href="/">{MARK}Touchdown</a>
  <nav aria-label="Pages">{menu}</nav>
  <a class="dark" href="/docs/#start">Start</a>
</header>
<main id="main">
{body.strip()}
</main>
<footer class="foot wide"><p>Touchdown moves live Linux servers into <a href="https://virtax.dev">Virtax</a>. Its code is under Apache-2.0.</p><p>{code}</p></footer>
<script>
document.querySelectorAll(".copy").forEach((b) => b.onclick = async () => {{
  const word = b.querySelector("span"), was = word.textContent, from = b.dataset.from ? document.querySelector(b.dataset.from).innerText : b.parentElement.querySelector("code").textContent;
  await navigator.clipboard.writeText(from); word.textContent = "Copied"; setTimeout(() => (word.textContent = was), 1600);
}});
</script>
</body>
</html>
"""
    to = OUT / (f"{page.stem}.html" if page.stem == "404" else f"{where}/index.html" if where else "index.html")
    to.parent.mkdir(parents=True, exist_ok=True)
    to.write_text(whole)
    print(to.relative_to(HERE), len(whole))
