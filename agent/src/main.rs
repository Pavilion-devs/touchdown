//! `touchdown-agent` runs on the server that is to move.
//!
//! It is started over SSH by `touchdown`, which tells it what to do in words on its standard input, a line each, and
//! reads what happened from its standard output, a JSON object a line. When that input ends, so does the agent, and
//! the server goes on as if it had never been there. Only after a landing was committed it does not: then it stays behind
//! a fence, as another serves in its place.

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod btf;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod chunks;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod copier;
#[cfg(target_os = "linux")]
mod fence;
#[cfg(target_os = "linux")]
mod follow;
#[cfg(target_os = "linux")]
mod freezer;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod link;
#[cfg(target_os = "linux")]
mod run;
#[cfg(target_os = "linux")]
mod server;
#[cfg(target_os = "linux")]
mod tracker;
#[cfg(target_os = "linux")]
mod watch;
#[cfg(target_os = "linux")]
mod way;

use std::io::{self, Write};

/// Tells `touchdown` what happened.
fn say(event: serde_json::Value) {
    let mut to = io::stdout().lock();
    // Whoever listened is gone, which the end of the input says too.
    let _ = writeln!(to, "{event}").and_then(|()| to.flush());
}

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    run::main()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("the agent runs on the Linux server that is to move");
    std::process::exit(1);
}
