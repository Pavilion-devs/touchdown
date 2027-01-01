//! `touchdown-fitter`: see the library, which says what it is for.

#[cfg(target_os = "linux")]
mod fit;
#[cfg(target_os = "linux")]
mod follow;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod look;
#[cfg(target_os = "linux")]
mod serial;
#[cfg(target_os = "linux")]
mod tunnel;
#[cfg(target_os = "linux")]
mod wait;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    linux::main()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("the fitter runs on Linux");
    std::process::exit(1);
}

#[cfg(target_os = "linux")]
mod linux {
    use std::fs::{self, OpenOptions};
    use std::io::{self, Read};
    use std::net::{SocketAddr, TcpStream};
    use std::process::ExitCode;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use anyhow::{Context, Result};
    use serde_json::{Value, json};
    use touchdown_fitter::compare::{compare, passes};
    use touchdown_fitter::facts::Facts;
    use touchdown_fitter::said::Listener;

    use crate::{fit, follow, look, serial, tunnel, wait};

    const USAGE: &str = "usage:
  touchdown-fitter look            what this server is, and what runs on it
  touchdown-fitter fit SERIAL      changes the copy on the disk SERIAL as the order on the input says
  touchdown-fitter prepare SERIAL STARTS
                                   the same, and writes to the disk STARTS what a machine needs to do so by itself
  touchdown-fitter write SERIAL    writes the input to the disk SERIAL
  touchdown-fitter reach ADDRESS PORT...
                                   which of the ports answer
  touchdown-fitter report FILE     says over the serial port what this copy is, after the checks in FILE
  touchdown-fitter warm            uses all free memory once, as the first use of it is slow in a machine,
                                   and holds it until the input ends
  touchdown-fitter wait            waits in a start-up image for the server's disk, and fits it
  touchdown-fitter tunnel FILE     lets those in who are passed on by the old server, as FILE says
  touchdown-fitter follow FILE     has PostgreSQL follow the old server's, as FILE says, until it is told to take over
  touchdown-fitter compare FACTS LOG
                                   what a copy lacks, by what it wrote on its serial port

As the first program of a machine it waits for the server's disk, fits it, and lets the server start.";

    pub fn main() -> ExitCode {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if std::process::id() == 1 {
            wait::first_program(&args);
        }
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        let ran = match words[..] {
            ["look"] => {
                let mut facts = look::look(&[]);
                facts.named = look::named(&facts);
                serde_json::to_value(facts).context("facts").map(|facts| json!({"event": "seen", "facts": facts}))
            }
            ["fit", serial] => fitted(serial),
            ["prepare", serial, starts] => prepared(serial, starts),
            ["inside", images] => return inside(images),
            ["write", serial] => write(serial),
            ["reach", address, ref ports @ ..] => reach(address, ports),
            ["report", checks] => {
                let ran = report(checks);
                // The start is over, and the host may have use for the memory that is free from now on. If this fails,
                // it has that after the server's next start.
                let _ = wait::hand_back(true);
                ran
            }
            ["wait"] => {
                wait::in_the_image();
                return ExitCode::SUCCESS;
            }
            ["warm"] => match wait::warm() {
                Ok(()) => return ExitCode::SUCCESS,
                Err(why) => Err(why),
            },
            ["tunnel", path] => tunnel::open(path),
            ["follow", path] => follow::follow(path),
            ["compare", facts, log] => compared(facts, log),
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        };
        let (said, code) = match ran {
            Ok(said) => (said, ExitCode::SUCCESS),
            Err(why) => (json!({"event": "failed", "why": format!("{why:#}")}), ExitCode::FAILURE),
        };
        println!("{said}");
        code
    }

    fn input() -> Result<Vec<u8>> {
        let mut all = Vec::new();
        io::stdin().lock().read_to_end(&mut all)?;
        Ok(all)
    }

    fn fitted(serial: &str) -> Result<Value> {
        let order = serde_json::from_slice(&input()?).context("the order")?;
        let began = Instant::now();
        let copy = fit::Opened::open(serial, &order)?;
        let fitted = copy.fit(order)?;
        copy.close()?;
        Ok(json!({"event": "fitted", "changes": fitted.changes, "seconds": began.elapsed().as_secs_f32()}))
    }

    fn prepared(serial: &str, starts: &str) -> Result<Value> {
        let order = serde_json::from_slice(&input()?).context("the order")?;
        let began = Instant::now();
        let changes = fit::prepare(serial, starts, order)?;
        Ok(json!({"event": "prepared", "changes": changes, "seconds": began.elapsed().as_secs_f32()}))
    }

    /// What `fit` runs in the copy. It answers what it did, or why it did not.
    fn inside(images: &str) -> ExitCode {
        let order = input().and_then(|order| Ok(serde_json::from_slice(&order)?));
        let images = format!("/proc/self/fd/{images}");
        let fitted = order.and_then(|order| fit::inside(&order, &images)).map_err(|why| format!("{why:#}"));
        println!("{}", json!(fitted));
        ExitCode::SUCCESS
    }

    fn write(serial: &str) -> Result<Value> {
        let device = fit::disk(serial)?;
        let mut to = OpenOptions::new().write(true).open(&device).with_context(|| device.display().to_string())?;
        let bytes = io::copy(&mut io::stdin().lock(), &mut to)?;
        to.sync_all()?;
        Ok(json!({"event": "written", "bytes": bytes}))
    }

    /// Which ports of another machine answer. One that is turned away is tried again, as rules that lead there may come a
    /// moment after the program.
    fn reach(address: &str, ports: &[&str]) -> Result<Value> {
        const LONGEST: Duration = Duration::from_secs(3);
        let answers = |at: SocketAddr| {
            let began = Instant::now();
            while let Some(left) = LONGEST.checked_sub(began.elapsed()).filter(|left| !left.is_zero()) {
                if TcpStream::connect_timeout(&at, left).is_ok() {
                    return true;
                }
                thread::sleep(Duration::from_millis(20));
            }
            false
        };
        let tries = ports.iter().map(|port| Ok(SocketAddr::new(address.parse()?, port.parse()?)));
        let tries: Vec<_> = tries
            .collect::<Result<Vec<SocketAddr>>>()?
            .into_iter()
            .map(|at| (at.port(), thread::spawn(move || answers(at))))
            .collect();
        let answer: Vec<u16> =
            tries.into_iter().filter_map(|(port, tried)| tried.join().ok()?.then_some(port)).collect();
        Ok(json!({"event": "reached", "ports": answer}))
    }

    fn compared(facts: &str, log: &str) -> Result<Value> {
        let old: Facts = serde_json::from_slice(&fs::read(facts)?)?;
        let mut listener = Listener::default();
        let heard = listener.hear(&fs::read(log)?);
        let events = heard.iter().map(|said| serde_json::from_slice(said)).collect::<Result<Vec<Value>, _>>()?;
        let Some(seen) = events.iter().find(|event| event["event"] == "seen") else {
            let failed = events.iter().find_map(|event| event["why"].as_str());
            let last = failed.map_or_else(|| listener.others(5).join(" | "), str::to_owned);
            let names: Vec<&Value> = events.iter().map(|event| &event["event"]).collect();
            return Ok(json!({"event": "silent", "heard": names, "last": last}));
        };
        let new: Facts = serde_json::from_value(seen["facts"].clone())?;
        let found = compare(&old, &new);
        let events: Vec<Value> = events.into_iter().filter(|event| event["event"] != "seen").collect();
        Ok(json!({"event": "compared", "passed": passes(&found), "found": found, "facts": new, "before": events}))
    }

    fn report(expected: &str) -> Result<Value> {
        let expected: fit::Expected = fs::read(expected)
            .ok()
            .and_then(|all| serde_json::from_slice(&all).ok())
            .context("what the old server was")?;
        let began = Instant::now();
        let up = Arc::new(AtomicBool::new(false));
        let waits = Arc::clone(&up);
        // Whoever waits for a slow start wants to know what it is waiting for.
        thread::spawn(move || {
            for more in [10, 15, 30] {
                thread::sleep(Duration::from_secs(more));
                if waits.load(Ordering::Relaxed) {
                    return;
                }
                let late =
                    json!({"event": "late", "seconds": began.elapsed().as_secs_f32(), "waits_for": look::jobs()});
                let _ = serial::say(&late);
            }
        });
        let seen = look::follow(&expected, Duration::from_secs(240), |now, opened| {
            up.store(true, Ordering::Relaxed);
            let address = now.card.as_ref().and_then(|card| card.addresses.first());
            let seconds = began.elapsed().as_secs_f32();
            let ready = json!({"event": "ready", "address": address, "seconds": seconds, "ports_seconds": opened});
            let _ = serial::say(&ready);
            // When the login prompt starts just then, what is not out yet is thrown away, and nobody is told.
            thread::spawn(move || {
                for later in [300, 1000] {
                    thread::sleep(Duration::from_millis(later));
                    let _ = serial::say(&ready);
                }
            });
        });
        // Again and again, as others write there too.
        for _ in 0..6 {
            let _ = serial::say(&json!({"event": "seen", "facts": seen}));
            thread::sleep(Duration::from_secs(2));
        }
        fit::no_more_reports();
        Ok(json!({"event": "said"}))
    }
}
