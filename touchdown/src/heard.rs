//! Some apps show an agent's chat, but no form that asks the person: the Claude app on a phone is one, when Claude Code
//! runs elsewhere. There the person allows something by sending the name of the move as a message. Claude Code tells
//! `touchdown heard` what they send (its hook `UserPromptSubmit`), before the agent sees it. An agent sends no such message.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use serde_json::{Value, json};

use crate::moves::{Move, home};

/// For how long a question waits for its answer, and an answer counts.
const WHILE: Duration = Duration::from_secs(600);
/// Claude Code tells of every message, so if it told of none for so long, it was not set up to, or is no more.
const LATELY: Duration = Duration::from_secs(24 * 3600);

/// Whether whoever runs this agent sees it in an app that has only the chat.
pub fn only_chat() -> bool {
    std::env::var("CLAUDE_CODE_ENVIRONMENT_KIND").is_ok_and(|kind| kind == "bridge")
}

/// Questions that were put in the chat, a file for each move.
pub struct Chat(PathBuf);

impl Chat {
    pub fn open() -> Result<Self> {
        Ok(Self(home()?.join(".asked")))
    }

    #[cfg(test)]
    pub fn at(folder: PathBuf) -> Self {
        Self(folder)
    }

    fn write(&self, name: &str, what: &str) -> Result<()> {
        DirBuilder::new().recursive(true).mode(0o700).create(&self.0)?;
        // Whoever reads it finds all of it or the one before.
        let new = self.0.join(format!(".new-{}", std::process::id()));
        let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&new)?;
        file.write_all(what.as_bytes())?;
        Ok(fs::rename(new, self.0.join(name))?)
    }

    /// Whether what the person sends is heard here.
    pub fn is_heard(&self) -> bool {
        let last = fs::metadata(self.0.join(".heard")).and_then(|file| file.modified());
        last.is_ok_and(|last| last.elapsed().unwrap_or_default() < LATELY)
    }

    /// Puts a question, in the place of an earlier one about this move.
    pub fn ask(&self, name: &str, question: &str) -> Result<()> {
        self.write(name, &json!({"question": question, "when": now(), "allowed": false}).to_string())
    }

    /// Whether the person has allowed exactly this. It counts once.
    pub fn allowed(&self, name: &str, question: &str) -> bool {
        let file = self.0.join(name);
        let yes = read(&file).is_some_and(|asked| asked["allowed"] == true && asked["question"] == question);
        yes && fs::remove_file(file).is_ok()
    }

    /// Hears a message, and says what the agent has to know of it.
    pub fn hear(&self, message: &str) -> Result<Option<String>> {
        self.write(".heard", "")?;
        // A phone begins with a capital, and may end with a full stop.
        let name = message.trim().trim_end_matches('.').to_ascii_lowercase();
        if Move::named(&name).is_err() {
            return Ok(None);
        }
        let Some(asked) = read(&self.0.join(&name)) else { return Ok(None) };
        self.write(&name, &json!({"question": asked["question"], "when": now(), "allowed": true}).to_string())?;
        Ok(Some(format!(
            "The person sent {name}, which allows what touchdown asked them. Call the same tool again, with the same \
             arguments, and it does it."
        )))
    }
}

fn read(file: &Path) -> Option<Value> {
    let asked: Value = serde_json::from_str(&fs::read_to_string(file).ok()?).ok()?;
    now().checked_sub(asked["when"].as_u64()?).filter(|age| *age < WHILE.as_secs()).map(|_| asked)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// `touchdown heard`: what Claude Code runs with each message of the person, which it gives on standard input. What
/// this prints goes to the agent.
pub fn heard() -> Result<()> {
    let told: Value = serde_json::from_reader(std::io::stdin()).context("this is run by Claude Code, not by you")?;
    if let Some(words) = Chat::open()?.hear(told["prompt"].as_str().unwrap_or_default())? {
        println!("{words}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_name_allows_only_what_was_asked_and_once() {
        let folder = std::env::temp_dir().join(format!("touchdown-heard-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let chat = Chat::at(folder.clone());
        assert!(!chat.is_heard());
        assert!(chat.hear("shop").unwrap().is_none(), "nothing was asked");
        assert!(chat.is_heard() && !chat.allowed("shop", "Land shop?"));
        chat.ask("shop", "Land shop?").unwrap();
        for other in ["yes", "land the shop", "shoe", "", "../shop", "shop shop"] {
            assert!(chat.hear(other).unwrap().is_none(), "{other}");
        }
        assert!(!chat.allowed("shop", "Land shop?"), "it was only asked");
        assert!(chat.hear(" Shop. ").unwrap().unwrap().contains("Call the same tool again"));
        assert!(!chat.allowed("shop", "Land shop, which has changed?"));
        assert!(chat.allowed("shop", "Land shop?") && !chat.allowed("shop", "Land shop?"), "it counts once");
        // An answer that comes too late allows nothing.
        chat.write("shop", &json!({"question": "Land shop?", "when": now() - 601, "allowed": true}).to_string()).unwrap();
        assert!(!chat.allowed("shop", "Land shop?") && chat.hear("shop").unwrap().is_none());
        fs::remove_dir_all(folder).unwrap();
    }
}
