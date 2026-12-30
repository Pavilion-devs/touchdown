//! Some apps show an agent's chat, but no form that asks the person: the Claude app on a phone is one, when Claude Code
//! runs elsewhere. There the person allows something by sending the name of the move as a message. Claude Code tells
//! `touchdown heard` what they send (its hook `UserPromptSubmit`), before the agent sees it. It is the agent that shows the
//! question there, so we look whether it did, and an answer is only what they send right after that.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use serde_json::{Value, json};

use crate::moves::home;

/// For how long a question waits for its answer, and an answer counts.
const WHILE: Duration = Duration::from_secs(600);
/// Claude Code tells of every message, so if it told of none for so long, it was not set up to, or is no more.
const LATELY: Duration = Duration::from_secs(24 * 3600);
/// How much of the end of a session is looked at for what the agent said.
const LATEST: u64 = 1 << 20;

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
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let new = self.0.join(format!(".new-{}-{number}", std::process::id()));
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

    /// Hears a message, and says what the agent has to know of it. `chat` is what the agent has said to this person.
    pub fn hear(&self, message: &str, chat: &str) -> Result<Option<String>> {
        self.write(".heard", "")?;
        // A phone begins with a capital, and may end with a full stop.
        let sent = message.trim().trim_end_matches('.').to_ascii_lowercase();
        let mut told = None;
        for file in fs::read_dir(&self.0)?.filter_map(Result::ok) {
            let Ok(name) = file.file_name().into_string() else { continue };
            if name.starts_with('.') {
                continue;
            }
            let Some(asked) = read(&file.path()).filter(|asked| asked["allowed"] == false) else { continue };
            let question = asked["question"].as_str().unwrap_or_default();
            // The agent was to show it, and may have shown something else, or it was asked in another chat.
            let shown = bare(chat).contains(&bare(question));
            if name == sent && shown {
                self.write(&name, &json!({"question": question, "when": now(), "allowed": true}).to_string())?;
                told = Some(format!(
                    "The person sent {name}, which allows what touchdown asked them. Call the same tool again, with the \
                     same arguments, and it does it."
                ));
            } else if name == sent {
                told = Some(format!(
                    "The person sent {name}. If that is meant to allow what touchdown asks, it does not count yet: they were \
                     not shown the question as it is. Show them these words, and have them send {name} again:\n\n{question}"
                ));
            } else if shown {
                // They had something else to say, so what they send later is no answer to this.
                fs::remove_file(file.path())?;
            }
        }
        Ok(told)
    }
}

/// Only the letters and digits, as an agent may set words in bold, or break lines elsewhere.
fn bare(words: &str) -> String {
    words.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// What the agent said of late, out of the file where Claude Code writes down the session.
fn said(transcript: &Path) -> Result<String> {
    let mut file = fs::File::open(transcript)?;
    let all = file.metadata()?.len();
    file.seek(SeekFrom::Start(all.saturating_sub(LATEST)))?;
    let mut end = vec![];
    file.read_to_end(&mut end)?;
    let lines = String::from_utf8_lossy(&end);
    let entries = lines.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
    let mut said = String::new();
    for entry in entries.filter(|entry| entry["type"] == "assistant") {
        for text in entry["message"]["content"].as_array().into_iter().flatten().filter_map(|part| part["text"].as_str()) {
            said += text;
        }
        said.push('\n');
    }
    Ok(said)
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
    let said = told["transcript_path"].as_str().and_then(|path| said(Path::new(path)).ok()).unwrap_or_default();
    if let Some(words) = Chat::open()?.hear(told["prompt"].as_str().unwrap_or_default(), &said)? {
        println!("{words}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUESTION: &str = "Land shop, from root@old?\n- port 80 will be open";

    fn chat(name: &str) -> Chat {
        let folder = std::env::temp_dir().join(format!("touchdown-heard-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        Chat::at(folder)
    }

    #[test]
    fn the_name_allows_only_what_was_shown_and_once() {
        let chat = chat("once");
        let shown = "Ready. **Land shop, from `root@old`?**\n\n* Port 80 will be open\n\nSend shop to allow it.";
        assert!(!chat.is_heard());
        assert!(chat.hear("shop", shown).unwrap().is_none(), "nothing was asked");
        assert!(chat.is_heard() && !chat.allowed("shop", QUESTION));
        chat.ask("shop", QUESTION).unwrap();
        for other in ["Can I land shop?", ""] {
            assert!(chat.hear("shop", other).unwrap().unwrap().contains("does not count yet"));
            assert!(!chat.allowed("shop", QUESTION), "they were shown something else");
        }
        assert!(chat.hear(" Shop. ", shown).unwrap().unwrap().contains("Call the same tool again"));
        assert!(!chat.allowed("shop", "Land shop, which has changed?"));
        assert!(chat.allowed("shop", QUESTION) && !chat.allowed("shop", QUESTION), "it counts once");
        // An answer that comes too late allows nothing.
        let old = json!({"question": QUESTION, "when": now() - 601, "allowed": true});
        chat.write("shop", &old.to_string()).unwrap();
        assert!(!chat.allowed("shop", QUESTION) && chat.hear("shop", shown).unwrap().is_none());
        fs::remove_dir_all(chat.0).unwrap();
    }

    #[test]
    fn only_the_next_message_is_an_answer() {
        let chat = chat("next");
        for other in ["yes", "no, hold on", "land the shop", "shoe", "", "../shop", "shop shop"] {
            chat.ask("shop", QUESTION).unwrap();
            assert!(chat.hear(other, QUESTION).unwrap().is_none(), "{other}");
            assert!(chat.hear("shop", QUESTION).unwrap().is_none(), "the question was gone after {other}");
            assert!(!chat.allowed("shop", QUESTION));
        }
        // What is sent in another chat, where nobody saw it, leaves it alone.
        chat.ask("shop", QUESTION).unwrap();
        assert!(chat.hear("what is the weather", "Hello").unwrap().is_none());
        assert!(chat.hear("shop", QUESTION).unwrap().is_some() && chat.allowed("shop", QUESTION));
        fs::remove_dir_all(chat.0).unwrap();
    }

    #[test]
    fn it_reads_what_the_agent_said_and_not_what_it_was_told() {
        let file = std::env::temp_dir().join(format!("touchdown-session-{}", std::process::id()));
        let lines = [
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "content": "Land shop?"}]}}),
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "land"}]}}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "All is ready."}]}}),
        ];
        fs::write(&file, format!("cut off\n{}\n{}\n{}\n", lines[0], lines[1], lines[2])).unwrap();
        let said = said(&file).unwrap();
        assert!(said.contains("All is ready.") && !said.contains("Land shop?"), "{said}");
        fs::remove_file(file).unwrap();
    }
}
