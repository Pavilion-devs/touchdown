//! `touchdown` runs on your computer. It makes what a move needs on Virtax, starts the agent on the old server, and
//! turns each moment at which the copy is whole into a disk of its own. And it lands: it has a machine on Virtax take the
//! old server's place.

mod hangar;
mod landing;
mod rehearsal;
mod site;
mod source;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader, Lines, Stdin};
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;
use touchdown_fitter::compare;
use touchdown_fitter::facts::Facts;
use touchdown_wire::tunnel::{self, End};
use virtax::{Client, DiskId};

use hangar::{Found, Hangar, Wishes};
use landing::{Ended, Landing};
use rehearsal::{Passed, Rehearsed};
use site::{Opening, Plan, REPLICA, Site};
use source::{Agent, Way};

const USAGE: &str = "usage:
  touchdown check SERVER
      whether SERVER can be moved while it runs
  touchdown approach SERVER --name NAME
      copies the disk of SERVER into Virtax and keeps the copy up to date. Then, for each line on standard input:
        rehearse   lands on a throwaway copy, on a network with no way out, and says what it lacks of the server
        fix WORDS  has WORDS run by a shell in every copy from now on, before it starts, to put right what it lacks
        before WORDS
                   has WORDS run by a shell on SERVER before each cut from now on, while people are still served. A
                   database that writes out what it has then starts faster: su postgres -c 'psql -c checkpoint'.
                   Without WORDS nothing is run any more
        land       has a machine called NAME take the place of SERVER, which is fenced and serves nobody from then on.
                   This needs a rehearsal that passed. If anything is not as it was then, SERVER goes on as before
        around     calls a landing off, up to the moment at which SERVER is fenced
        cut DISK   makes a disk called DISK that holds what the server's disk holds at one moment
        hold DISK  the same, and holds the server's writes from then on, until `thaw` or for 60 seconds
        thaw       lets the server go on
        stop       ends the move, as the end of the input and Ctrl-C do. The disks that were made stay
  touchdown settle SERVER --name NAME
      after a landing that was cut off: finds out from SERVER how it ended, and brings it to that end
  touchdown visitors SERVER
      who still came to the old address of a server that has landed, and was passed on
  touchdown abort NAME
      removes what a move left on Virtax

SERVER is what ssh takes: USER@HOST, or a name from your ssh configuration. The user is root, or may use sudo without
a password. The cluster is the one that VIRTAX_API and VIRTAX_API_KEY name.

options:
  --ssh COMMAND     the ssh command, with its options (ssh)
  --path PATH       a path on the disk to move (/)
  --range RANGE     the cluster's range that the receiver's public port comes from (any)
  --open PORT       a port of SERVER, such as 443 or 53/udp, that everyone may reach once it has landed; more than once
                    if need be. With PORT=PUBLIC the cluster's public port is PUBLIC, and else any that is free
  --no-way-on       after a landing nobody is passed on who still comes to SERVER. Else it leads them to the new server
                    by a tunnel (WireGuard), and they see no difference
  --before WORDS    the same as the line `before WORDS`
  --at-most MBIT    how many Mbit/s of SERVER's line the copy may take while people are served, as they come by the same line
                    (as many as there are). While SERVER is held, it takes all there is
  --pause SECONDS   how long nobody may be served during a landing before it is called off (60)
  --take-back       for `settle`, when the new server is gone for good: has SERVER take over again, as it was then
  --from BLOCK      who may reach the receiver, such as 192.0.2.7/32 (everyone); may be given more than once
  --at ADDRESS      where SERVER reaches the cluster, if not at the address the cluster knows
  --image IMAGE     what the receiver's machine starts from: any image with a shell (docker.io/library/busybox:1.37)
  --parts FOLDER    where the other parts of touchdown are (the folder of this program)
  --check WORDS     what a shell in the copy has to run with success for a rehearsal to pass; more than once if need be
  --cpus NUMBER     processors of the copy's machine (as many as SERVER has)
  --memory MIB      memory of the copy's machine (as much as SERVER has)
  --json            every event as a line of JSON";

fn main() -> ExitCode {
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(why) => {
            eprintln!("touchdown: {why}");
            return ExitCode::FAILURE;
        }
    };
    let code = runtime.block_on(run());
    // A thread may still wait for the next order, which would only come when somebody types one.
    runtime.shutdown_background();
    code
}

async fn run() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let options = match Options::read(&words) {
        Ok(options) => options,
        Err(why) => {
            eprintln!("touchdown: {why:#}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let ran = match options.command.as_str() {
        "check" => check(&options).await,
        "approach" => approach(&options).await,
        "settle" => settle(&options).await,
        "visitors" => visitors(&options).await,
        _ => abort(&options).await,
    };
    if let Err(why) = ran {
        options.say(&json!({"event": "failed", "why": format!("{why:#}")}));
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[derive(Debug)]
struct Options {
    command: String,
    /// The server, or the move's name for `abort`.
    of: String,
    name: String,
    ssh: Vec<String>,
    path: String,
    range: Option<String>,
    from: Vec<String>,
    at: Option<String>,
    image: String,
    parts: Option<PathBuf>,
    json: bool,
    wishes: Wishes,
    open: Vec<Opening>,
    pause: Duration,
    /// How many Mbit a second the copy may take.
    at_most: Option<u32>,
    before: Option<String>,
    take_back: bool,
    way_on: bool,
}

impl Options {
    fn read(words: &[String]) -> Result<Self> {
        let [command, of, rest @ ..] = words else {
            bail!("what to do, and with which server?");
        };
        ensure!(
            ["check", "approach", "settle", "visitors", "abort"].contains(&command.as_str()),
            "there is no command {command}"
        );
        ensure!(!of.starts_with('-'), "{command} needs to know with what first, and then come the options");
        let mut options = Self {
            command: command.clone(),
            of: of.clone(),
            name: String::new(),
            // A connection that stands still is given up after half a minute.
            ssh: ["ssh", "-o", "ServerAliveInterval=10", "-o", "ServerAliveCountMax=3"].map(String::from).into(),
            path: "/".into(),
            range: None,
            from: vec![],
            at: None,
            image: "docker.io/library/busybox:1.37".into(),
            parts: None,
            json: false,
            wishes: Wishes::default(),
            open: vec![],
            pause: Duration::from_secs(60),
            at_most: None,
            before: None,
            take_back: false,
            way_on: true,
        };
        let mut rest = rest.iter();
        while let Some(word) = rest.next() {
            match word.as_str() {
                "--json" => options.json = true,
                "--take-back" => options.take_back = true,
                "--no-way-on" => options.way_on = false,
                _ => {}
            }
            if ["--json", "--take-back", "--no-way-on"].contains(&word.as_str()) {
                continue;
            }
            let value = rest.next().cloned().with_context(|| format!("{word} needs a value, or does not exist"))?;
            match word.as_str() {
                "--name" => options.name = value,
                "--ssh" => options.ssh = value.split_whitespace().map(String::from).collect(),
                "--path" => options.path = value,
                "--range" => options.range = Some(value),
                "--from" => options.from.push(value),
                "--at" => options.at = Some(value),
                "--image" => options.image = value,
                "--parts" => options.parts = Some(value.into()),
                "--check" => options.wishes.checks.push(value),
                "--open" => options.open.push(Opening::read(&value).context("--open")?),
                "--pause" => {
                    options.pause = Duration::from_secs(value.parse().context("--pause")?);
                    // As long as the agent holds a server at the most.
                    ensure!((1..=600).contains(&options.pause.as_secs()), "--pause is from 1 to 600 seconds");
                }
                "--at-most" => {
                    let most = value.parse().context("--at-most")?;
                    ensure!((1..=30_000).contains(&most), "--at-most is from 1 to 30000 Mbit/s");
                    options.at_most = Some(most);
                }
                "--before" => {
                    ensure!(!value.contains('\n'), "--before is one line");
                    options.before = Some(value);
                }
                "--cpus" => options.wishes.cpus = Some(value.parse().context("--cpus")?),
                "--memory" => options.wishes.memory = Some(value.parse().context("--memory")?),
                _ => bail!("there is no option {word}"),
            }
        }
        ensure!(
            !options.way_on || !options.open.iter().any(|open| open.udp && open.port == tunnel::PORT),
            "UDP port {} is the one by which the old server passes people on: --no-way-on lands without that",
            tunnel::PORT
        );
        let named = !["approach", "settle"].contains(&command.as_str()) || !options.name.is_empty();
        ensure!(named, "{command} needs the --name of the move");
        Ok(options)
    }

    fn way(&self) -> Way {
        Way { ssh: self.ssh.clone(), server: self.of.clone() }
    }

    async fn part(&self, name: &str) -> Result<Vec<u8>> {
        let folder = match &self.parts {
            Some(folder) => folder.clone(),
            None => std::env::current_exe()?.parent().context("this program is in no folder")?.into(),
        };
        let path = folder.join(name);
        tokio::fs::read(&path).await.with_context(|| format!("reading {}", path.display()))
    }

    fn say(&self, event: &Value) {
        if self.json {
            println!("{event}");
        } else if let Some(line) = in_words(event) {
            println!("{line}");
        }
    }
}

/// What a person wants to know of an event, if anything.
fn in_words(event: &Value) -> Option<String> {
    let number = |key: &str| event[key].as_f64().unwrap_or_default();
    let text = |key: &str| event[key].as_str().unwrap_or_default();
    let gib = |bytes: f64| bytes / f64::from(1 << 30);
    Some(match text("event") {
        // The agent finds the disk once more when it begins to copy.
        "found" if event["server"].is_null() => return None,
        "found" => {
            let of = |key: &str| event["server"][key].as_str().unwrap_or("?");
            format!(
                "{} can be moved while it runs: {:.1} GiB, {}, Linux {}, starts by {}",
                text("disk"),
                gib(number("size")),
                of("system"),
                of("kernel"),
                of("starts_by")
            )
        }
        "ready" => {
            let open =
                list(&event["open"], ", ", |open| Some(format!("{} for port {}", open["at"].as_str()?, open["port"])));
            let open = if open.is_empty() { open } else { format!(". The new server will be at {open}") };
            format!("the receiver runs on Virtax, at {}{open}", text("receiver"))
        }
        "tracking" => "the agent sees every write from now on".into(),
        "progress" => format!("  {:3.0}% copied", 100.0 * number("done") / number("of").max(1.0)),
        "copied" => format!("first round done: {:.1} GiB in {:.0} s", gib(number("sent")), number("seconds")),
        "cut" => format!(
            "{}: a whole copy, checked, as disk {}. Writes were held for {:.0} ms",
            text("name"),
            text("disk"),
            number("frozen_ms")
        ),
        "held" => format!("{}: a whole copy, checked, as disk {}. Writes are held", text("name"), text("disk")),
        "landing" => "landing: a machine starts on Virtax, and waits for the server's last state".into(),
        "waiting" => "it waits. Now a fence is put in place around the old server, still open".into(),
        "holding" => "the old server is held, and nobody is served from now on".into(),
        "catching_up" => format!(
            "still catching up: {:.0} MiB had changed on the old server, and sending that took {:.0} s",
            number("changed") / f64::from(1 << 20),
            number("seconds")
        ),
        "much_left" => format!(
            "this server writes about as fast as its line to Virtax can carry. So nobody will be served for about {:.0} s \
             while its last blocks are sent, and then until the new one has started",
            number("seconds")
        ),
        "link_lost" => format!(
            "the old server does not reach the receiver on Virtax ({}), and tries for {:.0} s",
            text("why"),
            number("seconds")
        ),
        "link_back" => format!("the old server reaches the receiver on Virtax again, after {:.0} s", number("seconds")),
        "unheard" => format!("the old server did not answer ({}), and is asked again", text("why")),
        "landed" => {
            let steps = event["steps"].as_object().into_iter().flatten();
            let steps = steps.map(|(step, ms)| {
                format!(
                    "{} {:.1}",
                    step.trim_end_matches("_ms").replace('_', " "),
                    ms.as_f64().unwrap_or_default() / 1e3
                )
            });
            let open = list(&event["open"], "", |open| {
                Some(format!("\n  port {} is at {}", open["port"], open["at"].as_str()?))
            });
            format!(
                "landed: {} serves on Virtax, and the old server is fenced. Nobody was served for {:.1} s\n  in seconds: {}{open}",
                text("name"),
                number("pause_ms") / 1e3,
                steps.collect::<Vec<_>>().join(", ")
            )
        }
        "way_on" => {
            let ended = match event["ended"].as_u64() {
                None | Some(0) => String::new(),
                Some(ended) => format!(". {ended} connections with the old server were ended, so that they come again"),
            };
            match (event["wanted"] == true, event["met"] == true) {
                (false, _) => format!("nobody is passed on who still comes to the old server{ended}"),
                (true, true) => format!("who still comes to the old address is passed on to the new server{ended}"),
                (true, false) => format!(
                    "who still comes to the old address reaches nobody yet, as the new server does not answer the old one: \
                     may that send UDP to {}? It goes on trying{ended}",
                    text("to")
                ),
            }
        }
        "no_way_on" => format!("who still comes to the old address reaches nobody: {}", text("why")),
        "visitors" => {
            let ago = event["seconds_ago"].as_u64();
            let last = ago.map_or_else(String::new, |ago| format!(", the last one {}", since(ago)));
            let tunnel = if event["met"] == true { "" } else { ". The new server does not answer the old one" };
            let who = list(&event["who"], "", |who| {
                let ago = since(who["seconds_ago"].as_u64()?);
                Some(format!("\n  {} from {}, the last one {ago}", who["connections"], who["from"].as_str()?))
            });
            let others = event["others"].as_u64().filter(|others| *others > 0);
            let others = others.map_or_else(String::new, |others| format!("\n  and from {others} more"));
            let end = if who.is_empty() {
                ""
            } else {
                "\n  once nobody of these matters to you, the old server can be turned off"
            };
            format!(
                "{} connections came by the old address since the old server last started{last}{tunnel}{who}{others}{end}",
                event["number"]
            )
        }
        "went_around" => format!("went around, and the old server goes on: {}", text("why")),
        "unsettled" => format!(
            "nobody serves now. It is not known whether the landing was done: {}\n  nothing was thrown away. `touchdown \
             settle` finds out from the old server, and ends it either way",
            text("why")
        ),
        "started_again" => "the new server did not run, and was started again".into(),
        "settled" if text("server") == "new" => "the landing was done: the new server serves".into(),
        "settled" => "the landing was called off: the old server serves".into(),
        "thawed" if event["held"] == true => "the old server goes on".into(),
        "thawed" => "the old server had been let go before, so what landed is not its last state".into(),
        "rehearsing" => "rehearsing: the copy is fitted and started, which takes a minute or so".into(),
        "rehearsed" => rehearsed_in_words(event),
        "before" => format!("what is to run before a cut took {:.1} s", number("seconds")),
        "unable" => format!("no copy was made: {}", text("why")),
        "removed" => format!("removed {} things from Virtax", number("things")),
        "failed" => format!("failed: {}", text("why")),
        _ => return None,
    })
}

/// How long ago something was, as people say it.
fn since(seconds: u64) -> String {
    match seconds {
        0..=119 => format!("{seconds} s ago"),
        120..=7199 => format!("{} minutes ago", seconds / 60),
        7200..=172_799 => format!("{} hours ago", seconds / 3600),
        _ => format!("{} days ago", seconds / 86400),
    }
}

fn list(all: &Value, between: &str, words: impl Fn(&Value) -> Option<String>) -> String {
    all.as_array().into_iter().flatten().filter_map(words).collect::<Vec<_>>().join(between)
}

fn rehearsed_in_words(event: &Value) -> String {
    let mut lines = Vec::new();
    for change in event["changes"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        lines.push(format!("  changed: {change}"));
    }
    if let Some(why) = event["why"].as_str() {
        lines.push(format!("  the rehearsal could not be done: {why}"));
    }
    for finding in event["found"].as_array().into_iter().flatten() {
        let sign = if finding["bad"] == true { "  ✗" } else { "  note:" };
        lines.push(format!("{sign} {}", finding["what"].as_str().unwrap_or_default()));
    }
    lines.push(if event["passed"] == true {
        let up = event["up_seconds"].as_f64().unwrap_or_default();
        let slow = list(&event["waits_for"], ", ", |step| {
            Some(format!("{} {:.1} s", step["name"].as_str()?, step["seconds"].as_f64()?))
        });
        let slow = if slow.is_empty() { slow } else { format!(". What it waited for longest: {slow}") };
        let hint = if waits_for_postgresql(event) { format!("\n  {CHECKPOINT}") } else { String::new() };
        format!(
            "rehearsal passed: {up:.1} s after it got its disk the copy had all that the old server has{slow}{hint}"
        )
    } else {
        "rehearsal failed: put this right, on the old server or with `fix`, and rehearse again".into()
    });
    lines.join("\n")
}

/// Such a database starts as after a loss of power, and goes through all that it had not written out yet.
const CHECKPOINT: &str = "PostgreSQL starts faster when it writes out what it has right before each cut: \
                          before su postgres -c 'psql -qc checkpoint'";

fn waits_for_postgresql(event: &Value) -> bool {
    let slow = |step: &Value| {
        step["name"].as_str().is_some_and(|name| name.starts_with("postgresql@"))
            && step["seconds"].as_f64() > Some(2.0)
    };
    event["waits_for"].as_array().is_some_and(|steps| steps.iter().any(slow))
}

/// Whether the server can be copied while it runs, and fitted afterwards.
async fn found(options: &Options, agent: &[u8], fitter: &[u8]) -> Result<Value> {
    let way = options.way();
    let disk = async {
        let mut agent = Agent::start(&way, agent, &["check", &options.path]).await?;
        let found = agent.next().await?.context("the agent said nothing")?;
        while agent.next().await?.is_some() {}
        Ok(found)
    };
    let (mut found, facts) = tokio::try_join!(disk, look(&way, fitter))?;
    if let Some(why) = compare::cannot(&facts) {
        bail!("{} cannot be moved: {why}", facts.host);
    }
    found["server"] = json!({
        "system": facts.system, "kernel": facts.kernel, "starts_by": if facts.efi { "UEFI" } else { "BIOS" },
        "units": facts.units.len(), "ports": facts.ports.len(),
    });
    Ok(found)
}

async fn check(options: &Options) -> Result<()> {
    let (agent, fitter) = tokio::try_join!(options.part("touchdown-agent"), options.part("touchdown-fitter"))?;
    options.say(&found(options, &agent, &fitter).await?);
    Ok(())
}

async fn abort(options: &Options) -> Result<()> {
    let client = Client::from_env().await?;
    ensure!(
        site::server(&client, site::LANDING, &options.of).await?.is_none(),
        "{0} was in the middle of a landing, and may be the only one that can serve: `touchdown settle SERVER --name {0}` \
         finds out",
        options.of
    );
    let things = site::clear(&client, &options.of).await?;
    options.say(&json!({"event": "removed", "things": things}));
    Ok(())
}

async fn settle(options: &Options) -> Result<()> {
    let agent = options.part("touchdown-agent").await?;
    let client = Client::from_env().await?;
    let say = |event: &Value| options.say(event);
    landing::settle(&client, &options.name, &options.way(), &agent, options.take_back, &say).await
}

async fn visitors(options: &Options) -> Result<()> {
    let agent = options.part("touchdown-agent").await?;
    let mut agent = Agent::start(&options.way(), &agent, &["visitors"]).await?;
    while let Some(event) = agent.next().await? {
        options.say(&event);
    }
    Ok(())
}

async fn approach(options: &Options) -> Result<()> {
    let (agent, receiver) = tokio::try_join!(options.part("touchdown-agent"), options.part("touchdown-receiver"))?;
    let (fitter, boot) = tokio::try_join!(options.part("touchdown-fitter"), options.part("touchdown-boot.img"))?;
    let client = Client::from_env().await?;
    let found = found(options, &agent, &fitter).await?;
    options.say(&found);
    let plan = Plan {
        name: options.name.clone(),
        size: found["size"].as_u64().context("the agent did not say how large the disk is")?,
        range: options.range.clone(),
        at: options.at.clone(),
        from: options.from.clone(),
        image: options.image.clone(),
        key: new_key().await?,
        open: options.open.clone(),
        way_on: options.way_on,
    };
    let began = Instant::now();
    let site = {
        let mut open = std::pin::pin!(Site::open(&client, &plan, receiver));
        tokio::select! {
            site = &mut open => site?,
            _ = tokio::signal::ctrl_c() => {
                // What is being made cannot be removed, so it is made first.
                eprintln!("stopping, once Virtax has made what it was asked for");
                open.await?;
                site::clear(&client, &options.name).await?;
                bail!("told to stop");
            }
        }
    };
    options.say(&json!({"event": "ready", "receiver": site.receiver, "open": site.open, "seconds": began.elapsed().as_secs_f32()}));

    let disk = serde_json::from_value(found).context("the agent did not say which disk it is")?;
    let [old_end, new_end] = tunnel::pair().context("the keys of the tunnel")?;
    let mut rehearsals = Rehearsals::new(options, &client, disk, fitter, boot);
    if let Some(to) = &site.tunnel {
        rehearsals.tunnel = Some(End { to: to.clone(), ..old_end });
        rehearsals.wishes.tunnel = Some(new_end);
    }
    let mut unsettled = false;
    let flown = fly(options, &site, &agent, &plan.key, &mut rehearsals, &mut unsettled).await;
    // What one is making cannot be found and removed, so it ends first.
    rehearsals.end().await;
    if unsettled {
        // The new server may be the only one there is.
        return flown;
    }
    if flown.is_err()
        && let Ok(said) = site.receiver_said().await
    {
        eprint!("the receiver's last words:\n{said}");
    }
    let things = site::clear(&client, &options.name).await.context("cleaning up, which `touchdown abort` tries again");
    options.say(&json!({"event": "removed", "things": things.as_ref().ok()}));
    flown.and(things.map(drop))
}

/// A key for one move, as a line.
async fn new_key() -> Result<String> {
    let mut bytes = [0; 32];
    tokio::fs::File::open("/dev/urandom").await?.read_exact(&mut bytes).await?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>() + "\n")
}

/// The rehearsals of a move: one at a time, while the copying goes on.
struct Rehearsals {
    client: Client,
    name: String,
    image: String,
    way: Way,
    disk: Found,
    wishes: Wishes,
    /// The old server's end of the tunnel to the new one.
    tunnel: Option<End>,
    /// The fitter's program, and what its boot disk holds.
    parts: Arc<(Vec<u8>, Vec<u8>)>,
    number: usize,
    /// Made by the first rehearsal.
    hangar: Arc<Mutex<Option<Hangar>>>,
    stop: watch::Sender<bool>,
    now: Option<JoinHandle<Result<Rehearsed>>>,
    /// What the last one leaves to a landing, if it passed and nothing was changed since.
    passed: Option<Passed>,
}

impl Rehearsals {
    fn new(options: &Options, client: &Client, disk: Found, fitter: Vec<u8>, boot: Vec<u8>) -> Self {
        Self {
            client: client.clone(),
            name: options.name.clone(),
            image: options.image.clone(),
            way: options.way(),
            disk,
            wishes: options.wishes.clone(),
            tunnel: None,
            parts: Arc::new((fitter, boot)),
            number: 0,
            hangar: Arc::default(),
            stop: watch::channel(false).0,
            now: None,
            passed: None,
        }
    }

    /// The name of the next copy.
    fn next(&mut self) -> String {
        self.number += 1;
        format!("{}-rehearsal-{}", self.name, self.number)
    }

    /// Starts one with the copy on `copy`.
    fn start(&mut self, copy: DiskId) {
        let copy_name = format!("{}-rehearsal-{}", self.name, self.number);
        let before = self.passed.take();
        let (client, name, image, parts) =
            (self.client.clone(), self.name.clone(), self.image.clone(), self.parts.clone());
        let (way, disk, wishes, number) = (self.way.clone(), self.disk.clone(), self.wishes.clone(), self.number);
        let (hangar, stop) = (self.hangar.clone(), self.stop.subscribe());
        let mut stopped = stop.clone();
        self.now = Some(tokio::spawn(async move {
            let mut hangar = hangar.lock().await;
            // What runs there now, and not when the move began.
            let looked = async {
                tokio::select! {
                    old = look(&way, &parts.0) => old,
                    _ = stopped.wait_for(|stop| *stop) => bail!("told to stop"),
                }
            };
            let (old, open) = tokio::join!(looked, async {
                match hangar.take() {
                    Some(hangar) => Ok(hangar),
                    None => Hangar::open(&client, &name, number, &image, parts.0.clone(), parts.1.clone(), stop).await,
                }
            });
            // The hangar is kept first, for the next rehearsal, also if this one cannot be done.
            let ready = open.context("the fitter's machine").map(|open| hangar.insert(open));
            match (ready, old.context("looking at the old server")) {
                (Ok(open), Ok(old)) => {
                    if let Some(before) = before {
                        let _ = open.throw_away(&before.prepared.start).await;
                    }
                    rehearsal::rehearse(open, &copy_name, copy, old, &disk, &wishes).await
                }
                (Err(why), _) | (_, Err(why)) => {
                    let _ = client.disk(&copy).remove().await;
                    Err(why)
                }
            }
        }));
    }

    /// The end of the one that goes on now, or never.
    async fn ended(&mut self) -> Result<Rehearsed> {
        let Some(now) = &mut self.now else {
            return std::future::pending().await;
        };
        let ended = now.await;
        self.now = None;
        let mut ended = ended.context("the rehearsal fell over")??;
        self.passed = ended.passed.take();
        Ok(ended)
    }

    async fn end(&mut self) {
        self.stop.send_replace(true);
        if self.now.is_some() {
            let _ = self.ended().await;
        }
    }
}

/// What the old server is, and what runs on it.
async fn look(way: &Way, fitter: &[u8]) -> Result<Facts> {
    let mut seen = Agent::start(way, fitter, &["look"]).await?;
    let mut event = seen.next().await?.context("the fitter said nothing")?;
    while seen.next().await?.is_some() {}
    Ok(serde_json::from_value(event["facts"].take())?)
}

fn rehearsed(number: usize, ended: Result<Rehearsed>) -> Value {
    match ended {
        Ok(rehearsed) => json!({
            "event": "rehearsed", "number": number, "passed": compare::passes(&rehearsed.found),
            "found": rehearsed.found, "changes": rehearsed.changes,
            "waits_for": rehearsed.chain, "prepare_seconds": rehearsed.preparing.as_secs_f32(), "up_seconds": rehearsed.up.map(|up| up.as_secs_f32()),
        }),
        Err(why) => json!({"event": "rehearsed", "number": number, "passed": false, "why": format!("{why:#}")}),
    }
}

/// What the next whole copy is for.
enum Next {
    /// To be kept, under this name.
    Disk(String),
    Rehearsal(String),
}

async fn fly(
    options: &Options,
    site: &Site,
    program: &[u8],
    key: &str,
    rehearsals: &mut Rehearsals,
    unsettled: &mut bool,
) -> Result<()> {
    let most = options.at_most.map(|most| most.to_string());
    let mut words = vec!["copy", &options.path, "--to", &site.receiver, "--disk", REPLICA];
    words.extend(most.iter().flat_map(|most| ["--at-most", most]));
    let mut agent = Agent::start(&options.way(), program, &words).await?;
    agent.order(key.trim()).await?;
    if let Some(before) = &options.before {
        agent.order(&format!("before {before}")).await?;
    }
    let mut orders = BufReader::new(tokio::io::stdin()).lines();
    let mut next: Option<Next> = None;
    // Whether the server's writes are held, and the disk of that copy is made.
    let mut held = false;
    let mut stopping = false;
    loop {
        tokio::select! {
            event = agent.next() => {
                let Some(mut event) = event? else {
                    ensure!(stopping, "the agent ended by itself");
                    return Ok(());
                };
                if event["event"] == "unable"
                    && let Some(Next::Rehearsal(_)) = next.take()
                {
                    rehearsals.passed = None;
                    let why = event["why"].as_str().unwrap_or_default().to_owned();
                    event = rehearsed(rehearsals.number, Err(anyhow!(why)));
                }
                if event["event"] == "found" {
                    // This is what the agent holds the disk against before a landing, and not what was found before the copy.
                    rehearsals.disk = serde_json::from_value(event.clone()).context("what the agent found")?;
                }
                if event["event"] == "cut" || event["event"] == "landed" {
                    let next = next.take().context("a cut that nobody asked for")?;
                    let (name, kept) = match &next {
                        Next::Disk(name) => (name, true),
                        Next::Rehearsal(name) => (name, false),
                    };
                    let began = Instant::now();
                    // The agent sends nothing until it is told to go on, so the receiver's disk stands still.
                    let disk = site.copy(name, kept).await.context("copying the receiver's disk")?;
                    held = event["event"] == "landed";
                    if held {
                        event["event"] = json!("held");
                    } else if !stopping {
                        agent.order("go").await?;
                    }
                    event["name"] = json!(name);
                    event["disk"] = json!(disk.to_string());
                    event["copy_ms"] = json!(began.elapsed().as_secs_f64() * 1e3);
                    if !kept && !stopping {
                        event["event"] = json!("rehearsing");
                        rehearsals.start(disk);
                    }
                }
                options.say(&event);
            }
            ended = rehearsals.ended() => options.say(&rehearsed(rehearsals.number, ended)),
            order = orders.next_line(), if !stopping => {
                let order = order?.unwrap_or_else(|| "stop".into());
                match order.split_whitespace().collect::<Vec<_>>()[..] {
                    [kind @ ("cut" | "hold"), name] if next.is_none() && !held => {
                        next = Some(Next::Disk(name.to_owned()));
                        agent.order(if kind == "cut" { "cut" } else { "land" }).await?;
                    }
                    ["land"] if next.is_none() && !held && rehearsals.now.is_none() => {
                        let ended = land(options, site, program, rehearsals, &mut agent, &mut orders, &mut stopping);
                        match ended.await? {
                            Ended::Landed(landed) => {
                                options.say(&landed);
                                // It has nothing more to do than to write down that it is fenced.
                                while let Ok(Some(event)) = agent.next().await {
                                    options.say(&event);
                                }
                                return Ok(());
                            }
                            Ended::WentAround { why, agent: there } => {
                                options.say(&json!({"event": "went_around", "why": why}));
                                ensure!(there, "without the agent the copying cannot go on");
                                if stopping {
                                    agent.order("stop").await?;
                                }
                            }
                            Ended::Unsettled(why) => {
                                *unsettled = true;
                                options.say(&json!({"event": "unsettled", "why": why}));
                                bail!("the landing has to be settled");
                            }
                        }
                    }
                    ["rehearse"] if next.is_none() && !held && rehearsals.now.is_none() => {
                        next = Some(Next::Rehearsal(rehearsals.next()));
                        agent.order("cut").await?;
                    }
                    ["fix", _, ..] => {
                        let fix = order.trim_start().trim_start_matches("fix").trim();
                        rehearsals.wishes.fixes.push(fix.to_owned());
                        // It was not there in the last rehearsal.
                        rehearsals.passed = None;
                    }
                    ["before", ..] if !held => agent.order(order.trim()).await?,
                    // Not before the copy is made, as the agent writes to the receiver's disk again after this.
                    ["thaw"] if held => {
                        held = false;
                        agent.order("thaw").await?;
                    }
                    ["stop"] => {
                        stopping = true;
                        agent.order("stop").await?;
                    }
                    [] => {}
                    _ => options.say(&json!({"event": "ignored", "order": order})),
                }
            }
            _ = tokio::signal::ctrl_c(), if !stopping => {
                stopping = true;
                agent.order("stop").await?;
            }
        }
    }
}

type Orders = Lines<BufReader<Stdin>>;

/// Lands, and hears meanwhile whether that is to be called off. `stopping` turns true when the move is to end too.
async fn land(
    options: &Options,
    site: &Site,
    program: &[u8],
    rehearsals: &Rehearsals,
    agent: &mut Agent,
    orders: &mut Orders,
    stopping: &mut bool,
) -> Result<Ended> {
    let hangar = rehearsals.hangar.lock().await;
    let (Some(hangar), Some(passed)) = (hangar.as_ref(), &rehearsals.passed) else {
        let why = "a landing needs a rehearsal that passed, with all fixes in it".to_owned();
        return Ok(Ended::WentAround { why, agent: true });
    };
    options.say(&json!({"event": "landing", "name": options.name}));
    let call_off = watch::channel(false).0;
    let landing = Landing {
        client: &rehearsals.client,
        name: &options.name,
        site,
        hangar,
        way: &options.way(),
        agent,
        program,
        fitter: &rehearsals.parts.0,
        passed,
        wishes: &rehearsals.wishes,
        tunnel: rehearsals.tunnel.as_ref(),
        longest: options.pause,
        call_off: call_off.subscribe(),
        say: &|event| options.say(event),
    };
    let mut landing = std::pin::pin!(landing.run());
    loop {
        let order = tokio::select! {
            ended = &mut landing => return Ok(ended),
            order = orders.next_line(), if !*stopping => order?.unwrap_or_else(|| "stop".into()),
            _ = tokio::signal::ctrl_c(), if !*stopping => "stop".into(),
        };
        match order.trim() {
            "around" => _ = call_off.send_replace(true),
            "stop" => {
                *stopping = true;
                call_off.send_replace(true);
            }
            "" => {}
            _ => options.say(&json!({"event": "ignored", "order": order})),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Options> {
        Options::read(&line.split(' ').map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn options_are_read() {
        let options = read("approach root@old --name shop --from 192.0.2.7/32 --from 192.0.2.8/32 --json").unwrap();
        assert_eq!((options.of.as_str(), options.name.as_str(), options.json), ("root@old", "shop", true));
        assert_eq!(options.from, ["192.0.2.7/32", "192.0.2.8/32"]);
        assert_eq!(options.ssh[0], "ssh");
        let options = read("settle root@old --name shop --take-back --json --pause 5 --open 80").unwrap();
        assert!(options.take_back && options.json && options.open.len() == 1);
        assert_eq!(options.pause, Duration::from_secs(5));
    }

    #[test]
    fn what_is_not_understood_is_not_guessed() {
        for line in [
            "approach",
            "approach old",
            "approach old --name",
            "land old",
            "check --json old",
            "check old --nam x",
            "settle old",
            "approach old --name x --pause 0",
            "approach old --name x --at-most 0",
            "approach old --name x --open http",
        ] {
            assert!(read(line).is_err(), "{line}");
        }
    }

    #[test]
    fn a_rehearsal_is_told_in_words() {
        let failed = json!({"event": "rehearsed", "passed": false, "changes": ["the card"], "found": [
            {"bad": true, "what": "nginx.service fails"}, {"bad": false, "what": "/nas is not there"}]});
        let words = in_words(&failed).unwrap();
        assert_eq!(words.lines().count(), 4, "{words}");
        assert!(words.contains("✗ nginx.service fails") && words.contains("rehearsal failed"), "{words}");
        let broken = rehearsed(1, Err(anyhow::anyhow!("no room")));
        assert!(in_words(&broken).unwrap().contains("could not be done: no room"));
    }

    #[test]
    fn a_landing_is_told_in_words() {
        let open = json!([{"port": 80, "udp": false, "at": "192.0.2.1:30080"}]);
        let landed = json!({"event": "landed", "name": "shop", "pause_ms": 4210.0, "open": open,
            "steps": {"last_blocks_ms": 160.0, "start_ms": 3300.0}});
        let words = in_words(&landed).unwrap();
        assert!(
            words.contains("shop serves") && words.contains("4.2 s") && words.contains("port 80 is at 192.0.2.1:30080")
        );
        assert!(words.contains("last blocks 0.2") && words.contains("start 3.3"), "{words}");
        let ready = in_words(&json!({"event": "ready", "receiver": "192.0.2.1:30001", "open": open})).unwrap();
        assert!(ready.ends_with("The new server will be at 192.0.2.1:30080 for port 80"), "{ready}");
    }

    #[test]
    fn who_is_passed_on_is_told_in_words() {
        let said = |event: Value| in_words(&event).unwrap();
        let on = json!({"event": "way_on", "wanted": true, "met": true, "to": "192.0.2.1:30001", "ended": 3});
        assert!(said(on).contains("passed on to the new server. 3 connections"));
        let not_yet =
            said(json!({"event": "way_on", "wanted": true, "met": false, "to": "192.0.2.1:30001", "ended": 0}));
        assert!(not_yet.contains("UDP to 192.0.2.1:30001") && !not_yet.contains("connections"), "{not_yet}");
        let who = json!([{"from": "192.0.2.7", "connections": 11, "seconds_ago": 300}]);
        let came = json!({"event": "visitors", "number": 12, "seconds_ago": 300, "met": true, "who": who, "others": 1});
        let came = said(came);
        assert!(came.starts_with("12 connections") && came.contains("5 minutes ago\n  11 from 192.0.2.7, "), "{came}");
        assert!(came.contains("and from 1 more\n  once nobody"), "{came}");
        assert!(!said(json!({"event": "visitors", "number": 0, "seconds_ago": null, "met": true})).contains("ago"));
        assert!(!read("approach old --name x --no-way-on --open 17462/udp").unwrap().way_on);
        assert!(read("approach old --name x --open 17462/udp").is_err());
    }

    #[test]
    fn a_landing_that_did_not_hold_is_said_to_be_void() {
        assert!(in_words(&json!({"event": "thawed", "held": false})).unwrap().contains("not its last state"));
        assert!(in_words(&json!({"event": "round"})).is_none());
        assert!(in_words(&json!({"event": "found", "disk": "vda", "size": 5368709120_u64})).is_none());
    }

    #[test]
    fn a_slow_database_is_told_of() {
        let passed = |seconds: f32| {
            let steps = json!([{"name": "postgresql@15-main.service", "seconds": seconds}]);
            rehearsed_in_words(&json!({"passed": true, "up_seconds": 9.0, "waits_for": steps}))
        };
        assert!(passed(14.2).contains("postgresql@15-main.service 14.2 s\n  PostgreSQL starts faster"));
        assert!(passed(14.2).ends_with("before su postgres -c 'psql -qc checkpoint'"));
        assert!(!passed(0.6).contains("checkpoint"));
    }
}
