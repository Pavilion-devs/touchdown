//! How a copy says what it sees over a serial port, on which the kernel and others write too.
//!
//! What is said goes in lines of `@touchdown WHOLE NUMBER/ALL SUM HEX`. A line that something else was written into has
//! the wrong sum and is left out, so everything is said more than once, and heard once.

use std::collections::{BTreeMap, BTreeSet};

const SIGN: &str = "@touchdown";
/// Bytes in a line.
const MOST: usize = 96;

/// FNV-1a. It has to notice accidents, and nobody who means harm.
fn sum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5, |sum, byte| (sum ^ u32::from(*byte)).wrapping_mul(0x0100_0193))
}

pub fn lines(bytes: &[u8]) -> Vec<String> {
    let whole = sum(bytes);
    let all = bytes.chunks(MOST).count();
    let line = |(number, part): (usize, &[u8])| {
        let hex: String = part.iter().map(|byte| format!("{byte:02x}")).collect();
        let said = format!("{whole:08x} {number}/{all} {hex}");
        format!("{SIGN} {whole:08x} {number}/{all} {:08x} {hex}", sum(said.as_bytes()))
    };
    bytes.chunks(MOST).enumerate().map(line).collect()
}

/// Listens to a serial port.
#[derive(Default)]
pub struct Listener {
    line: Vec<u8>,
    /// By the sum of the whole and how many parts it has.
    parts: BTreeMap<(u32, usize), BTreeMap<usize, Vec<u8>>>,
    /// What was heard whole already.
    heard: BTreeSet<(u32, usize)>,
    /// The last lines that were not for us.
    others: Vec<String>,
}

impl Listener {
    /// Answers what was said whole with these bytes, and not before.
    pub fn hear(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut said = Vec::new();
        for byte in bytes {
            if *byte != b'\n' {
                // Nobody means to write lines this long.
                if self.line.len() < 4096 {
                    self.line.push(*byte);
                }
                continue;
            }
            let line = String::from_utf8_lossy(&std::mem::take(&mut self.line)).into_owned();
            if let Some(at) = line.find(SIGN) {
                said.extend(self.part(&line[at + SIGN.len()..]));
            } else {
                let line = plain(&line);
                if !line.is_empty() {
                    self.others.push(line);
                }
                if self.others.len() > 400 {
                    self.others.drain(..200);
                }
            }
        }
        said
    }

    fn part(&mut self, line: &str) -> Option<Vec<u8>> {
        let [whole, place, check, hex] = line.split_whitespace().collect::<Vec<_>>()[..] else {
            return None;
        };
        if u32::from_str_radix(check, 16).ok()? != sum(format!("{whole} {place} {hex}").as_bytes()) {
            return None;
        }
        let whole = u32::from_str_radix(whole, 16).ok()?;
        let (number, all) = place.split_once('/')?;
        let (number, all) = (number.parse().ok()?, all.parse().ok()?);
        let bytes: Option<Vec<u8>> =
            (0..hex.len() / 2).map(|at| u8::from_str_radix(hex.get(2 * at..2 * at + 2)?, 16).ok()).collect();
        if self.heard.contains(&(whole, all)) {
            return None;
        }
        let parts = self.parts.entry((whole, all)).or_default();
        parts.insert(number, bytes?);
        let said: Vec<u8> = (parts.len() == all).then(|| parts.values().flatten().copied().collect())?;
        self.parts.remove(&(whole, all));
        if sum(&said) != whole {
            return None;
        }
        self.heard.insert((whole, all));
        Some(said)
    }

    /// What else was written last, for when nothing was said to us.
    pub fn others(&self, most: usize) -> &[String] {
        &self.others[self.others.len().saturating_sub(most)..]
    }
}

/// Without the colours and the moves of the cursor.
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    while let Some(char) = chars.next() {
        if char == '\x1b' {
            match chars.next() {
                Some('[') => while chars.next().is_some_and(|char| !char.is_ascii_alphabetic()) {},
                Some(']') => while chars.next().is_some_and(|char| char != '\x07' && char != '\\') {},
                _ => {}
            }
        } else if !char.is_control() {
            out.push(char);
        }
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_is_heard_through_noise() {
        let said: Vec<u8> = (0..1000_u32).flat_map(u32::to_le_bytes).collect();
        let lines = lines(&said);
        let mut listener = Listener::default();
        let mut noisy = String::from("GRUB loading\r\n");
        for (at, line) in lines.iter().enumerate() {
            match at % 5 {
                // The kernel writes into a line, before one, and between two.
                0 => noisy += &format!("{}[ 3.1] eth0: up\r\n{}\r\n", &line[..40], &line[40..]),
                1 => noisy += &format!("login: {line}\r\n"),
                2 => noisy += &format!("\x1b[0;32m  OK  \x1b[0m] Started\r\n{line}\r\n"),
                _ => noisy += &format!("{line}\r\n"),
            }
        }
        assert!(listener.hear(noisy.as_bytes()).is_empty(), "a line was broken");
        assert!(listener.others(5).contains(&"OK  ] Started".to_owned()), "{:?}", listener.others(5));
        // Once more in small pieces, and the first of each five is all that was missing.
        let again = lines.join("\r\n") + "\r\n";
        let heard: Vec<Vec<u8>> = again.as_bytes().chunks(7).flat_map(|bytes| listener.hear(bytes)).collect();
        assert_eq!(heard, [said]);
        assert!(listener.hear(again.as_bytes()).is_empty(), "it was heard twice");
    }

    #[test]
    fn two_sayings_are_kept_apart() {
        let (one, two) = (lines(&[1; 300]), lines(&[2; 300]));
        let mut listener = Listener::default();
        for (one, two) in one.iter().zip(&two).take(one.len() - 1) {
            assert!(listener.hear(format!("{one}\n{two}\n").as_bytes()).is_empty());
        }
        let last = format!("{}\n{}\n", two.last().unwrap(), one.last().unwrap());
        assert_eq!(listener.hear(last.as_bytes()), [vec![2; 300], vec![1; 300]]);
    }
}
