//! `touchdown-fitter`: see the library, which says what it is for.

#[cfg(target_os = "linux")]
mod fit;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod look;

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
    use std::io::{self, Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::process::ExitCode;
    use std::thread;
    use std::time::{Duration, Instant};

    use anyhow::{Context, Result, bail};
    use serde_json::{Value, json};
    use touchdown_fitter::compare::{compare, passes};
    use touchdown_fitter::facts::Facts;
    use touchdown_fitter::said::{self, Listener};

    use crate::{fit, look};

    const USAGE: &str = "usage:
  touchdown-fitter look            what this server is, and what runs on it
  touchdown-fitter fit SERIAL      changes the copy on the disk SERIAL as the order on the input says
  touchdown-fitter write SERIAL    writes the input to the disk SERIAL
  touchdown-fitter reach ADDRESS PORT...
                                   which of the ports answer
  touchdown-fitter report FILE     says over the serial port what this copy is, after the checks in FILE
  touchdown-fitter compare FACTS LOG
                                   what a copy lacks, by what it wrote on its serial port";

    pub fn main() -> ExitCode {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        let ran = match words[..] {
            ["look"] => serde_json::to_value(look::look(&[]))
                .context("facts")
                .map(|facts| json!({"event": "seen", "facts": facts})),
            ["fit", serial] => fitted(serial),
            ["inside"] => return inside(),
            ["write", serial] => write(serial),
            ["reach", address, ref ports @ ..] => reach(address, ports),
            ["report", checks] => report(checks),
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
        let changes = fit::fit(serial, order)?;
        Ok(json!({"event": "fitted", "changes": changes, "seconds": began.elapsed().as_secs_f32()}))
    }

    /// What `fit` runs in the copy. It answers the changes, or why there are none.
    fn inside() -> ExitCode {
        let order = input().and_then(|order| Ok(serde_json::from_slice(&order)?));
        let changes = order.and_then(|order| fit::inside(&order)).map_err(|why| format!("{why:#}"));
        println!("{}", json!(changes));
        ExitCode::SUCCESS
    }

    fn write(serial: &str) -> Result<Value> {
        let device = fit::disk(serial)?;
        let mut to = OpenOptions::new().write(true).open(&device).with_context(|| device.display().to_string())?;
        let bytes = io::copy(&mut io::stdin().lock(), &mut to)?;
        to.sync_all()?;
        Ok(json!({"event": "written", "bytes": bytes}))
    }

    fn reach(address: &str, ports: &[&str]) -> Result<Value> {
        let tries = ports.iter().map(|port| Ok(SocketAddr::new(address.parse()?, port.parse()?)));
        let tries: Vec<_> = tries
            .collect::<Result<Vec<SocketAddr>>>()?
            .into_iter()
            .map(|at| {
                (at.port(), thread::spawn(move || TcpStream::connect_timeout(&at, Duration::from_secs(3)).is_ok()))
            })
            .collect();
        let answer: Vec<u16> =
            tries.into_iter().filter_map(|(port, tried)| tried.join().ok()?.then_some(port)).collect();
        Ok(json!({"event": "reached", "ports": answer}))
    }

    fn compared(facts: &str, log: &str) -> Result<Value> {
        let old: Facts = serde_json::from_slice(&fs::read(facts)?)?;
        let mut listener = Listener::default();
        let Some(said) = listener.hear(&fs::read(log)?) else {
            bail!("the copy said nothing. The last lines there: {}", listener.others(5).join(" | "));
        };
        let new: Facts = serde_json::from_slice(&said)?;
        let found = compare(&old, &new);
        Ok(json!({"event": "compared", "passed": passes(&found), "found": found, "facts": new}))
    }

    fn report(checks: &str) -> Result<Value> {
        let checks: Vec<String> =
            fs::read(checks).ok().and_then(|all| serde_json::from_slice(&all).ok()).unwrap_or_default();
        look::settled(Duration::from_secs(240));
        let seen = serde_json::to_vec(&look::look(&checks))?;
        // Again and again, as others write there too, and whoever listens may come late.
        for _ in 0..20 {
            if let Err(why) = speak(&seen) {
                eprintln!("the serial port: {why}");
            }
            thread::sleep(Duration::from_secs(3));
        }
        Ok(json!({"event": "said"}))
    }

    fn speak(bytes: &[u8]) -> Result<()> {
        for port in ["/dev/ttyS0", "/dev/hvc0", "/dev/console"] {
            // Opened anew each time, as the login prompt hangs up on everyone when it starts.
            if let Ok(mut port) = OpenOptions::new().write(true).open(port) {
                let text = format!("\r\n{}\r\n", said::lines(bytes).join("\r\n"));
                return Ok(port.write_all(text.as_bytes())?);
            }
        }
        bail!("there is none")
    }
}
