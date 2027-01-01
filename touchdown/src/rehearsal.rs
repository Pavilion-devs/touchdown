//! Lands on a throwaway copy, to find out what would go wrong. What the copy lacks of the old server is told in a line each.

use std::time::{Duration, Instant};

use anyhow::Result;
use serde_json::Value;
use touchdown_fitter::compare::{self, Finding};
use touchdown_fitter::facts::{Facts, Step};
use virtax::DiskId;

use crate::hangar::{Found, Hangar, PATIENCE, Prepared, Stuck, Waiting, Wishes, judged};

pub struct Rehearsed {
    pub found: Vec<Finding>,
    pub changes: Vec<String>,
    /// What was done with the server's disk, before a copy could start.
    pub preparing: Duration,
    /// From the moment at which the copy got its disk until it had started all that the old server has. Not there when it
    /// never had.
    pub up: Option<Duration>,
    /// What that was spent on.
    pub chain: Vec<Step>,
    /// And why it took long, if it did.
    pub late: Value,
    /// What a landing needs, when it passed.
    pub passed: Option<Passed>,
}

/// What a landing takes over from a rehearsal that passed.
#[derive(Clone)]
pub struct Passed {
    pub prepared: Prepared,
    /// The ports that answered another machine.
    pub ports: Vec<u16>,
    pub up: Duration,
}

/// Starts the copy on `disk`, and answers what it lacks. Leaves nothing of the copy behind, whatever happens.
pub async fn rehearse(
    hangar: &Hangar,
    name: &str,
    disk: DiskId,
    old: Facts,
    from: &Found,
    wishes: &Wishes,
) -> Result<Rehearsed> {
    let began = Instant::now();
    let prepared = hangar.prepare(&disk, old, from, wishes).await;
    let preparing = began.elapsed();
    let flown = match &prepared {
        Ok(prepared) => match hangar.take_off(name, prepared, wishes, false).await {
            Ok(mut waiting) => {
                let given = waiting.give(disk).await;
                let flown = match given {
                    Ok(()) => fly(hangar, &mut waiting, &prepared.old).await,
                    Err(why) => Err(why),
                };
                waiting.remove().await?;
                flown
            }
            Err(why) => {
                let _ = hangar.throw_away(&disk).await;
                Err(why)
            }
        },
        Err(_) => {
            let _ = hangar.throw_away(&disk).await;
            Ok(Flown::default())
        }
    };
    let prepared = prepared?;
    let Flown { found, ports, up, chain, late } = match flown {
        Ok(flown) => flown,
        Err(why) => match why.downcast_ref::<Stuck>() {
            // This is what a rehearsal is there to find out.
            Some(stuck) => Flown { found: vec![Finding { bad: true, what: stuck.to_string() }], ..Flown::default() },
            None => return Err(why),
        },
    };
    let changes = prepared.changes.clone();
    let passed = match up {
        Some(up) if compare::passes(&found) => Some(Passed { prepared, ports, up }),
        _ => {
            let _ = hangar.throw_away(&prepared.start).await;
            None
        }
    };
    Ok(Rehearsed { found, changes, preparing, up, chain, late, passed })
}

/// What a copy showed of itself. The names are those of [`Rehearsed`] and [`Passed`].
#[derive(Default)]
struct Flown {
    found: Vec<Finding>,
    ports: Vec<u16>,
    up: Option<Duration>,
    chain: Vec<Step>,
    late: Value,
}

/// Follows a copy that got its disk until it says what it is.
async fn fly(hangar: &Hangar, waiting: &mut Waiting, old: &Facts) -> Result<Flown> {
    let (began, until) = (Instant::now(), tokio::time::Instant::now() + PATIENCE);
    let mut said = waiting.ear.wait_for(&["ready", "seen"], until).await?;
    // If that was not `ready`, that was lost, or it never was, which shows below.
    let up = began.elapsed();
    let late = waiting.ear.held_up(up, &said);
    if said["event"] == "ready" {
        said = waiting.ear.wait_for(&["seen"], until).await?;
    }
    let new: Facts = serde_json::from_value(said["facts"].take())?;
    let (found, ports) = judged(hangar, old, &new).await?;
    let up = compare::passes(&found).then_some(up);
    Ok(Flown { found, ports, up, chain: new.chain, late })
}
