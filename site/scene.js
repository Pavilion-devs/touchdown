// The landing plane, on the first page and in the replay. Whatever of it a page does not have is left out.
const FLY = { title: "The old server is serving", why: "The new one has started early, and only waits for its disk." };
const HOLD = { title: "Nobody is served for a moment", why: "Until everything runs, the old server can still take over." };
const SAY = {
  land: { held: HOLD, end: (r) => ({ title: "Virtax is serving", why: `All ${number(r.total)} confirmed orders came along.` }), states: ["Held", "Starting", "Silent for good", "Serving"] },
  kill: { held: { title: "Touchdown is gone", why: "The old server is still held." }, end: (r) => ({ title: "The old server went on by itself", why: `People were served again after ${r.gap} seconds, and no order was lost.` }), states: ["Held", "Waiting", "Serving", "Never served"] },
  off: { held: HOLD, end: () => ({ title: "Going around", why: "The old server goes on as if nothing had happened." }), states: ["Held", "Waiting", "Serving", "Never served"] },
};
const $ = (id) => document.getElementById(id), number = (n) => Math.round(n).toLocaleString("en-US");
const put = (id, text) => { if ($(id) && $(id).textContent !== text) $(id).textContent = text; };
const mix = (a, b, p) => a + (b - a) * p, part = (t, a, b) => Math.min(1, Math.max(0, (t - a) / (b - a))), soft = (p) => p * p * (3 - 2 * p), out = (p) => 1 - (1 - p) ** 2.4;
let RUNS, most, run = "land", t = 0, frame = 0, W = 0;

const CLOUD = { wide: "M66 170a46 46 0 0 1-8-91 62 62 0 0 1 108-34 78 78 0 0 1 138 18 50 50 0 0 1 78 34 37 37 0 0 1-6 73Z", small: "M50 128a37 37 0 0 1-4-73 54 54 0 0 1 98-19 45 45 0 0 1 72 28 32.500 32.500 0 0 1-4 64Z" };
const cloud = (kind, x, y, size) => { const [cx, cy] = kind === "wide" ? [212, 100] : [128, 77]; return `<g class="cloud" transform="translate(${x} ${y}) scale(${size})"><path d="${CLOUD[kind]}" fill="#fff"/><path d="${CLOUD[kind]}" transform="translate(${cx} ${cy}) scale(.92 .85) translate(${-cx} ${-cy})" fill="none" stroke="#a5c9ef" stroke-width="2.4" stroke-dasharray="7 6" stroke-linecap="round"/></g>`; };
const bay = (x) => `<rect x="${x}" y="-17" width="25" height="28" rx="6" fill="#2b2f2f"/><path d="M${x + 6} -9h13M${x + 6} -3h13" stroke="#7d8886" stroke-width="2.4" stroke-linecap="round"/><circle class="lamp" cx="${x + 7}" cy="5" r="2.800"/>`;
const PLANE = `<g id="wheels"><path d="M-22 34v20M68 32v22" stroke="#2b2f2f" stroke-width="5" stroke-linecap="round"/><circle cx="-29" cy="58" r="10" fill="#2b2f2f"/><circle cx="-13" cy="58" r="10" fill="#2b2f2f"/><circle cx="68" cy="58" r="9" fill="#2b2f2f"/><g fill="#fff"><circle cx="-29" cy="58" r="3.500"/><circle cx="-13" cy="58" r="3.500"/><circle cx="68" cy="58" r="3"/></g></g>
<path d="M-112 -22-136 -78a6 6 0 0 1 6-8h20a12 12 0 0 1 10 6l36 58Z" fill="#4b5f5e"/><path d="M-112 -72 -84 -28" stroke="#a9bab8" stroke-width="2.200" stroke-dasharray="6 5" stroke-linecap="round"/>
<path d="M-128 -14a14 14 0 0 1 14-14H76c34 0 58 18 58 34 0 15-20 28-52 28H-60c-30 0-68-20-68-48Z" fill="#fff"/><path d="M-119 -11a9 9 0 0 1 9-9H75c28 0 49 14 49 26 0 11-17 20-43 20H-59c-26 0-57-15-60-37Z" fill="none" stroke="#a5c9ef" stroke-width="2.200" stroke-dasharray="7 6" stroke-linecap="round"/>
${[-92, -61, -30, 1, 32].map(bay).join("")}<path d="M80 -17h12c14 2 24 9 29 17a4 4 0 0 1-4 5H84a6 6 0 0 1-6-6v-14Z" fill="#8fbdf1"/>
<rect x="-22" y="34" width="50" height="20" rx="10" fill="#2b2f2f"/><path d="M34 18-52 52a7 7 0 0 1-9-9l12-22a10 10 0 0 1 8-5l68-5a4 4 0 0 1 7 7Z" fill="#4b5f5e"/><path d="M20 19-46 45" stroke="#a9bab8" stroke-width="2.200" stroke-dasharray="6 5" stroke-linecap="round"/>`;
const RACK = `<rect x="0" y="0" width="132" height="176" rx="20" fill="#4b5f5e"/><rect x="8" y="8" width="116" height="180" rx="14" fill="none" stroke="#a9bab8" stroke-width="2.200" stroke-dasharray="7 6" stroke-linecap="round"/>${[22, 58, 94, 130].map((y) => `<rect x="20" y="${y}" width="92" height="28" rx="8" fill="#2b2f2f"/><path d="M52 ${y + 10}h46M52 ${y + 18}h46" stroke="#7d8886" stroke-width="2.600" stroke-linecap="round"/><circle class="light" cx="36" cy="${y + 14}" r="5"/>`).join("")}`;

function build() {
  W = innerWidth <= 900 ? 620 : 1200;
  const small = W < 900;
  $("sky").setAttribute("viewBox", `0 0 ${W} 300`);
  $("sky").innerHTML = (small ? cloud("small", 330, 10, 0.6) + cloud("small", 40, 0, 0.45) : cloud("small", 300, 4, 0.62) + cloud("wide", 690, 26, 0.62) + cloud("small", 1000, 176, 0.5)) +
    `<path id="path" fill="none" stroke="#fff" stroke-width="3.500" stroke-dasharray="2 13" stroke-linecap="round"/><g transform="translate(${small ? 14 : 58} ${small ? 157 : 169}) scale(${small ? .82 : .75})">${RACK}</g><g id="plane">${PLANE}</g>`;
  let d = ""; for (let s = 6; s <= RUNS.land.over; s += 0.25) { const [x, y] = where(s, true); d += `${d ? "L" : "M"}${x.toFixed(1)} ${(y + 20).toFixed(1)}`; }
  $("path").setAttribute("d", d);
}
function where(s, landing) {
  const [a, b, c, e] = W < 900 ? [0.5, 0.56, 0.62, 0.72] : [0.33, 0.43, 0.6, 0.78], high = 88, ground = W < 900 ? 244 : 231;
  if (s <= 6) return [W * mix(a, b, s / 6), high + Math.sin(s * 1.3) * 3 * part(s, 0, 1) * (1 - part(s, 5, 6)), 0];
  if (landing) {
    const down = RUNS.land.over;
    if (s <= down) { const p = (s - 6) / (down - 6); return [W * mix(b, c, p), mix(high, ground, soft(p)), 7 * Math.sin(Math.PI * Math.min(1, p * 1.15)) - 3 * part(p, 0.8, 0.95) * (1 - part(p, 0.97, 1))]; }
    return [W * mix(c, e, out(part(s, down, down + 3.5))), ground, 0];
  }
  const p = part(s, RUNS[run].over, RUNS[run].over + 5); return [W * mix(b, 1.3, p * p * 0.7 + p * 0.3), mix(high, -60, soft(p)), -13 * soft(part(p, 0, 0.3))];
}
function draw() {
  const r = RUNS[run], held = t >= 6 && t < r.over, done = t >= r.over, say = done ? SAY[run].end(r) : held ? SAY[run].held : FLY, states = SAY[run].states;
  put("title", say.title); put("why", say.why);
  put("os", done ? states[2] : held ? states[0] : "Serving"); put("ns", done ? states[3] : held ? states[1] : "Waiting");
  const oldOn = !held && !(done && r.lands), newOn = done && !!r.lands;
  $("os").classList.toggle("on", oldOn); $("ns").classList.toggle("on", newOn);
  document.querySelectorAll(".light").forEach((e) => e.setAttribute("fill", oldOn ? "#d4ee24" : held ? "#fff" : "#5d6867"));
  document.querySelectorAll(".lamp").forEach((e) => e.setAttribute("fill", newOn ? "#d4ee24" : "#7d8886"));
  const [x, y, angle] = where(t, r.lands); $("plane").setAttribute("transform", `translate(${x} ${y}) rotate(${angle}) scale(${W < 900 ? 0.8 : 1})`);
  $("wheels").setAttribute("transform", `translate(0 ${mix(-26, 0, r.lands ? soft(part(t, 6.4, 7.6)) : 0)})`);
  $("path").style.opacity = r.lands ? 1 : 0;
  let o = 0, n = 0; const all = r.old.reduce((a, b) => a + b, 0);
  for (let i = 0; i < 64; i++) { const past = i * 0.25 < t; $("bar" + i)?.setAttribute("fill", past ? (r.new[i] ? "var(--new)" : "var(--old)") : "var(--quiet)"); if (past) { o += r.old[i]; n += r.new[i]; } }
  put("on", number(r.total - all + o)); put("nn", number(n));
  if ($("at")) { $("now").setAttribute("transform", `translate(${t * 44} 0)`); $("at").value = t; $("at").setAttribute("aria-valuetext", `${t.toFixed(1)} seconds: ${say.title}`); }
  document.querySelectorAll("#log li").forEach((li, i) => li.classList.toggle("past", t >= r.log[i][0]));
  put("word", frame ? "Pause" : t >= 16 ? "Play again" : "Play"); $("mark").setAttribute("d", frame ? "M3 2h3.500v12H3ZM9.500 2H13v12H9.500Z" : "M3.500 1.800v12.400a.8.8 0 0 0 1.200.7l10-6.200a.8.8 0 0 0 0-1.400l-10-6.200a.8.8 0 0 0-1.200.7Z");
}
function choose(name) {
  run = name; const r = RUNS[run];
  document.querySelectorAll(".pass").forEach((b) => b.setAttribute("aria-pressed", b.dataset.k === name));
  if (!$("chart")) return;
  $("log").innerHTML = r.log.map((l) => `<li><time>${l[1]}</time><span>${l[2]}</span></li>`).join("");
  const gap = (r.over - 6) * 44;
  $("chart").innerHTML = r.old.map((v, i) => { const h = Math.max(2, ((v + r.new[i]) / most) * 130); return `<rect id="bar${i}" x="${i * 11 + 1.500}" y="${160 - h}" width="8" height="${h}" rx="2.500"/>`; }).join("") +
    (r.lands ? `<path d="M266 104v-10h${gap - 6}v10" fill="none" stroke="#4d5956" stroke-width="2"/><text x="${264 + gap / 2}" y="82" text-anchor="middle">nobody is served</text>` : "") +
    [0, 4, 8, 12, 16].map((s) => `<text x="${s * 44}" y="184" text-anchor="${s === 0 ? "start" : s === 16 ? "end" : "middle"}">${s} s</text>`).join("") + `<g id="now"><path d="M0 0v164" stroke="#262f2e" stroke-width="2"/></g>`;
}
function stop() { cancelAnimationFrame(frame); frame = 0; }
function play() {
  if (t >= 16) t = 0; let last = performance.now();
  const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const tick = (now) => { if (!still) { t = Math.min(16, t + (now - last) / 1000); last = now; } else if (now - last > 1200) { last = now; t = RUNS[run].log.map((l) => l[0] + 0.01).concat(16).find((s) => s > t + 0.02) ?? 16; }
    if (t < 16) frame = requestAnimationFrame(tick); else frame = 0; draw(); };
  frame = requestAnimationFrame(tick); draw();
}
// The page of `try` only takes the drawings and the small helpers from here.
if ($("play")) {
  $("play").onclick = () => { if (frame) { stop(); draw(); } else play(); };
  if ($("at")) $("at").oninput = (e) => { stop(); t = +e.target.value; draw(); };
  document.querySelectorAll(".pass").forEach((b) => (b.onclick = () => { stop(); choose(b.dataset.k); t = 4; play(); }));
  fetch("/replays.json").then((r) => r.json()).then((all) => {
    RUNS = all.runs;
    // The bars stand for the busiest quarter of a second of all three.
    most = Math.max(...Object.values(RUNS).flatMap((r) => r.old.map((v, i) => v + r.new[i])));
    for (const [name, r] of Object.entries(RUNS)) document.querySelectorAll(`[data-gap="${name}"]`).forEach((e) => (e.textContent = `${r.gap.toFixed(1)} s`));
    const want = new URLSearchParams(location.search); choose(want.get("run") in RUNS ? want.get("run") : "land"); t = Math.min(16, +(want.get("t") || 0)); build(); draw();
    addEventListener("resize", () => { build(); draw(); });
    // On the first page it lands by itself, once, when it is in sight.
    if (document.querySelector(".scene[data-lands]") && !matchMedia("(prefers-reduced-motion: reduce)").matches) new IntersectionObserver((seen, watch) => { if (seen.some((s) => s.isIntersecting)) { watch.disconnect(); t = 3; play(); } }, { threshold: 0.5 }).observe($("sky"));
  });
}
