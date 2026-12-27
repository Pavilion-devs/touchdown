//! `touchdown` runs on your computer. It makes what a move needs on Virtax, starts the agent on the old server, and
//! turns each moment at which the copy is whole into a disk of its own.

mod site;
mod source;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use virtax::Client;

use site::{Plan, REPLICA, Site};
use source::{Agent, Way};

const USAGE: &str = "usage:
  touchdown check SERVER
      whether SERVER can be moved while it runs
  touchdown approach SERVER --name NAME
      copies the disk of SERVER into Virtax and keeps the copy up to date. Then, for each line on standard input:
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
  --parts FOLDER    where touchdown-agent and touchdown-receiver are (the folder of this program)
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

#[derive(Debug, PartialEq)]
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
        "found" => format!("{} can be moved while it runs: {:.1} GiB", text("disk"), gib(number("size"))),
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
        "removed" => format!("removed {} things from Virtax", number("things")),
        "failed" => format!("failed: {}", text("why")),
        _ => return None,
    })
}

async fn found(options: &Options, agent: &[u8]) -> Result<Value> {
    let mut agent = Agent::start(&options.way(), agent, &["check", &options.path]).await?;
    let found = agent.next().await?.context("the agent said nothing")?;
    while agent.next().await?.is_some() {}
    Ok(found)
}

async fn check(options: &Options) -> Result<()> {
    let found = found(options, &options.part("touchdown-agent").await?).await?;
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
    let client = Client::from_env().await?;
    let found = found(options, &agent).await?;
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

    let flown = fly(options, &site, &agent, &plan.key).await;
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

async fn fly(options: &Options, site: &Site, agent: &[u8], key: &str) -> Result<()> {
    let words = ["copy", &options.path, "--to", &site.receiver, "--disk", REPLICA];
    let mut agent = Agent::start(&options.way(), agent, &words).await?;
    agent.order(key.trim()).await?;
    let mut orders = BufReader::new(tokio::io::stdin()).lines();
    // The disk that the next whole copy becomes.
    let mut next: Option<String> = None;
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
                    let name = next.take().context("a cut that nobody asked for")?;
                    let began = Instant::now();
                    // The agent sends nothing until it is told to go on, so the receiver's disk stands still.
                    let disk = site.copy(&name).await.context("copying the receiver's disk")?;
                    landed = event["event"] == "landed";
                    if !landed && !stopping {
                        agent.order("go").await?;
                    }
                    event["name"] = json!(name);
                    event["disk"] = json!(disk.to_string());
                    event["copy_ms"] = json!(began.elapsed().as_secs_f64() * 1e3);
                }
                options.say(&event);
            }
            order = orders.next_line(), if !stopping => {
                let order = order?.unwrap_or_else(|| "stop".into());
                match order.split_whitespace().collect::<Vec<_>>()[..] {
                    [kind @ ("cut" | "land"), name] if next.is_none() && !landed => {
                        next = Some(name.to_owned());
                        agent.order(kind).await?;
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
    fn a_landing_that_did_not_hold_is_said_to_be_void() {
        assert!(in_words(&json!({"event": "thawed", "held": false})).unwrap().contains("not its last state"));
        assert!(in_words(&json!({"event": "round"})).is_none());
    }
}
