//! `touchdown` runs on your computer. It makes what a move needs on Virtax, starts the agent on the old server, and
//! turns each moment at which the copy is whole into a disk of its own.

mod rehearsal;
mod site;
mod source;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;
use touchdown_fitter::compare;
use touchdown_fitter::facts::Facts;
use virtax::{Client, DiskId};

use rehearsal::{Hangar, Rehearsed, Wishes};
use site::{Plan, REPLICA, Site};
use source::{Agent, Way};

const USAGE: &str = "usage:
  touchdown check SERVER
      whether SERVER can be moved while it runs
  touchdown approach SERVER --name NAME
      copies the disk of SERVER into Virtax and keeps the copy up to date. Then, for each line on standard input:
        rehearse   lands on a throwaway copy, on a network with no way out, and says what it lacks of the server
        fix WORDS  has WORDS run by a shell in every copy from now on, before it starts, to put right what it lacks
        cut DISK   makes a disk called DISK that holds what the server's disk holds at one moment
        land DISK  the same, and holds the server's writes from then on, until `thaw` or for 60 seconds
        thaw       lets the server go on
        stop       ends the move, as the end of the input and Ctrl-C do. The disks that were made stay
  touchdown abort NAME
      removes what a move left on Virtax

SERVER is what ssh takes: USER@HOST, or a name from your ssh configuration. The user is root, or may use sudo without
a password. The cluster is the one that VIRTAX_API and VIRTAX_API_KEY name.

options:
  --ssh COMMAND     the ssh command, with its options (ssh)
  --path PATH       a path on the disk to move (/)
  --range RANGE     the cluster's range that the receiver's public port comes from (any)
  --from BLOCK      who may reach the receiver, such as 192.0.2.7/32 (everyone); may be given more than once
  --at ADDRESS      where SERVER reaches the cluster, if not at the address the cluster knows
  --image IMAGE     what the receiver's machine starts from: any image with a shell (docker.io/library/busybox:1.37)
  --parts FOLDER    where the other parts of touchdown are (the folder of this program)
  --check WORDS     what a shell in the copy has to run with success for a rehearsal to pass; more than once if need be
  --cpus NUMBER     processors of the copy's machine (as many as SERVER has)
  --memory MIB      memory of the copy's machine (as much as SERVER has)
  --json            every event as a line of JSON";

#[tokio::main]
async fn main() -> ExitCode {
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
}

impl Options {
    fn read(words: &[String]) -> Result<Self> {
        let [command, of, rest @ ..] = words else {
            bail!("what to do, and with which server?");
        };
        ensure!(["check", "approach", "abort"].contains(&command.as_str()), "there is no command {command}");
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
        };
        let mut rest = rest.iter();
        while let Some(word) = rest.next() {
            if word == "--json" {
                options.json = true;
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
                "--cpus" => options.wishes.cpus = Some(value.parse().context("--cpus")?),
                "--memory" => options.wishes.memory = Some(value.parse().context("--memory")?),
                _ => bail!("there is no option {word}"),
            }
        }
        ensure!(command != "approach" || !options.name.is_empty(), "approach needs a --name for the move");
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
        "ready" => format!("the receiver runs on Virtax, at {}", text("receiver")),
        "tracking" => "the agent sees every write from now on".into(),
        "progress" => format!("  {:3.0}% copied", 100.0 * number("done") / number("of").max(1.0)),
        "copied" => format!("first round done: {:.1} GiB in {:.0} s", gib(number("sent")), number("seconds")),
        "cut" => format!(
            "{}: a whole copy, checked, as disk {}. Writes were held for {:.0} ms",
            text("name"),
            text("disk"),
            number("frozen_ms")
        ),
        "landed" => format!("{}: a whole copy, checked, as disk {}. Writes are held", text("name"), text("disk")),
        "thawed" if event["held"] == true => "the old server goes on".into(),
        "thawed" => "the old server had been let go before, so what landed is not its last state".into(),
        "rehearsing" => "rehearsing: the copy is fitted and started, which takes a minute or so".into(),
        "rehearsed" => rehearsed_in_words(event),
        "removed" => format!("removed {} things from Virtax", number("things")),
        "failed" => format!("failed: {}", text("why")),
        _ => return None,
    })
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
        "rehearsal passed: the copy has all that the old server has".into()
    } else {
        "rehearsal failed: put this right, on the old server or with `fix`, and rehearse again".into()
    });
    lines.join("\n")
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
    let found = found(options, &agent, &fitter).await?;
    options.say(&found);
    Ok(())
}

async fn abort(options: &Options) -> Result<()> {
    let things = site::clear(&Client::from_env().await?, &options.of).await?;
    options.say(&json!({"event": "removed", "things": things}));
    Ok(())
}

async fn approach(options: &Options) -> Result<()> {
    let (agent, receiver) = tokio::try_join!(options.part("touchdown-agent"), options.part("touchdown-receiver"))?;
    let (fitter, boot) = tokio::try_join!(options.part("touchdown-fitter"), options.part("touchdown-boot.img"))?;
    let client = Client::from_env().await?;
    let found = found(options, &agent, &fitter).await?;
    let plan = Plan {
        name: options.name.clone(),
        size: found["size"].as_u64().context("the agent did not say how large the disk is")?,
        range: options.range.clone(),
        at: options.at.clone(),
        from: options.from.clone(),
        image: options.image.clone(),
        key: new_key().await?,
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
    options.say(&json!({"event": "ready", "receiver": site.receiver, "seconds": began.elapsed().as_secs_f32()}));

    let disk = found["disk"].as_str().context("the agent did not say which disk it is")?;
    let mut rehearsals = Rehearsals::new(options, &client, disk, fitter, boot);
    let flown = fly(options, &site, &agent, &plan.key, &mut rehearsals).await;
    // What one is making cannot be found and removed, so it ends first.
    rehearsals.end().await;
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
    disk: String,
    wishes: Wishes,
    /// The fitter's program, and what its boot disk holds.
    parts: Arc<(Vec<u8>, Vec<u8>)>,
    number: usize,
    /// Made by the first rehearsal.
    hangar: Arc<Mutex<Option<Hangar>>>,
    stop: watch::Sender<bool>,
    now: Option<JoinHandle<Result<Rehearsed>>>,
}

impl Rehearsals {
    fn new(options: &Options, client: &Client, disk: &str, fitter: Vec<u8>, boot: Vec<u8>) -> Self {
        Self {
            client: client.clone(),
            name: options.name.clone(),
            image: options.image.clone(),
            way: options.way(),
            disk: disk.to_owned(),
            wishes: options.wishes.clone(),
            parts: Arc::new((fitter, boot)),
            number: 0,
            hangar: Arc::default(),
            stop: watch::channel(false).0,
            now: None,
        }
    }

    /// The name of the next copy.
    fn next(&mut self) -> String {
        self.number += 1;
        format!("{}-rehearsal-{}", self.name, self.number)
    }

    /// Starts one with the copy on `copy`.
    fn start(&mut self, copy: DiskId) {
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
                    None => {
                        Hangar::open(&client, &name, number, &image, parts.0.clone(), parts.1.clone(), stop).await
                    }
                }
            });
            // The hangar is kept first, for the next rehearsal, also if this one cannot be done.
            let ready = open.context("the fitter's machine").map(|open| hangar.insert(open));
            match (ready, old.context("looking at the old server")) {
                (Ok(open), Ok(old)) => open.rehearse(number, copy, &old, &disk, &wishes).await,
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
        ended.context("the rehearsal fell over")?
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
            "fit_seconds": rehearsed.fitting.as_secs_f32(), "flight_seconds": rehearsed.flight.as_secs_f32(),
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
    agent: &[u8],
    key: &str,
    rehearsals: &mut Rehearsals,
) -> Result<()> {
    let words = ["copy", &options.path, "--to", &site.receiver, "--disk", REPLICA];
    let mut agent = Agent::start(&options.way(), agent, &words).await?;
    agent.order(key.trim()).await?;
    let mut orders = BufReader::new(tokio::io::stdin()).lines();
    let mut next: Option<Next> = None;
    // Whether the server's writes are held, and the disk of that copy is made.
    let mut landed = false;
    let mut stopping = false;
    loop {
        tokio::select! {
            event = agent.next() => {
                let Some(mut event) = event? else {
                    ensure!(stopping, "the agent ended by itself");
                    return Ok(());
                };
                if event["event"] == "cut" || event["event"] == "landed" {
                    let next = next.take().context("a cut that nobody asked for")?;
                    let (name, kept) = match &next {
                        Next::Disk(name) => (name, true),
                        Next::Rehearsal(name) => (name, false),
                    };
                    let began = Instant::now();
                    // The agent sends nothing until it is told to go on, so the receiver's disk stands still.
                    let disk = site.copy(name, kept).await.context("copying the receiver's disk")?;
                    landed = event["event"] == "landed";
                    if !landed && !stopping {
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
                    [kind @ ("cut" | "land"), name] if next.is_none() && !landed => {
                        next = Some(Next::Disk(name.to_owned()));
                        agent.order(kind).await?;
                    }
                    ["rehearse"] if next.is_none() && !landed && rehearsals.now.is_none() => {
                        next = Some(Next::Rehearsal(rehearsals.next()));
                        agent.order("cut").await?;
                    }
                    ["fix", _, ..] => {
                        let fix = order.trim_start().trim_start_matches("fix").trim();
                        rehearsals.wishes.fixes.push(fix.to_owned());
                    }
                    // Not before the copy is made, as the agent writes to the receiver's disk again after this.
                    ["thaw"] if landed => {
                        landed = false;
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
    }

    #[test]
    fn what_is_not_understood_is_not_guessed() {
        for line in ["approach", "approach old", "approach old --name", "land old", "check --json old", "check old --nam x"] {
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
    fn a_landing_that_did_not_hold_is_said_to_be_void() {
        assert!(in_words(&json!({"event": "thawed", "held": false})).unwrap().contains("not its last state"));
        assert!(in_words(&json!({"event": "round"})).is_none());
    }
}
