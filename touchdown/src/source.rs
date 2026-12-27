//! The old server, reached over SSH. The agent is sent along, runs from memory, and is gone when the connection is.

use std::process::Stdio;

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// How to reach a server: the words of an ssh command, and then its name.
pub struct Way {
    pub ssh: Vec<String>,
    pub server: String,
}

pub struct Agent {
    ssh: Child,
    orders: ChildStdin,
    events: Lines<BufReader<ChildStdout>>,
}

impl Agent {
    /// Starts `agent WORDS` as root on the server.
    pub async fn start(way: &Way, agent: &[u8], words: &[&str]) -> Result<Self> {
        let words: Vec<String> = words.iter().map(|word| quoted(word)).collect();
        // `head` takes no more than its share, so what follows on the same input is the agent's orders.
        let run = format!(
            "set -e; d=/dev/shm; [ -d $d ] || d=/tmp; f=$(mktemp $d/touchdown.XXXXXX); trap 'rm -f \"$f\"' EXIT; \
             trap 'exit 1' HUP INT TERM; head -c {} > \"$f\"; chmod 700 \"$f\"; \"$f\" {}",
            agent.len(),
            words.join(" ")
        );
        let run = quoted(&run);
        let run = format!("if [ \"$(id -u)\" = 0 ]; then sh -c {run}; else sudo -n sh -c {run}; fi");
        let (program, options) = way.ssh.split_first().context("no ssh command")?;
        let mut ssh = Command::new(program)
            .args(options)
            .arg(&way.server)
            .arg(run)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // So that Ctrl-C reaches `touchdown` alone, which then ends the move in order.
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("running {program}"))?;
        let mut orders = ssh.stdin.take().context("no way to ssh")?;
        let events = BufReader::new(ssh.stdout.take().context("no way from ssh")?).lines();
        // If this fails, ssh has said why.
        orders.write_all(agent).await.with_context(|| format!("sending the agent to {}", way.server))?;
        orders.flush().await?;
        Ok(Self { ssh, orders, events })
    }

    pub async fn order(&mut self, order: &str) -> Result<()> {
        self.orders.write_all(format!("{order}\n").as_bytes()).await.context("the agent is gone")?;
        Ok(self.orders.flush().await?)
    }

    /// The next event, or none when the agent has ended. May be dropped while it waits, and loses nothing then.
    pub async fn next(&mut self) -> Result<Option<Value>> {
        let Some(line) = self.events.next_line().await? else {
            let ended = self.ssh.wait().await?;
            ensure!(ended.success(), "the agent or the connection to it ended: {ended}");
            return Ok(None);
        };
        let event: Value = serde_json::from_str(&line).with_context(|| format!("the server said: {line}"))?;
        if event["event"] == "failed" {
            bail!("{}", event["why"].as_str().unwrap_or("the agent failed"));
        }
        Ok(Some(event))
    }
}

/// As one word for a shell.
fn quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not over a network and not as root, but through the same shell commands.
    fn here() -> Way {
        let ssh = ["sh", "-c", "sudo() { shift; \"$@\"; }; eval \"$2\"", "ssh"];
        Way { ssh: ssh.map(String::from).into(), server: "here".into() }
    }

    #[test]
    fn a_word_stays_one_word() {
        for word in ["a", "a b", "it's", "$(reboot)", "", "'"] {
            let out = std::process::Command::new("sh").arg("-c").arg(format!("printf %s {}", quoted(word))).output();
            assert_eq!(String::from_utf8(out.unwrap().stdout).unwrap(), word);
        }
    }

    #[tokio::test]
    async fn an_agent_hears_orders_and_leaves_nothing_behind() {
        let script = br#"#!/bin/sh
printf '{"event": "%s", "me": "%s"}\n' "$1" "$0"; read order; printf '{"event": "%s"}\n' "$order"
"#;
        let mut agent = Agent::start(&here(), script, &["it's on"]).await.unwrap();
        let first = agent.next().await.unwrap().unwrap();
        assert_eq!(first["event"], "it's on");
        agent.order("cut").await.unwrap();
        assert_eq!(agent.next().await.unwrap().unwrap()["event"], "cut");
        assert!(agent.next().await.unwrap().is_none());
        assert!(!std::path::Path::new(first["me"].as_str().unwrap()).exists(), "the agent is still there");
    }
}
