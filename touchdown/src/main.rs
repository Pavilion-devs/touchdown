//! `touchdown` runs on your computer. It makes what a move needs on Virtax, starts the agent on the old server, and
//! turns each moment at which the copy is whole into a disk of its own. And it lands: it has a machine on Virtax take the
//! old server's place.

mod forks;
mod hangar;
mod heard;
mod landing;
mod mcp;
mod moves;
mod rehearsal;
mod site;
mod source;
mod tools;
mod words;

use std::collections::VecDeque;
use std::io::{IsTerminal as _, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader, Lines, Stdin};
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::{Mutex, Notify, watch};
use tokio::task::JoinHandle;
use touchdown_fitter::compare;
use touchdown_fitter::facts::Facts;
use touchdown_wire::tunnel::{self, End};
use virtax::{Client, DiskId, NetworkId};

use hangar::{Found, Hangar, Waiting, Wishes};
use landing::{Ended, Landing};
use moves::Move;
use rehearsal::{Passed, Rehearsed};
use site::{Opening, Plan, REPLICA, Site};
use source::{Agent, Way};
use words::in_words;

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
  touchdown mcp [OPTIONS]
      serves a coding agent, by the Model Context Protocol on standard input and output. It can do all of the above, but
      a landing has to be allowed by you. The options go along with all that it does
  touchdown heard
      for Claude Code, which runs this with each message that you send (its hook UserPromptSubmit). So you can allow a
      landing by sending the name of the move, where the app shows no form, as on a phone
  touchdown moves
      the moves that an agent began on this computer, and where each stands
  touchdown tell NAME ORDER
      gives a line, such as `rehearse`, `around` or `stop`, to a move that an agent began. With `land` it asks you first,
      and tells what comes of it
  touchdown fork NAME [--copies NUMBER] [--open PORT]
      starts running copies of a server that has landed, all out of one moment of it, with its memory, to try things on.
      A copy has no way out, and only the ports that --open names lead to it. The server stands still for that moment.
      With --end all its copies are removed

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
  --follow          for a server whose only data is in PostgreSQL: the new one starts before the landing, and its database
                    follows the old one's. So it only has to take over while nobody is served. Where that cannot be, it
                    says why, and lands as without this. What is written to /var/log meanwhile stays on SERVER
  --early SERVICE   with --follow: this one may run on the new server before the landing too, while the database there can only
                    be read, so nobody waits for its start. Only for a program that does nothing by itself and keeps
                    nothing that it has read, as it must not matter that it runs twice for a while
  --at-most MBIT    how many Mbit/s of SERVER's line the copy may take while people are served, as they come by the same line
                    (as many as there are). While SERVER is held, it takes all there is
  --pause SECONDS   how long nobody may be served during a landing before it is called off (60)
  --copies NUMBER   for `fork`: how many (1)
  --end             for `fork`: removes them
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
    let agents = match &words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["mcp", ..] => Some(mcp(&words[1..]).await),
        ["heard"] => Some(heard::heard()),
        ["moves"] => Some(moves()),
        ["tell", name, order @ ..] if !order.is_empty() => Some(tell(name, &order.join(" ")).await),
        _ => None,
    };
    if let Some(ended) = agents {
        return match ended {
            Ok(()) => ExitCode::SUCCESS,
            Err(why) => {
                eprintln!("touchdown: {why:#}");
                ExitCode::FAILURE
            }
        };
    }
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
        "fork" => fork(&options).await,
        _ => abort(&options).await,
    };
    if let Err(why) = ran {
        options.say(&json!({"event": "failed", "why": format!("{why:#}")}));
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// A connection of its own, which is given up after half a minute without an answer.
const SSH: &str = "ssh -o ServerAliveInterval=10 -o ServerAliveCountMax=3 -o ControlMaster=no -o ControlPath=none";

async fn mcp(options: &[String]) -> Result<()> {
    let own = ["--json", "--brief", "--name", "--take-back"];
    ensure!(
        !options.iter().any(|option| own.contains(&option.as_str())),
        "the agent says that itself: {}",
        own.join(", ")
    );
    let mut options = options.to_vec();
    if !options.iter().any(|option| option == "--ssh") {
        // Nobody is there to type a password.
        options.extend(["--ssh".into(), format!("{SSH} -o BatchMode=yes")]);
    }
    let words: Vec<_> = ["check".into(), "server".into()].into_iter().chain(options.iter().cloned()).collect();
    Options::read(&words)?;
    mcp::serve(options).await
}

fn moves() -> Result<()> {
    let all = Move::all()?;
    for one in &all {
        let stand = one.stand()?;
        println!("{}, from {}: {}", one.name, stand.server, stand.in_words());
    }
    if all.is_empty() {
        println!("no agent began a move on this computer");
    }
    Ok(())
}

/// Gives an order to a move that an agent began, and tells what comes of it.
async fn tell(name: &str, order: &str) -> Result<()> {
    let one = Move::named(name)?;
    let order = order.trim();
    if order == "land" {
        let question = one.before_landing()?;
        ensure!(std::io::stdin().is_terminal(), "a landing is allowed by a person, at a terminal");
        println!("{question}\n\nType {name} to land:");
        let mut typed = String::new();
        std::io::stdin().read_line(&mut typed)?;
        ensure!(typed.trim() == name, "nothing was done");
        ensure!(
            one.before_landing()? == question,
            "nothing was done, as the move has changed meanwhile: see `touchdown moves`"
        );
    }
    one.order(order).await?;
    let mut told = 0;
    loop {
        let stand = one.stand()?;
        for line in stand.since.iter().skip(told) {
            println!("{line}");
        }
        told = told.max(stand.since.len());
        if !stand.busy() {
            println!("{}", stand.in_words());
            return Ok(());
        }
        tokio::select! {
            () = tokio::time::sleep(Duration::from_millis(300)) => {}
            _ = tokio::signal::ctrl_c(), if stand.landing => {
                println!("calling the landing off");
                one.order("around").await?;
                told = 0;
            }
        }
    }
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
    /// Without those events of which there is one every second.
    brief: bool,
    wishes: Wishes,
    open: Vec<Opening>,
    pause: Duration,
    /// How many Mbit a second the copy may take.
    at_most: Option<u32>,
    before: Option<String>,
    follow: bool,
    take_back: bool,
    way_on: bool,
    copies: usize,
    end: bool,
}

impl Options {
    fn read(words: &[String]) -> Result<Self> {
        let [command, of, rest @ ..] = words else {
            bail!("what to do, and with which server?");
        };
        ensure!(
            ["check", "approach", "settle", "visitors", "abort", "fork"].contains(&command.as_str()),
            "there is no command {command}"
        );
        ensure!(!of.starts_with('-'), "{command} needs to know with what first, and then come the options");
        let mut options = Self {
            command: command.clone(),
            of: of.clone(),
            name: String::new(),
            ssh: SSH.split(' ').map(String::from).collect(),
            path: "/".into(),
            range: None,
            from: vec![],
            at: None,
            image: "docker.io/library/busybox:1.37".into(),
            parts: None,
            json: false,
            brief: false,
            wishes: Wishes::default(),
            open: vec![],
            pause: Duration::from_secs(60),
            at_most: None,
            before: None,
            follow: false,
            take_back: false,
            way_on: true,
            copies: 1,
            end: false,
        };
        let mut rest = rest.iter();
        while let Some(word) = rest.next() {
            match word.as_str() {
                "--json" => options.json = true,
                "--brief" => options.brief = true,
                "--follow" => options.follow = true,
                "--take-back" => options.take_back = true,
                "--no-way-on" => options.way_on = false,
                "--end" => options.end = true,
                _ => {}
            }
            if ["--json", "--brief", "--follow", "--take-back", "--no-way-on", "--end"].contains(&word.as_str()) {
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
                "--early" => options.wishes.early.push(value),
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
                "--copies" => {
                    options.copies = value.parse().context("--copies")?;
                    ensure!((1..=50).contains(&options.copies), "--copies is from 1 to 50");
                }
                "--cpus" => options.wishes.cpus = Some(value.parse().context("--cpus")?),
                "--memory" => options.wishes.memory = Some(value.parse().context("--memory")?),
                _ => bail!("there is no option {word}"),
            }
        }
        ensure!(
            (!options.way_on && command != "fork")
                || !options.open.iter().any(|open| open.udp && open.port == tunnel::PORT),
            "UDP port {} is the one by which the old server passes people on. A copy must not have it, and a server only \
             with --no-way-on, which lands without that",
            tunnel::PORT
        );
        let named = !["approach", "settle"].contains(&command.as_str()) || !options.name.is_empty();
        ensure!(named, "{command} needs the --name of the move");
        ensure!(options.follow || options.wishes.early.is_empty(), "--early goes with --follow");
        Ok(options)
    }

    fn way(&self) -> Way {
        Way { ssh: self.ssh.clone(), server: self.of.clone() }
    }

    async fn part(&self, name: &str) -> Result<Vec<u8>> {
        let folder = match &self.parts {
            Some(folder) => folder.clone(),
            // What was started may be a link to it.
            None => std::env::current_exe()?.canonicalize()?.parent().context("this program is in no folder")?.into(),
        };
        let path = folder.join(name);
        tokio::fs::read(&path).await.with_context(|| format!("reading {}", path.display()))
    }

    fn say(&self, event: &Value) {
        let line = match self.json {
            true if self.brief && event["event"] == "round" => None,
            true => Some(event.to_string()),
            false => in_words(event),
        };
        // If nobody listens any more, or the disk is full, a landing must not end over it.
        if let Some(line) = line {
            let _ = writeln!(std::io::stdout(), "{line}");
        }
    }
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

async fn fork(options: &Options) -> Result<()> {
    let client = Client::from_env().await?;
    let name = &options.of;
    if options.end {
        let copies = forks::end(&client, name).await?;
        options.say(&json!({"event": "ended_forks", "name": name, "copies": copies}));
        return Ok(());
    }
    let say = |event: &Value| options.say(event);
    forks::make(&client, name, options.copies, &options.open, options.range.as_deref(), &say).await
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
        follow: options.follow,
    };
    let began = Instant::now();
    // From here on to the end, as one that comes while something else is waited for counts too.
    let mut interrupt = signal(SignalKind::interrupt())?;
    let site = {
        let mut open = std::pin::pin!(Site::open(&client, &plan, receiver));
        tokio::select! {
            site = &mut open => site?,
            _ = interrupt.recv() => {
                // What is being made cannot be removed, so it is made first.
                let _ = writeln!(std::io::stderr(), "stopping, once Virtax has made what it was asked for");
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
    if let Some((network, place)) = &site.follow {
        rehearsals.network = Some(network.clone());
        rehearsals.wishes.follow = Some(place.clone());
    }
    let mut unsettled = false;
    let flown = fly(options, &site, &agent, &plan.key, &mut rehearsals, &mut interrupt, &mut unsettled).await;
    // What one is making cannot be found and removed, so it ends first.
    rehearsals.end().await;
    if unsettled {
        // The new server may be the only one there is.
        return flown;
    }
    if flown.is_err()
        && let Ok(said) = site.receiver_said().await
    {
        let _ = write!(std::io::stderr(), "the receiver's last words:\n{said}");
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
    /// The new server's network, if there is one before the first rehearsal, which makes it otherwise.
    network: Option<NetworkId>,
    /// The new server, when it starts before the landing.
    follower: Follower,
    /// Whether the agent says that this could take over in a moment.
    near: bool,
    /// When to try again with another one, as something changed that this one does not hear of.
    again: Option<tokio::time::Instant>,
    /// How often that was since the last rehearsal.
    changed: u32,
}

/// The new server that starts before the landing, as its database follows the old one's.
enum Follower {
    None,
    /// There was a rehearsal that passed, and it comes as soon as the agent can make a cut for it.
    Wanted,
    /// With what tells it that it is not wanted any more.
    Starts(JoinHandle<Result<Waiting>>, Arc<Notify>),
    There(Box<Waiting>),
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
            network: None,
            follower: Follower::None,
            near: false,
            again: None,
            changed: 0,
        }
    }

    /// Starts the new server, with the copy on `disk`, as far as its database.
    fn start_to_follow(&mut self, disk: DiskId) {
        let (hangar, passed) = (self.hangar.clone(), self.passed.clone());
        let (name, wishes) = (self.name.clone(), self.wishes.clone());
        self.near = false;
        let unwanted = Arc::new(Notify::new());
        let ends = unwanted.clone();
        let starts = tokio::spawn(async move {
            let hangar = hangar.lock().await;
            let (Some(hangar), Some(passed)) = (hangar.as_ref(), passed) else { bail!("no rehearsal passed") };
            let mut waiting = match hangar.take_off(&name, &passed.prepared, &wishes, false).await {
                Ok(waiting) => waiting,
                Err(why) => {
                    let _ = hangar.throw_away(&disk).await;
                    return Err(why);
                }
            };
            let until = tokio::time::Instant::now() + hangar::PATIENCE;
            let there = async {
                waiting.give_to_follow(disk).await?;
                waiting.ear.wait_for(&["fitted"], until).await
            };
            let there = tokio::select! {
                // First, so that the disk is known to be one of its own before it is removed.
                biased;
                there = there => there,
                () = ends.notified() => Err(anyhow!("it is not wanted any more")),
            };
            match there {
                Ok(_) => Ok(waiting),
                Err(why) => {
                    waiting.remove().await?;
                    Err(why)
                }
            }
        });
        self.follower = Follower::Starts(starts, unwanted);
    }

    /// That the new server has its disk, or why not. Never, if none is on its way.
    async fn follower_starts(&mut self) -> Result<()> {
        let Follower::Starts(starts, _) = &mut self.follower else {
            return std::future::pending().await;
        };
        let started = starts.await;
        self.follower = Follower::None;
        self.follower = Follower::There(Box::new(started.context("the start of the new server fell over")??));
        Ok(())
    }

    /// Removes the new server that started before the landing, if there is one. The agent is told so when there is any.
    async fn without_follower(&mut self, agent: &mut Agent) -> Result<()> {
        self.again = None;
        if matches!(self.follower, Follower::Starts(..) | Follower::There(_)) {
            // One that has ended keeps nothing for it, and that it has ended is heard next.
            let _ = agent.order("unfollow").await;
        }
        if let Follower::Starts(_, unwanted) = &self.follower {
            unwanted.notify_one();
            // One that cannot start is gone by then.
            let _ = self.follower_starts().await;
        }
        match std::mem::replace(&mut self.follower, Follower::None) {
            Follower::There(waiting) => {
                waiting.remove().await.context("removing the new server that was there before the landing")
            }
            _ => Ok(()),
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
        let (hangar, stop, network) = (self.hangar.clone(), self.stop.subscribe(), self.network.clone());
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
                    None => Hangar::open(&client, &name, number, &image, (*parts).clone(), network, stop).await,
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

    /// What comes of whatever goes on now.
    async fn news(&mut self) -> News {
        // One at a time, as a rehearsal removes the new server that is there before the landing.
        if self.now.is_some() {
            return News::Rehearsed(self.ended().await.map(Box::new));
        }
        match self.again {
            Some(again) if matches!(self.follower, Follower::None) => {
                tokio::time::sleep_until(again).await;
                self.again = None;
                News::Again
            }
            _ => News::Starts(self.follower_starts().await),
        }
    }

    /// Has another one start after a while. Each costs a cut and a start, so where something changes all the time that while
    /// gets longer. Answers how long it is.
    fn try_again(&mut self) -> Option<Duration> {
        self.passed.as_ref()?;
        let wait = Duration::from_secs(15 << self.changed.min(6)).min(Duration::from_secs(600));
        self.changed += 1;
        self.again = Some(tokio::time::Instant::now() + wait);
        Some(wait)
    }

    async fn end(&mut self) {
        self.stop.send_replace(true);
        if self.now.is_some() {
            let _ = self.ended().await;
        }
        if let Follower::Starts(_, unwanted) = &self.follower {
            unwanted.notify_one();
            let _ = self.follower_starts().await;
        }
    }
}

enum News {
    Rehearsed(Result<Box<Rehearsed>>),
    /// The new server got its disk before the landing, or did not.
    Starts(Result<()>),
    /// It is time to try again with another one.
    Again,
}

/// What the old server is, and what runs on it.
async fn look(way: &Way, fitter: &[u8]) -> Result<Facts> {
    let mut seen = Agent::start(way, fitter, &["look"]).await?;
    let mut event = seen.next().await?.context("the fitter said nothing")?;
    while seen.next().await?.is_some() {}
    Ok(serde_json::from_value(event["facts"].take())?)
}

fn rehearsed(number: usize, ended: Result<Box<Rehearsed>>) -> Value {
    match ended {
        Ok(rehearsed) => json!({
            "event": "rehearsed", "number": number, "passed": compare::passes(&rehearsed.found),
            "found": rehearsed.found, "changes": rehearsed.changes,
            "waits_for": rehearsed.chain, "late": rehearsed.late, "prepare_seconds": rehearsed.preparing.as_secs_f32(), "up_seconds": rehearsed.up.map(|up| up.as_secs_f32()),
        }),
        Err(why) => json!({"event": "rehearsed", "number": number, "passed": false, "why": format!("{why:#}")}),
    }
}

/// How long the agent may take to pass people on, once the new server has opened.
const PASSES_ON: Duration = Duration::from_secs(60);
/// And how long to end after that.
const ENDS: Duration = Duration::from_secs(5);

/// What the next whole copy is for.
enum Next {
    /// To be kept, under this name.
    Disk(String),
    Rehearsal(String),
    /// The new server that starts before the landing.
    Follower,
}

fn not_following(why: &str) -> Value {
    json!({"event": "not_following", "why": why})
}

async fn fly(
    options: &Options,
    site: &Site,
    program: &[u8],
    key: &str,
    rehearsals: &mut Rehearsals,
    interrupt: &mut Signal,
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
    // What has to wait for the copy of a new server that follows, which nobody asked for in so many words.
    let mut later: VecDeque<String> = VecDeque::new();
    let mut next: Option<Next> = None;
    // Whether the server's writes are held, and the disk of that copy is made.
    let mut held = false;
    let mut stopping = false;
    loop {
        if matches!(rehearsals.follower, Follower::Wanted)
            && next.is_none()
            && !held
            && !stopping
            && rehearsals.now.is_none()
        {
            next = Some(Next::Follower);
            agent.order("follow").await?;
        }
        tokio::select! {
            event = agent.next() => {
                let Some(mut event) = event? else {
                    ensure!(stopping, "the agent ended by itself");
                    return Ok(());
                };
                let why = event["why"].as_str().unwrap_or_default().to_owned();
                if event["event"] == "unable" {
                    match next.take() {
                        Some(Next::Rehearsal(_)) => {
                            rehearsals.passed = None;
                            event = rehearsed(rehearsals.number, Err(anyhow!(why)));
                        }
                        Some(Next::Follower) => {
                            rehearsals.follower = Follower::None;
                            event = not_following(&why);
                            // One followed before, so what is in the way came since then, and may be gone again soon.
                            if !stopping
                                && rehearsals.changed > 0
                                && let Some(wait) = rehearsals.try_again()
                            {
                                event["again_seconds"] = json!(wait.as_secs());
                            }
                        }
                        _ => {}
                    }
                } else if event["event"] == "not_following" {
                    rehearsals.without_follower(&mut agent).await?;
                    if !stopping && let Some(wait) = rehearsals.try_again() {
                        event["again_seconds"] = json!(wait.as_secs());
                    }
                } else if event["event"] == "following" {
                    rehearsals.near = true;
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
                        Next::Follower => (&options.name, false),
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
                    if matches!(next, Next::Follower) && !stopping {
                        event["event"] = json!("starts_to_follow");
                        rehearsals.start_to_follow(disk);
                    } else if !kept && !stopping {
                        event["event"] = json!("rehearsing");
                        rehearsals.start(disk);
                    }
                }
                options.say(&event);
            }
            news = rehearsals.news() => match news {
                News::Rehearsed(ended) => {
                    options.say(&rehearsed(rehearsals.number, ended));
                    if options.follow && rehearsals.passed.is_some() {
                        rehearsals.follower = Follower::Wanted;
                        rehearsals.changed = 0;
                    }
                }
                News::Again => rehearsals.follower = Follower::Wanted,
                News::Starts(Ok(())) => {}
                News::Starts(Err(why)) => {
                    let _ = agent.order("unfollow").await;
                    options.say(&not_following(&format!("{why:#}")));
                }
            },
            order = next_order(&mut later, next.is_none(), &mut orders), if !stopping => {
                let order = order?.unwrap_or_else(|| "stop".into());
                match order.split_whitespace().collect::<Vec<_>>()[..] {
                    ["land" | "rehearse" | "cut" | "hold" | "fix" | "before", ..]
                        if matches!(next, Some(Next::Follower)) =>
                    {
                        later.push_back(order);
                    }
                    ["around"] if later.iter().any(|later| later.trim() == "land") => {
                        options.say(&ordered(&order));
                        later.retain(|later| later.trim() != "land");
                        options.say(&json!({"event": "went_around", "why": "told to go around before it began"}));
                    }
                    [kind @ ("cut" | "hold"), name] if next.is_none() && !held => {
                        options.say(&ordered(&order));
                        next = Some(Next::Disk(name.to_owned()));
                        agent.order(if kind == "cut" { "cut" } else { "land" }).await?;
                    }
                    ["land"] if next.is_none() && !held && rehearsals.now.is_none() => {
                        options.say(&ordered(&order));
                        let follower = match std::mem::replace(&mut rehearsals.follower, Follower::None) {
                            Follower::There(waiting) if rehearsals.near => Some(*waiting),
                            other => {
                                rehearsals.follower = other;
                                rehearsals.without_follower(&mut agent).await?;
                                None
                            }
                        };
                        let (agent, orders) = (&mut agent, &mut orders);
                        let ended = land(
                            options,
                            site,
                            program,
                            rehearsals,
                            follower,
                            agent,
                            orders,
                            interrupt,
                            &mut stopping,
                        );
                        match ended.await? {
                            Ended::Landed(landed) => {
                                options.say(&landed);
                                // It has nothing more to do than to write down that it is fenced, and to pass people on.
                                let mut done = false;
                                while let Ok(Ok(Some(event))) =
                                    tokio::time::timeout(if done { ENDS } else { PASSES_ON }, agent.next()).await
                                {
                                    done |= event["event"] == "way_on" || event["event"] == "no_way_on";
                                    options.say(&event);
                                }
                                if !done {
                                    // It was lost before that, or the connection to it.
                                    landing::moved(&options.way(), program, &|event| options.say(event)).await;
                                }
                                return Ok(());
                            }
                            Ended::WentAround { why, agent: there } => {
                                options.say(&json!({"event": "went_around", "why": why}));
                                ensure!(there, "without the agent the copying cannot go on");
                                if stopping {
                                    agent.order("stop").await?;
                                } else if options.follow && rehearsals.passed.is_some() {
                                    rehearsals.follower = Follower::Wanted;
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
                        options.say(&ordered(&order));
                        // There may not be room for both, and the next one starts as this rehearsal says.
                        rehearsals.without_follower(&mut agent).await?;
                        next = Some(Next::Rehearsal(rehearsals.next()));
                        agent.order("cut").await?;
                    }
                    // Not while a rehearsal goes on, which would pass without this in it.
                    ["fix", _, ..] if next.is_none() && !held && rehearsals.now.is_none() => {
                        options.say(&ordered(&order));
                        let fix = order.trim_start().trim_start_matches("fix").trim();
                        rehearsals.wishes.fixes.push(fix.to_owned());
                        // It was not there in the last rehearsal.
                        rehearsals.passed = None;
                        rehearsals.without_follower(&mut agent).await?;
                    }
                    ["before", ..] if !held => {
                        options.say(&ordered(&order));
                        agent.order(order.trim()).await?;
                    }
                    // Not before the copy is made, as the agent writes to the receiver's disk again after this.
                    ["thaw"] if held => {
                        options.say(&ordered(&order));
                        held = false;
                        agent.order("thaw").await?;
                    }
                    ["stop"] => {
                        options.say(&ordered(&order));
                        stopping = true;
                        agent.order("stop").await?;
                    }
                    [] => {}
                    _ => options.say(&json!({"event": "ignored", "order": order})),
                }
            }
            _ = interrupt.recv(), if !stopping => {
                stopping = true;
                agent.order("stop").await?;
            }
        }
    }
}

/// The next order: one that had to wait, once nothing else goes on, or a new one.
async fn next_order(later: &mut VecDeque<String>, free: bool, orders: &mut Orders) -> std::io::Result<Option<String>> {
    if free && let Some(order) = later.pop_front() {
        return Ok(Some(order));
    }
    orders.next_line().await
}

/// That an order was taken on, which whoever gave it from elsewhere waits for.
fn ordered(order: &str) -> Value {
    json!({"event": "ordered", "order": order.trim()})
}

type Orders = Lines<BufReader<Stdin>>;

/// Lands, and hears meanwhile whether that is to be called off. `stopping` turns true when the move is to end too.
#[expect(clippy::too_many_arguments)]
async fn land(
    options: &Options,
    site: &Site,
    program: &[u8],
    rehearsals: &Rehearsals,
    follower: Option<Waiting>,
    agent: &mut Agent,
    orders: &mut Orders,
    interrupt: &mut Signal,
    stopping: &mut bool,
) -> Result<Ended> {
    let hangar = rehearsals.hangar.lock().await;
    let (Some(hangar), Some(passed)) = (hangar.as_ref(), &rehearsals.passed) else {
        if let Some(follower) = follower {
            follower.remove().await.context("removing the new server that was there before the landing")?;
        }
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
        follower,
        wishes: &rehearsals.wishes,
        tunnel: rehearsals.tunnel.as_ref(),
        longest: options.pause,
        call_off: call_off.subscribe(),
        fence: None,
        say: &|event| options.say(event),
    };
    let mut landing = std::pin::pin!(landing.run());
    loop {
        let order = tokio::select! {
            ended = &mut landing => return Ok(ended),
            order = orders.next_line(), if !*stopping => order?.unwrap_or_else(|| "stop".into()),
            _ = interrupt.recv(), if !*stopping => "stop".into(),
        };
        match order.trim() {
            "around" => {
                options.say(&ordered(&order));
                call_off.send_replace(true);
            }
            "stop" => {
                options.say(&ordered(&order));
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
    use crate::words::rehearsed_in_words;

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
        let options = read("fork shop --copies 3 --open 80 --open 22").unwrap();
        assert_eq!((options.of.as_str(), options.copies, options.end, options.open.len()), ("shop", 3, false, 2));
        assert!(read("fork shop --end").unwrap().end);
        assert!(read("fork shop --copies 0").is_err());
        // Whoever has this port of a copy could speak to it as if it were the server.
        assert!(read(&format!("fork shop --no-way-on --open {}/udp", tunnel::PORT)).is_err());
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
        let came = json!({"event": "visitors", "number": 12, "seconds_ago": 300, "met": true, "who": who, "others": 1,
            "counted_for": 7200, "anew": false});
        let came = said(came);
        assert!(
            came.starts_with("12 connections came by the old address in the last 2 hours, the last")
                && came.contains("5 minutes ago\n  11 from 192.0.2.7, "),
            "{came}"
        );
        assert!(came.contains("and from 1 more\n  once nobody"), "{came}");
        let nobody = |counted: u64, anew: bool| {
            let nobody = json!({"event": "visitors", "number": 0, "seconds_ago": null, "met": true, "who": []});
            let counted = json!({"counted_for": counted, "anew": anew});
            let all = [nobody, counted].into_iter().flat_map(|part| part.as_object().unwrap().clone());
            said(all.collect::<serde_json::Map<_, _>>().into())
        };
        let week = nobody(8 * 86400, false);
        assert!(
            week.starts_with("nobody came by the old address in the last 8 days\n") && !week.contains("ago"),
            "{week}"
        );
        assert!(week.contains("can be turned off") && !week.contains("anew"), "{week}");
        // The old server was started again, so what it says tells little.
        let short = nobody(300, true);
        assert!(short.contains("in the last 5 minutes. It was started again then") && short.contains("look again"));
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
