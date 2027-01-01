//! The landing: another machine takes the old server's place.
//!
//! Until the old server is fenced, everything can be called off, and is as soon as anything is not as it was in the
//! rehearsal: the old server goes on, a few seconds older, and the new one is thrown away. This is called going around.
//! From then on nothing is called off any more. The new server serves only once it is known that the old one is fenced.
//! When the connection breaks in the moment between, the old server is asked again until it answers, and it answers
//! always the same (`agent/src/fence.rs`). If it cannot be asked, nobody serves, and nothing is thrown away.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use tokio::sync::watch;
use touchdown_fitter::compare;
use touchdown_wire::tunnel::End;
use virtax::Client;

use crate::hangar::{Hangar, Waiting, Wishes, at_the_old};
use crate::rehearsal::Passed;
use crate::site::{self, Site};
use crate::source::{Agent, Way};

/// How long the agent may take to raise a fence that is in place, over a slow connection.
const ANSWERS: Duration = Duration::from_secs(5);
/// How long the old server is asked how the landing ended, beyond the time for which it may still be held.
const ASKED_FOR: Duration = Duration::from_secs(60);

pub struct Landing<'a> {
    pub client: &'a Client,
    pub name: &'a str,
    pub site: &'a Site,
    pub hangar: &'a Hangar,
    pub way: &'a Way,
    /// The agent that runs on the old server, and its program, to start another if that one is lost.
    pub agent: &'a mut Agent,
    pub program: &'a [u8],
    pub fitter: &'a [u8],
    pub passed: &'a Passed,
    /// The new server, if it runs already and its database follows the old one's.
    pub follower: Option<Waiting>,
    pub wishes: &'a Wishes,
    /// The old server's end of the tunnel to the new one, if it is to pass people on.
    pub tunnel: Option<&'a End>,
    /// How long the old server may be held.
    pub longest: Duration,
    /// Turns true when the user wants to go around.
    pub call_off: watch::Receiver<bool>,
    /// The old server's fence, by the name that the agent of this landing gave it.
    pub fence: Option<String>,
    pub say: &'a (dyn Fn(&Value) + Sync),
}

pub enum Ended {
    Landed(Value),
    /// The old server goes on. Without `agent` the connection to it was lost, and with it the copying.
    WentAround {
        why: String,
        agent: bool,
    },
    /// Nobody knows whether the old server is fenced.
    Unsettled(String),
}

enum Fenced {
    Yes,
    /// It goes on, and so does the agent. With why.
    No(String),
    /// It goes on, but the connection was lost.
    Lost(String),
    /// It was started again in the middle, and is closed until somebody tells it how this ended. With whose fence that is.
    Unsure(String, String),
    Unknown(String),
}

/// Where the time went for which nobody was served.
struct Clock {
    /// When the old server was held, as far as can be told from here.
    held: Instant,
    last: Instant,
    steps: serde_json::Map<String, Value>,
    /// What the new machine spent the step `fit` on.
    fitting: Value,
    /// How much of its memory the new machine had used before the pause, and how long that took.
    memory: Value,
    /// Why the new server's start took long, if it did.
    late: Value,
}

impl Clock {
    fn step(&mut self, name: &str) {
        self.steps.insert(format!("{name}_ms"), json!(self.last.elapsed().as_secs_f64() * 1e3));
        self.last = Instant::now();
    }
}

impl Landing<'_> {
    pub async fn run(mut self) -> Ended {
        // Whether the agent was told to land, and has to be told that nothing came of it.
        let mut leaving = false;
        let mut waiting = None;
        let (why, agent) = match self.come_down(&mut leaving, &mut waiting).await {
            Err(why) => match if leaving { self.thaw().await } else { Ok(()) } {
                Ok(()) => (format!("{why:#}"), true),
                Err(lost) => {
                    let why = format!("{why:#}. Then the connection to it was lost: {lost:#}");
                    return self.without_agent(why, waiting).await;
                }
            },
            Ok(mut clock) => match self.commit().await {
                Fenced::Yes => {
                    clock.step("fence");
                    let waiting = waiting.expect("it came down with one");
                    return match self.open_up(&waiting, clock).await {
                        Ok(landed) => Ended::Landed(landed),
                        Err(why) => Ended::Unsettled(format!("the old server is fenced, and then: {why:#}")),
                    };
                }
                Fenced::No(why) => (why, true),
                Fenced::Lost(why) => (why, false),
                Fenced::Unsure(why, of) => return self.back_to_the_old(why, &of, waiting).await,
                Fenced::Unknown(why) => return Ended::Unsettled(why),
            },
        };
        self.remove(waiting).await;
        // If it did not come to asking that one.
        let follower = self.follower.take();
        self.remove(follower).await;
        Ended::WentAround { why, agent }
    }

    async fn remove(&self, waiting: Option<Waiting>) {
        if let Some(waiting) = waiting
            && let Err(also) = waiting.remove().await
        {
            // It has no way out and nothing leads to it, and what is left goes at the end of the move.
            (self.say)(&json!({"event": "left_over", "why": format!("{also:#}")}));
        }
    }

    /// The agent was lost before it was told to commit, so the old server is the one.
    async fn without_agent(&mut self, why: String, waiting: Option<Waiting>) -> Ended {
        (self.say)(&json!({"event": "unheard", "why": why}));
        match self.ask().await {
            Ok(How::Stays) => {
                self.remove(waiting).await;
                Ended::WentAround { why, agent: false }
            }
            Ok(How::Unsure(of)) => self.back_to_the_old(why, &of, waiting).await,
            Ok(How::Moved(_)) => {
                Ended::Unsettled(format!("{why}. It says that it has moved, which nobody here told it"))
            }
            Err(also) => Ended::Unsettled(format!("{why}. It still does not answer: {also:#}")),
        }
    }

    /// The old server was started again in the middle. It is closed, and cannot know whether another serves in its place.
    /// Here that is known: only `open_up` lets anybody reach the new one, and it did not come to that. So the new one goes,
    /// and once it is gone it never will serve. Only then is the old one told that it is alone.
    async fn back_to_the_old(&self, why: String, of: &str, mut waiting: Option<Waiting>) -> Ended {
        let why = format!("{why}. It was started again in the middle");
        if self.fence.as_deref() != Some(of) {
            return Ended::Unsettled(format!("{why}, and is closed, but not by this landing"));
        }
        // All of it can be done again. What is left of the new one does no harm, once its machine is gone.
        let until = Instant::now() + ASKED_FOR;
        loop {
            let alone = async {
                // Somebody may have asked how it ended just before the old server stopped, and have let people to the new one.
                site::none_serves(self.client, self.name).await?;
                self.remove(waiting.take()).await;
                site::sweep(self.client, self.name).await?;
                site::none_serves(self.client, self.name).await?;
                how_it_ended(self.way, self.program, true).await
            };
            match alone.await {
                Ok(_) => return Ended::WentAround { why, agent: false },
                Err(_) if Instant::now() < until => tokio::time::sleep(Duration::from_secs(1)).await,
                Err(also) => return Ended::Unsettled(format!("{why}, and then: {also:#}")),
            }
        }
    }

    /// Asks the old server how it ended, by another connection, for as long as it may take to come back.
    async fn ask(&mut self) -> Result<How> {
        // Its end must not wait for a connection that stands still.
        self.agent.hang_up();
        let until = Instant::now() + self.longest + ASKED_FOR;
        loop {
            match how_it_ended(self.way, self.program, false).await {
                Err(_) if Instant::now() < until => tokio::time::sleep(Duration::from_secs(1)).await,
                how => return how,
            }
        }
    }

    /// All that can be called off. Afterwards the new machine has all that the old server has, which is still held.
    async fn come_down(&mut self, leaving: &mut bool, waiting: &mut Option<Waiting>) -> Result<Clock> {
        let up = self.passed.up;
        ensure!(
            up < self.longest,
            "in the rehearsal the copy took {:.0} s to start, and the old server may be held for {:.0} s: --pause sets this",
            up.as_secs_f32(),
            self.longest.as_secs_f32()
        );
        self.unchanged().await?;
        // The old server serves, so this could only be mistaken for the new one later.
        site::sweep(self.client, self.name).await.context("removing what an earlier landing left")?;
        if let Some(end) = self.tunnel {
            let end = at_the_old(end.clone(), &self.passed.prepared.old)?;
            self.agent.order(&format!("tunnel {}", serde_json::to_string(&end)?)).await?;
        }
        if let Some(follower) = self.follower.take() {
            let new = waiting.insert(follower);
            site::lands(self.client, self.name, &new.id).await?;
            match self.leave("switch", leaving).await? {
                Ok(held) => return self.take_over(new, &held).await,
                Err(why) => {
                    // Nobody was held for that, and there is still the other way.
                    (self.say)(&json!({"event": "not_following", "why": why}));
                    waiting.take().context("no machine")?.remove().await?;
                }
            }
        }
        let began = Instant::now();
        let new = self.hangar.take_off(self.name, &self.passed.prepared, self.wishes, true).await?;
        let new = waiting.insert(new);
        (self.say)(&json!({"event": "waiting", "seconds": began.elapsed().as_secs_f32()}));
        ensure!(!*self.call_off.borrow(), "told to go around");
        let held = self.leave("leave", leaving).await?.map_err(anyhow::Error::msg)?;
        let mut clock = self.held(&held, "last_blocks_ms")?;
        let (name, site, hangar, passed) = (self.name, self.site, self.hangar, self.passed);
        let (since, until) = (clock.held, (clock.held + self.longest).into());
        self.within(since, Self::touch_down(name, site, hangar, passed, new, &mut clock, until)).await?;
        Ok(clock)
    }

    /// Has the agent close the old server, by the word for how. The answer is what it said then, or why it did not.
    async fn leave(&mut self, how: &str, leaving: &mut bool) -> Result<Result<Value, String>> {
        *leaving = true;
        self.agent.order(&format!("{how} {} {}", self.longest.as_secs(), self.name)).await?;
        let mut call_off = self.call_off.clone();
        loop {
            let event = tokio::select! {
                event = self.agent.next() => event?.context("the agent ended by itself")?,
                _ = call_off.wait_for(|off| *off) => bail!("told to go around"),
            };
            match event["event"].as_str() {
                Some("landed") => return Ok(Ok(event)),
                Some("thawed") => {
                    *leaving = false;
                    return Ok(Err(event["why"].as_str().unwrap_or("the old server was not held").to_owned()));
                }
                said => {
                    if said == Some("fence") {
                        self.fence = event["of"].as_str().map(str::to_owned);
                    }
                    (self.say)(&event);
                }
            }
        }
    }

    /// Begins to count from when the old server was held. `first` is what it spent the time on until it said so.
    fn held(&self, held: &Value, first: &str) -> Result<Clock> {
        let frozen = held["frozen_ms"].as_f64().context("the agent did not say for how long the server was held")?;
        (self.say)(&json!({"event": "holding", "frozen_ms": frozen}));
        let now = Instant::now();
        Ok(Clock {
            held: now.checked_sub(Duration::from_secs_f64(frozen / 1e3)).unwrap_or(now),
            last: now,
            steps: serde_json::Map::from_iter([(first.to_owned(), json!(frozen))]),
            fitting: Value::Null,
            memory: Value::Null,
            late: Value::Null,
        })
    }

    /// Waits for the new server for no longer than the old one may be held, and not if the user wants to go around.
    async fn within(&self, held: Instant, down: impl Future<Output = Result<()>>) -> Result<()> {
        let mut call_off = self.call_off.clone();
        tokio::select! {
            down = down => down,
            _ = call_off.wait_for(|off| *off) => bail!("told to go around"),
            // Whatever it hangs in.
            () = tokio::time::sleep_until((held + self.longest).into()) => bail!(
                "the new server had not started all that the old one has within {} s, which --pause sets",
                self.longest.as_secs()
            ),
        }
    }

    /// The new server has all that the old one has, and was told by the agent to go on from there.
    async fn take_over(&self, new: &mut Waiting, held: &Value) -> Result<Clock> {
        let mut clock = self.held(held, "log_ms")?;
        let until = (clock.held + self.longest).into();
        let (hangar, passed, since) = (self.hangar, self.passed, clock.held);
        let down = async {
            new.ear.wait_for(&["taken"], until).await?;
            clock.step("take_over");
            Self::arrive(hangar, passed, new, &mut clock, until).await
        };
        self.within(since, down).await?;
        Ok(clock)
    }

    /// Gives the new machine the last state of the old server, and waits until it has started all that this had.
    async fn touch_down(
        name: &str,
        site: &Site,
        hangar: &Hangar,
        passed: &Passed,
        new: &mut Waiting,
        clock: &mut Clock,
        until: tokio::time::Instant,
    ) -> Result<()> {
        let disk = site.copy(name, false).await.context("copying the receiver's disk")?;
        clock.step("copy");
        new.give(disk).await?;
        clock.step("plug");
        let mut fitted = new.ear.wait_for(&["fitted"], until).await?;
        clock.step("fit");
        clock.fitting = fitted["took"].take();
        clock.memory = fitted["memory"].take();
        Self::arrive(hangar, passed, new, clock, until).await
    }

    /// Waits until the new server has started all that the old one had, and answers.
    async fn arrive(
        hangar: &Hangar,
        passed: &Passed,
        new: &mut Waiting,
        clock: &mut Clock,
        until: tokio::time::Instant,
    ) -> Result<()> {
        let began = Instant::now();
        let said = new.ear.wait_for(&["ready", "seen"], until).await?;
        clock.late = new.ear.held_up(began.elapsed(), &said);
        clock.step("start");
        if clock.fitting.is_null() {
            // Nothing was fitted in this pause. So how long after the takeover the ports were open, and all was seen to be there.
            clock.fitting = json!({"ports": said["ports_seconds"], "all": said["seconds"]});
        }
        let address = if said["event"] == "ready" {
            said["address"].clone()
        } else {
            let facts = serde_json::from_value(said["facts"].clone())?;
            let found = compare::compare(&passed.prepared.old, &facts);
            let bad: Vec<&str> =
                found.iter().filter(|finding| finding.bad).map(|finding| finding.what.as_str()).collect();
            ensure!(bad.is_empty(), "the new server lacks something that it had in the rehearsal: {}", bad.join("; "));
            json!(facts.card.as_ref().and_then(|card| card.addresses.first()))
        };
        let address = address.as_str().context("the new server got no address")?;
        let answered = hangar.answering(address, &passed.ports).await?;
        let silent: Vec<String> =
            passed.ports.iter().filter(|port| !answered.contains(port)).map(u16::to_string).collect();
        ensure!(silent.is_empty(), "the new server does not answer on port {}", silent.join(", "));
        clock.step("reach");
        Ok(())
    }

    /// The disk to start from was made for the server as it was in the rehearsal.
    async fn unchanged(&self) -> Result<()> {
        let now = crate::look(self.way, self.fitter).await.context("looking at the old server")?;
        let then = &self.passed.prepared.old;
        let differs = |old, new| compare::compare(old, new).into_iter().find(|finding| finding.bad);
        if let Some(finding) = differs(&now, then).or_else(|| differs(then, &now)) {
            bail!("the old server has changed since the rehearsal, so rehearse again: {}", finding.what);
        }
        // The copy has its old address as one of its own only if somebody uses it there.
        if let Some((address, by)) = now.named.iter().find(|(address, _)| !then.named.contains_key(*address)) {
            bail!("the old server has changed since the rehearsal, so rehearse again: {} names {address}", by[0]);
        }
        // Nor does the copy mark whom the old server passes on to a container, if there was nothing of that kind.
        ensure!(
            then.tracks.is_some() || now.tracks.is_none(),
            "the old server has changed since the rehearsal, so rehearse again: its kernel keeps track of connections now, as \
             for a container or a firewall"
        );
        Ok(())
    }

    /// Tells the agent that nothing came of it, and waits until the old server goes on.
    async fn thaw(&mut self) -> Result<()> {
        self.agent.order("thaw").await?;
        loop {
            let event = tokio::time::timeout(self.longest + ASKED_FOR, self.agent.next()).await;
            let event = event.context("the agent does not answer")??.context("the agent ended by itself")?;
            if event["event"] == "thawed" {
                return Ok(());
            }
        }
    }

    /// The one moment that decides. Whatever breaks here, the answer is what happened on the old server.
    async fn commit(&mut self) -> Fenced {
        let agent = &mut self.agent;
        let answered = async {
            agent.order("commit").await?;
            loop {
                let event = agent.next().await?.context("the agent ended without an answer")?;
                match event["event"].as_str() {
                    Some("fenced") => return anyhow::Ok(Fenced::Yes),
                    Some("thawed") => {
                        let why = "the old server had gone on by itself, as it was held for too long";
                        return Ok(Fenced::No(event["why"].as_str().unwrap_or(why).to_owned()));
                    }
                    _ => {}
                }
            }
        };
        let why = match tokio::time::timeout(ANSWERS, answered).await {
            Ok(Ok(fenced)) => return fenced,
            Ok(Err(why)) => why,
            Err(_) => anyhow!("the agent does not answer"),
        };
        (self.say)(&json!({"event": "unheard", "why": format!("{why:#}")}));
        match self.ask().await {
            Ok(How::Moved(_)) => Fenced::Yes,
            Ok(How::Stays) => {
                Fenced::Lost(format!("the connection to the old server was lost, and it goes on: {why:#}"))
            }
            Ok(How::Unsure(of)) => Fenced::Unsure(format!("the connection to the old server was lost: {why:#}"), of),
            Err(why) => Fenced::Unknown(format!("{why:#}")),
        }
    }

    async fn open_up(&mut self, new: &Waiting, mut clock: Clock) -> Result<Value> {
        // Nobody is served until this is done, and it cannot do harm twice.
        let mut tries = 1;
        let open = loop {
            match site::open_up(self.client, self.name, &new.id).await {
                Err(why) if tries < 10 => {
                    tries += 1;
                    (self.say)(&json!({"event": "not_open_yet", "why": format!("{why:#}")}));
                }
                open => break open?,
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        };
        clock.step("open");
        let pause = clock.held.elapsed();
        // The old server can pass people on from now on. If it cannot be told, it finds out by itself.
        let _ = self.agent.order("opened").await;
        // It serves, whatever becomes of this, and cleaning up at the end of the move does it again.
        if let Err(why) = site::hand_over(self.client, self.name, &new.id).await {
            (self.say)(&json!({"event": "left_over", "why": format!("{why:#}")}));
        }
        Ok(json!({
            "event": "landed", "name": self.name, "machine": new.id.to_string(), "open": open,
            "pause_ms": pause.as_secs_f64() * 1e3, "steps": clock.steps, "fitting": clock.fitting,
            "memory": clock.memory, "late": clock.late,
        }))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum How {
    /// The old server is fenced for good. With whose fence that is: the agent's name, and that of the move.
    Moved(String),
    /// It goes on.
    Stays,
    /// It is fenced, as it stopped in the middle, and does not know. With whose fence that is.
    Unsure(String),
}

/// Asks the old server how a landing ended, which calls it off if it has not. With `alone` it takes its fence away, as it
/// was made sure that nobody serves in its place.
pub async fn how_it_ended(way: &Way, program: &[u8], alone: bool) -> Result<How> {
    let words: &[&str] = if alone { &["settle", "alone"] } else { &["settle"] };
    let asked = async {
        let mut agent = Agent::start(way, program, words).await?;
        let said = agent.next().await?.context("the agent said nothing")?;
        while agent.next().await?.is_some() {}
        anyhow::Ok(said)
    };
    let said =
        tokio::time::timeout(Duration::from_secs(30), asked).await.context("the old server does not answer")??;
    let of = said["of"].as_str().unwrap_or_default().to_owned();
    match said["how"].as_str() {
        Some("moved") => Ok(How::Moved(of)),
        Some("stays") => Ok(How::Stays),
        Some("unsure") => Ok(How::Unsure(of)),
        _ => bail!("the agent said: {said}"),
    }
}

/// Sees to it that the old server knows that another serves, which it may have forgotten with its power, and has it pass
/// people on. That changes nothing for the new server, so what goes wrong with it is only told.
pub async fn moved(way: &Way, program: &[u8], say: &(dyn Fn(&Value) + Sync)) {
    let told = async {
        let mut agent = Agent::start(way, program, &["moved"]).await?;
        while let Some(event) = agent.next().await? {
            say(&event);
        }
        anyhow::Ok(())
    };
    let told = tokio::time::timeout(Duration::from_secs(60), told).await;
    if let Err(why) = told.context("the old server does not answer").and_then(|told| told) {
        say(&json!({"event": "no_way_on", "why": format!("{why:#}")}));
    }
}

/// Finds out how a landing ended whose `touchdown` was lost, and brings it to that end.
pub async fn settle(
    client: &Client,
    name: &str,
    way: &Way,
    program: &[u8],
    take_back: bool,
    say: &(dyn Fn(&Value) + Sync),
) -> Result<()> {
    let landed = async |machine| {
        let runs = site::runs(client, &machine).await?;
        // Only a person can have let the old one go since, by hand, and then both would serve. If it does not answer at all,
        // it is fenced, as it was when this one was marked as the server.
        if !runs && matches!(how_it_ended(way, program, false).await, Ok(How::Stays)) {
            bail!(
                "the new server does not run, and the old one serves again. Remove the new one if that is meant to be so"
            );
        }
        let mut open = site::open_up(client, name, &machine).await?;
        site::clear(client, name).await?;
        if open.is_empty() {
            // They were marked as its own before.
            open = site::opened_for(client, name).await?;
        }
        if !runs {
            site::start(client, &machine).await?;
            say(&json!({"event": "started_again", "machine": machine.to_string()}));
        }
        say(&json!({"event": "settled", "server": "new", "machine": machine.to_string(), "open": open}));
        moved(way, program, say).await;
        anyhow::Ok(())
    };
    // It got as far as this only after the old server was fenced.
    if let Some(machine) = site::server(client, site::SERVER, name).await? {
        ensure!(
            !take_back,
            "the new server is there and serves. Remove it first, if the old one is to take over again"
        );
        return landed(machine).await;
    }
    let how = how_it_ended(way, program, false).await?;
    // Nothing that this move has on Virtax says whether the server of another one serves.
    if let How::Moved(of) | How::Unsure(of) = &how
        && let Some((_, by)) = of.split_once(' ')
        && by != name
    {
        bail!("the old server was closed by the move called {by}, so `--name {by}` finds out how that ended");
    }
    let there = !client.machines().list().label(site::LANDING, name).await?.is_empty();
    // Virtax still does what a `touchdown` asked for that is gone. So the machine may have become the server since the first
    // look, and then it is not one that lands any more. Asked in this order, it cannot be missed.
    if !there && let Some(machine) = site::server(client, site::SERVER, name).await? {
        ensure!(
            !take_back,
            "the new server was opened just now and serves. Remove it first, if the old one is to take over again"
        );
        return landed(machine).await;
    }
    let mut things = 0;
    match how {
        How::Stays => {}
        How::Moved(_) if there && !take_back => {
            let machine = match site::server(client, site::LANDING, name).await? {
                Some(machine) => machine,
                None => site::server(client, site::SERVER, name).await?.context("the new server is gone")?,
            };
            return landed(machine).await;
        }
        How::Moved(_) | How::Unsure(_) if there => {
            // It never served, as that would show on it. Once it is gone it never will.
            things += site::clear(client, name).await?;
            // Unless the `touchdown` that landed it goes on, and was quicker.
            site::none_serves(client, name).await?;
            how_it_ended(way, program, true).await?;
        }
        How::Moved(_) | How::Unsure(_) => {
            ensure!(
                take_back,
                "the old server is fenced, but nothing on this cluster belongs to a landing called {name}. If its new \
                 server is nowhere else either, --take-back has the old one take over again"
            );
            how_it_ended(way, program, true).await?;
        }
    }
    things += site::clear(client, name).await?;
    let mut kept = Vec::new();
    if take_back {
        // The old server serves already, so that something cannot be removed is only told.
        match site::forget(client, name).await {
            Ok((removed, disks)) => (things, kept) = (things + removed, disks),
            Err(why) => say(&json!({"event": "left_over", "why": format!("{why:#}")})),
        }
    }
    say(&json!({"event": "settled", "server": "old", "things": things, "disks": kept}));
    Ok(())
}
