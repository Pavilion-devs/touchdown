//! Speaks over the serial port of the machine that this runs in.

use std::fs::OpenOptions;
use std::io::Write;

use anyhow::{Result, bail};
use serde_json::Value;
use touchdown_fitter::said;

/// Says it three times, as others write there too and may spoil a line.
pub fn say(event: &Value) -> Result<()> {
    let text = format!("\r\n{}\r\n", said::lines(event.to_string().as_bytes()).join("\r\n"));
    for port in ["/dev/ttyS0", "/dev/hvc0", "/dev/console"] {
        // Opened anew each time, as the login prompt hangs up on everyone when it starts.
        if let Ok(mut port) = OpenOptions::new().write(true).open(port) {
            // What is long is said again later by who has the time.
            let times = if text.len() < 1024 { 3 } else { 1 };
            return Ok(port.write_all(text.repeat(times).as_bytes())?);
        }
    }
    bail!("this machine has no serial port")
}
