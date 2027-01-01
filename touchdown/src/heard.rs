//! Some apps show an agent's chat, but no form that asks the person: the Claude app on a phone is one, when Claude Code
//! runs elsewhere. There the person allows something by sending the name of the move as a message. Claude Code tells
//! `touchdown heard` what they send (its hook `UserPromptSubmit`), before the agent sees it. It is the agent that shows
//! the question there, so we look whether it did, and an answer is only what they send right after that. The hook also
//! runs for a message that an agent had scheduled for itself, and does not say so: the docs do.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{ErrorKind, Read as _, Seek as _, SeekFrom, Write as _};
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
const LATEST: u64 = 1 << 22;

/// Which session this program serves, if Claude Code runs it.
pub fn session() -> Option<String> {
    std::env::var("CLAUDE_CODE_SESSION_ID").ok()
}

/// Whether whoever runs this agent sees it only from afar, in an app that has the chat and no forms.
pub fn only_chat() -> bool {
    std::env::var("CLAUDE_CODE_ENVIRONMENT_KIND").is_ok_and(|kind| kind == "bridge")
}

/// A message of a person, and what they had before them when they sent it.
#[derive(Default)]
pub struct Sent {
    pub message: String,
    /// What the agent has said since their message before.
    pub shown: String,
    pub session: String,
    /// They can follow this session from elsewhere, by Remote Control.
    pub afar: bool,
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

    /// Whether this file was written in the last day.
    fn lately(&self, name: &str) -> bool {
        let last = fs::metadata(self.0.join(name)).and_then(|file| file.modified());
        last.is_ok_and(|last| last.elapsed().unwrap_or_default() < LATELY)
    }

    /// Whether what the person sends is heard here.
    pub fn is_heard(&self) -> bool {
        self.lately(".heard")
    }

    /// Whether the person has begun to follow this session from elsewhere.
    pub fn is_afar(&self, session: Option<&str>) -> bool {
        session.is_some_and(|session| self.lately(&format!(".afar-{session}")))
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
    pub fn hear(&self, sent: &Sent) -> Result<Option<String>> {
        self.write(".heard", "")?;
        // Each session has its own mark, as several may go on.
        if sent.session.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            let mark = format!(".afar-{}", sent.session);
            if sent.afar {
                self.write(&mark, "")?;
            } else {
                let _ = fs::remove_file(self.0.join(mark));
            }
        }
        // A phone begins with a capital, and may end with a full stop.
        let word = sent.message.trim().trim_end_matches('.').to_ascii_lowercase();
        let mut told = None;
        for file in fs::read_dir(&self.0)?.filter_map(Result::ok) {
            let Ok(name) = file.file_name().into_string() else { continue };
            if name.starts_with('.') {
                if name.starts_with(".afar-") && !self.lately(&name) {
                    let _ = fs::remove_file(file.path());
                }
                continue;
            }
            let Some(asked) = read(&file.path()) else { continue };
            let question = asked["question"].as_str().unwrap_or_default();
            // The agent was to show it, and may have shown something else, or it was asked in another chat.
            let here = bare(&sent.shown).contains(&bare(question)) || asked["session"] == sent.session.as_str();
            if name == word && here {
                let yes = json!({"question": question, "when": now(), "allowed": true, "session": sent.session});
                self.write(&name, &yes.to_string())?;
                told = Some(format!(
                    "The person sent {name}, which allows what touchdown asked them. Call the same tool again, with the \
                     same arguments, and it does it."
                ));
            } else if name == word && asked["allowed"] == false {
                told = Some(format!(
                    "The person sent {name}. If that is meant to allow what touchdown asks, it does not count yet: they \
                     were not shown the question as it is. Show them these words, and have them send {name} \
                     again:\n\n{question}"
                ));
            } else if here {
                // They have something else to say now, so what they send later is no answer to this, and a yes is none.
                fs::remove_file(file.path())?;
                told = Some(format!(
                    "This message allows nothing that touchdown asked about {name}, and that question is withdrawn. If the \
                     person wants it done after all, use the tool once more first, so that they are asked anew."
                ));
            }
        }
        Ok(told)
    }
}

/// A question as it is best shown in a chat: in a quote, as a phone cuts off long lines of code. What was not written by us is set
/// as it is, and not as Markdown that could hide a part of it.
pub fn set(question: &str) -> String {
    const THEIRS: [&str; 3] =
        ["Changed on the copy by: ", "Run on the copy to see that it is well: ", "The rehearsal notes: "];
    let line = |line: &str| match THEIRS.iter().find_map(|ours| Some((ours, line.strip_prefix(ours)?))) {
        Some((ours, theirs)) if theirs.contains('`') => {
            let longest = theirs.split(|c| c != '`').map(str::len).max().unwrap_or_default();
            let around = "`".repeat(longest + 1);
            format!("> {ours}{around} {theirs} {around}")
        }
        Some((ours, theirs)) => format!("> {ours}`{theirs}`"),
        None => format!("> {line}"),
    };
    question.lines().map(line).collect::<Vec<_>>().join("\n>\n")
}

/// Words without what an agent may set them with: Markdown, other quotation marks, and line breaks elsewhere.
fn bare(words: &str) -> String {
    let mut words = words.to_owned();
    // Nobody sees a comment.
    while let Some(start) = words.find("<!--") {
        let end = words[start..].find("-->").map_or(words.len(), |end| start + end + 3);
        words.replace_range(start..end, "");
    }
    let mut bare = String::new();
    for line in words.lines() {
        let line = line.trim_start_matches(|c: char| c.is_whitespace() || ">-*#•".contains(c));
        bare.extend(line.chars().filter(|c| !c.is_whitespace() && !"*`_\\".contains(*c)).map(|c| match c {
            '‘' | '’' => '\'',
            '“' | '”' => '"',
            c => c,
        }));
    }
    bare
}

/// What the agent has said between this message and the one before, out of the file where Claude Code writes down the session.
fn shown(transcript: &Path, message: &str) -> Result<String> {
    let mut file = match fs::File::open(transcript) {
        // The session begins with this message.
        Err(why) if why.kind() == ErrorKind::NotFound => return Ok(String::new()),
        file => file?,
    };
    let all = file.metadata()?.len();
    file.seek(SeekFrom::Start(all.saturating_sub(LATEST)))?;
    let mut end = vec![];
    file.read_to_end(&mut end)?;
    let lines = String::from_utf8_lossy(&end);
    // Each message, and what the agent said after it.
    let (mut before, mut last) = (String::new(), (String::new(), String::new()));
    for entry in lines.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
        if entry["isSidechain"] == true || entry["isMeta"] == true {
            continue;
        }
        let content = &entry["message"]["content"];
        let parts = || content.as_array().into_iter().flatten();
        let texts: Vec<_> =
            content.as_str().into_iter().chain(parts().filter_map(|part| part["text"].as_str())).collect();
        if entry["type"] == "assistant" {
            last.1 += &texts.join("\n");
            last.1.push('\n');
        } else if entry["type"] == "user" && !parts().any(|part| part["type"] == "tool_result") {
            before = std::mem::replace(&mut last, (texts.join("\n"), String::new())).1;
        }
    }
    // The message itself may be in there already.
    let there = last.1.trim().is_empty() && last.0.trim() == message.trim();
    Ok(if there { before } else { last.1 })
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
    let text = |key: &str| told[key].as_str().unwrap_or_default().to_owned();
    let sent = Sent {
        // If that cannot be read, nothing is heard here, and a landing is allowed at a terminal.
        shown: shown(Path::new(&text("transcript_path")), &text("prompt"))?,
        message: text("prompt"),
        session: text("session_id"),
        afar: std::env::var_os("CLAUDE_CODE_BRIDGE_SESSION_ID").is_some(),
    };
    if let Some(words) = Chat::open()?.hear(&sent)? {
        println!("{words}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUESTION: &str = "Land shop, from root@old?\nChanged by: [ 1 != 2 ]\nPorts: 80";

    fn chat(name: &str) -> Chat {
        let folder = std::env::temp_dir().join(format!("touchdown-heard-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        Chat::at(folder)
    }

    fn sent(message: &str, shown: &str) -> Sent {
        Sent { message: message.into(), shown: shown.into(), session: "one".into(), afar: false }
    }

    #[test]
    fn a_question_counts_as_it_is_set_for_a_chat() {
        let question = "Land shop? It is closed.\nChanged on the copy by: echo `date` > /srv/*_a\nRun on the copy to see that it is \
                        well: ls <!-- x --> /srv\nPorts that everyone can reach then: 80";
        let shown = set(question);
        assert_eq!(
            shown,
            "> Land shop? It is closed.\n>\n> Changed on the copy by: `` echo `date` > /srv/*_a ``\n>\n> Run on the copy to see \
             that it is well: `ls <!-- x --> /srv`\n>\n> Ports that everyone can reach then: 80"
        );
        assert_eq!(bare(&shown), bare(question));
    }

    #[test]
    fn the_name_allows_only_what_was_shown_and_once() {
        let chat = chat("once");
        let shown =
            "Ready.\n> **Land shop, from `root@old`?**\n>\n> * Changed by: `[ 1 != 2 ]`\n> * Ports: 80\n\nSend shop.";
        assert!(!chat.is_heard());
        assert!(chat.hear(&sent("shop", shown)).unwrap().is_none(), "nothing was asked");
        assert!(chat.is_heard() && !chat.allowed("shop", QUESTION));
        chat.ask("shop", QUESTION).unwrap();
        for other in ["Can I land shop?", "", &shown.replace("!=", "=="), &format!("Go on? <!-- {QUESTION} -->")] {
            assert!(chat.hear(&sent("shop", other)).unwrap().unwrap().contains("does not count yet"));
            assert!(!chat.allowed("shop", QUESTION), "they were shown something else: {other}");
        }
        assert!(chat.hear(&sent(" Shop. ", shown)).unwrap().unwrap().contains("Call the same tool again"));
        assert!(!chat.allowed("shop", "Land shop, which has changed?"));
        assert!(chat.allowed("shop", QUESTION) && !chat.allowed("shop", QUESTION), "it counts once");
        // An answer that comes too late allows nothing.
        let old = json!({"question": QUESTION, "when": now() - 601, "allowed": true});
        chat.write("shop", &old.to_string()).unwrap();
        assert!(!chat.allowed("shop", QUESTION) && chat.hear(&sent("shop", shown)).unwrap().is_none());
        fs::remove_dir_all(chat.0).unwrap();
    }

    #[test]
    fn only_the_next_message_is_an_answer() {
        let chat = chat("next");
        for other in ["yes", "no, hold on", "land the shop", "shoe", "", "../shop", "shop shop"] {
            chat.ask("shop", QUESTION).unwrap();
            assert!(chat.hear(&sent(other, QUESTION)).unwrap().unwrap().contains("allows nothing"), "{other}");
            assert!(chat.hear(&sent("shop", QUESTION)).unwrap().is_none(), "the question was gone after {other}");
            assert!(!chat.allowed("shop", QUESTION));
        }
        // A yes is taken back by what they send after it.
        chat.ask("shop", QUESTION).unwrap();
        assert!(chat.hear(&sent("shop", QUESTION)).unwrap().is_some());
        let taken_back = chat.hear(&sent("no, wait", "One moment.")).unwrap().unwrap();
        assert!(taken_back.contains("allows nothing") && !chat.allowed("shop", QUESTION));
        // What is sent in another chat, where nobody saw it, leaves it alone.
        let elsewhere = |message: &str| Sent { session: "two".into(), ..sent(message, "Hello") };
        chat.ask("shop", QUESTION).unwrap();
        assert!(chat.hear(&elsewhere("what is the weather")).unwrap().is_none());
        assert!(chat.hear(&sent("shop", QUESTION)).unwrap().is_some());
        assert!(chat.hear(&elsewhere("what is the weather")).unwrap().is_none() && chat.allowed("shop", QUESTION));
        fs::remove_dir_all(chat.0).unwrap();
    }

    #[test]
    fn it_knows_a_session_that_is_followed_from_afar() {
        let chat = chat("afar");
        assert!(!chat.is_afar(Some("one")));
        chat.hear(&sent("hello", "")).unwrap();
        assert!(!chat.is_afar(Some("one")));
        chat.hear(&Sent { afar: true, ..sent("hello", "") }).unwrap();
        assert!(chat.is_afar(Some("one")) && !chat.is_afar(Some("two")) && !chat.is_afar(None));
        chat.hear(&Sent { session: "two".into(), ..sent("hello", "") }).unwrap();
        assert!(chat.is_afar(Some("one")), "another session is none of its business");
        chat.hear(&sent("I am back", "")).unwrap();
        assert!(!chat.is_afar(Some("one")));
        fs::remove_dir_all(chat.0).unwrap();
    }

    #[test]
    fn it_reads_what_the_agent_said_since_the_last_message() {
        let file = std::env::temp_dir().join(format!("touchdown-session-{}", std::process::id()));
        assert_eq!(shown(&file, "Move my shop").unwrap(), "", "a session that only begins");
        let agent = |text: &str| json!({"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}});
        let person = |text: &str| json!({"type": "user", "message": {"content": text}});
        let result =
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "content": "Land shop?"}]}});
        let mut lines = vec![person("Move it"), agent("The old question"), person("Wait")];
        lines.extend([agent("All is"), result, agent("ready.")]);
        let mut now = |line: Option<Value>, message: &str| {
            lines.extend(line);
            let all: Vec<_> = lines.iter().map(Value::to_string).collect();
            fs::write(&file, format!("cut off\n{}\n", all.join("\n"))).unwrap();
            shown(&file, message).unwrap()
        };
        assert_eq!(now(None, "shop"), "All is\nready.\n");
        assert_eq!(now(Some(person("shop")), "shop"), "All is\nready.\n", "the message itself is there already");
        assert_eq!(now(None, "Shop"), "", "they sent it twice, and saw nothing in between");
        fs::remove_file(file).unwrap();
    }
}
