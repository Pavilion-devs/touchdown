"use strict";
// The page of a landing that happens now. It asks twice a second how things are. The drawings and helpers are those of scene.js.
{
  const SETTING_UP = ["tools", "virtax", "server"], BEFORE = [...SETTING_UP, "copying"], OVER = ["landed", "checked"];
  const me = (sessionStorage.me ||= Array.from(crypto.getRandomValues(new Uint8Array(12)), (b) => b.toString(16).padStart(2, "0")).join(""));
  const still = matchMedia("(prefers-reduced-motion: reduce)").matches, seconds = (s) => `${s.toFixed(1)} seconds`;
  let now, waiting = 0, silent = 0, plane = { x: -0.2, y: 88, angle: 0 }, wide = 0;

  const last = (name) => now.stages.findLast((stage) => stage[1] === name);
  const orders = (n) => `${number(n)} ${n === 1 ? "order" : "orders"}`;
  function mineCame() {
    const old = now.mine.filter((order) => "there" in order);
    return old.length && old.every((order) => order.there) ? (old.length === 1 ? ", yours too" : `, your ${old.length} too`) : "";
  }
  const SAY = {
    tools: () => ["Getting a server for you", "GitHub gives us a machine, and gets it ready. In about 4 minutes there is something to land."],
    virtax: () => ["Getting a server for you", "Virtax is being installed: a whole cluster, on this one machine."],
    server: () => ["Getting a server for you", "A Debian 12 server with PostgreSQL starts next to it, on a network of its own. It will take orders."],
    copying: () => [last("went_on") ? "It’s being copied again" : "It’s being copied while people use it", "Eight customers order from it without a pause. Place an order yourself, so that you have something to lose."],
    ready: () => ["Ready to land", "The copy is there, and each change follows. Order something, then land the server. Or rehearse it first."],
    rehearsing: () => ["A copy is trying it out", "It starts on Virtax where nobody can see it, and is compared with the old server. That one goes on serving."],
    rehearsed: () => { const it = last("rehearsed")[2]; return it.passed ? ["The rehearsal passed", "The copy came up with everything that runs on the old server, and is gone again. Now land it."] : ["The rehearsal found something", "Look at the log of this run on GitHub."]; },
    landing: () => ["The new server is starting", "It gets as far as it can without its disk. The old server goes on serving meanwhile, so keep ordering."],
    held: () => ["Nobody is served for a moment", "The last changes go over. Until everything runs, the old server can still take over. An order that you place now waits."],
    landed: () => ["Virtax is serving", `The customers went ${now.gap ? seconds(now.gap) : "a moment"} without an order. Now every order that the old server confirmed is looked for on the new one.`],
    checked: () => last("checked")[2].well ? ["Virtax is serving", `The customers went ${seconds(now.gap)} without an order. All ${number(now.old)} orders that the old server confirmed are on the new one${mineCame()}. The old address still works: order again.`] : ["Something is wrong", "Not every order came along. Look at the log of this run on GitHub, and please tell us."],
    killed: () => ["Touchdown is gone", "It was killed with the old server held. Nobody is left to land it, or to let it go. But a watchdog is on the old server."],
    went_on: () => ["The old server went on by itself", `The watchdog let it go. The customers went ${now.gap ? seconds(now.gap) : "a moment"} without an order. Now what the landing left behind is cleared away.`],
    settled: () => ["The old server went on by itself", `The customers went ${seconds(now.gap)} without an order, and all ${number(last("settled")[2].orders)} that they were told of are there. Next it’s copied again, so that you can still land it.`],
    failed: () => ["This run didn’t work out", "Something went wrong with this machine. The log of the run on GitHub says what. Please start it again."],
    closed: () => ["This server is gone", "The run is over. Start it again on GitHub to get a new one."],
    gone: () => ["This server is gone", "The page gets no answer any more, so the run is probably over. Start it again on GitHub to get a new one."],
  };
  const TOLD = {
    tools: () => "GitHub gives us a machine", virtax: () => "Virtax is installed on it", server: () => "The old server starts", copying: () => "Its disk is copied, while customers order",
    ready: () => "The copy is there", rehearsing: () => "A rehearsal begins",
    rehearsed: (it) => (it.passed ? `The rehearsal passed: up ${it.seconds.toFixed(1)} s after it got its disk` : "The rehearsal found something"),
    landing: () => "The new server starts early", held: () => "The old server is held", landed: () => "The new server serves",
    checked: (it) => (it.well ? "Every confirmed order is there" : "Orders are missing"), killed: () => "Touchdown is killed", went_on: () => "The old server serves again by itself", settled: () => "Nothing is left of the landing, and no order is lost",
    failed: () => "Something went wrong", closed: () => "The run is over",
  };

  function sky() {
    W = innerWidth <= 900 ? 620 : 1200; wide = innerWidth;
    const small = W < 900;
    $("sky").setAttribute("viewBox", `0 0 ${W} 300`);
    $("sky").innerHTML = (small ? cloud("small", 330, 10, 0.6) + cloud("small", 40, 0, 0.45) : cloud("small", 300, 4, 0.62) + cloud("wide", 690, 26, 0.62) + cloud("small", 1000, 176, 0.5)) +
      `<g id="rack" transform="translate(${small ? 14 : 58} ${small ? 157 : 169}) scale(${small ? 0.82 : 0.75})">${RACK}</g><g id="plane">${PLANE}</g>`;
  }
  // Where the plane wants to be, as a part of the width, how high, and how it is tilted.
  function heading(phase, clock) {
    const ground = W < 900 ? 244 : 231, sway = Math.sin(clock * 1.3) * 3;
    if (OVER.includes(phase) || (phase === "closed" && now?.new)) return { x: 0.78, y: ground, angle: 0, pace: 1.1 };
    if (phase === "held") return { x: 0.62, y: ground - 34, angle: 5, pace: 1.6 };
    if (["killed", "went_on", "settled"].includes(phase)) return { x: 1.35, y: -80, angle: -13, pace: 1.5 };
    if (phase === "landing") return { x: W < 900 ? 0.55 : 0.52, y: 80 + sway, angle: 0, pace: 6 };
    if (BEFORE.includes(phase)) return { x: phase === "copying" ? 0.4 : -0.2, y: 88 + sway, angle: 0, pace: 3 };
    return { x: 0.45, y: 88 + sway, angle: 0, pace: 3 };
  }
  let before = performance.now();
  function fly(clock) {
    const passed = Math.min(0.1, (clock - before) / 1000), to = heading(now?.phase ?? "tools", still ? 0 : clock / 1000); before = clock;
    // It left to the right, and comes again from the left.
    if (plane.x > 1.25 && to.x < 1) plane = { x: -0.2, y: 60, angle: 0 };
    const near = still ? 1 : 1 - Math.exp(-passed / to.pace);
    for (const what of ["x", "y", "angle"]) plane[what] += (to[what] - plane[what]) * near;
    $("plane").setAttribute("transform", `translate(${(plane.x * W).toFixed(1)} ${plane.y.toFixed(1)}) rotate(${plane.angle.toFixed(2)}) scale(${W < 900 ? 0.8 : 1})`);
    const low = part(plane.y, 110, 170); $("wheels").setAttribute("transform", `translate(0 ${mix(-26, 0, soft(low)).toFixed(1)})`);
    requestAnimationFrame(fly);
  }

  function chart() {
    const top = Math.max(20, ...now.bars.map(([a, b]) => a + b));
    $("chart").innerHTML = now.bars.map(([a, b], i) => { const all = a + b, h = Math.max(2, (all / top) * 140); return `<rect x="${i * 5}" y="${(152 - h).toFixed(1)}" width="4" height="${h.toFixed(1)}" rx="1.500" fill="var(--${!all ? "quiet" : b ? "new" : "old"})"/>`; }).join("") +
      [["start", 0, "a minute ago"], ["middle", 300, "30 s ago"], ["end", 600, "now"]].map(([where, x, words]) => `<text x="${x}" y="178" text-anchor="${where}">${words}</text>`).join("");
  }
  // Only what changed is written, so that a list keeps its place while somebody reads it.
  const list = (id, html) => { if ($(id).dataset.is !== html) { $(id).dataset.is = html; $(id).innerHTML = html; return true; } };
  function draw() {
    const phase = silent > 8 ? "gone" : now.phase, [title, why] = SAY[phase](), over = OVER.includes(phase) || !!now.new;
    put("title", title); put("why", why);
    const serving = !!last("copying") && !["closed", "failed", "gone"].includes(phase), oldOn = serving && !over && !["held", "killed"].includes(phase), newOn = serving && over;
    put("os", !last("copying") ? "Not there yet" : over ? "Passes people on" : oldOn ? "Serving" : serving ? "Held" : "Gone");
    put("ns", over ? (newOn ? "Serving" : "Gone") : phase === "landing" || phase === "held" ? "Starting" : phase === "rehearsing" ? "Rehearsing" : "Not there yet");
    $("os").classList.toggle("on", oldOn); $("ns").classList.toggle("on", newOn); put("on", number(now.old)); put("nn", number(now.new));
    document.querySelectorAll("#rack .light").forEach((e) => e.setAttribute("fill", oldOn ? "#d4ee24" : serving && !over ? "#fff" : "#5d6867"));
    document.querySelectorAll("#plane .lamp").forEach((e) => e.setAttribute("fill", newOn ? "#d4ee24" : "#7d8886"));
    $("order").disabled = !serving || waiting > 4; put("order", waiting ? `Waiting for ${waiting === 1 ? "an answer" : `${waiting} answers`}` : "Place an order");
    const can = ["ready", "rehearsed"].includes(phase) && !now.waits; document.querySelectorAll(".pass").forEach((b) => (b.disabled = !can));
    const tried = last("rehearsed")?.[2]; if (tried?.passed) { put("s-rehearse", "Passed"); put("e-rehearse", `up in ${tried.seconds.toFixed(1)} s`); }
    if (last("checked")) { put("s-land", `${now.gap.toFixed(1)} s`); put("e-land", "without an order"); } else if (phase === "settled") { put("s-kill", `${now.gap.toFixed(1)} s`); put("e-kill", "without an order"); }
    chart();
    $("none").hidden = now.mine.length > 0;
    list("mine", now.mine.toReversed().map((o) => `<li><b>No. ${number(o.number)}</b>${"there" in o ? (o.there ? "<mark>on the new server</mark>" : "<mark>missing</mark>") : ""}<small>confirmed by the ${o.by} server after ${o.seconds.toFixed(o.seconds < 1 ? 2 : 1)} s${o.tries > 1 ? `, at try ${o.tries}` : ""}</small></li>`).join(""));
    const began = now.stages[0]?.[0] ?? now.now, clock = (at) => { const s = Math.round(at - began); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`; };
    if (list("log", now.stages.map(([at, name, it]) => `<li><time>${clock(at)}</time><span>${TOLD[name](it)}</span></li>`).join(""))) $("log").scrollTop = $("log").scrollHeight;
  }

  async function ask(what, how) {
    const answer = await fetch(what, { method: how ?? "GET", signal: AbortSignal.timeout(how ? 40000 : 5000) }); if (!answer.ok) throw new Error(answer.status); return answer.json();
  }
  async function look() {
    try { now = await ask(`/state?me=${me}`); silent = 0; } catch { silent++; }
    if (now) draw();
    setTimeout(look, 500);
  }
  $("order").onclick = async () => { waiting++; draw(); try { await ask(`/order?me=${me}`, "POST"); } catch { /* the list shows what was confirmed */ } waiting--; };
  document.querySelectorAll(".pass").forEach((b) => (b.onclick = async () => { now.waits = true; draw(); try { await ask(`/${b.dataset.k}`, "POST"); } catch { /* the next look says how it is */ } }));
  addEventListener("resize", () => { if (innerWidth !== wide) sky(); });
  sky(); requestAnimationFrame(fly); look();
}
