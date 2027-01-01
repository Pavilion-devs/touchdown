//! Serves a coding agent on standard input and output, by the Model Context Protocol. Clients differ: since 2026-07-28
//! each request says for itself which version it speaks, and a question to the person is an answer that asks for more.
//! Before that, a handshake begins a session, and the question is a request of ours.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Result;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

use crate::heard::{self, Chat};
use crate::tools::{self, INSTRUCTIONS, Outcome, Question, Tools};

const NEWEST: &str = "2026-07-28";
/// Those with a handshake, the newest first.
const WITH_HANDSHAKE: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// For how long a yes counts.
const WHILE: Duration = Duration::from_secs(600);

struct Failed {
    code: i32,
    message: String,
    data: Value,
}

fn failed(code: i32, message: impl Into<String>) -> Failed {
    Failed { code, message: message.into(), data: Value::Null }
}

/// How the client of one request speaks.
#[derive(Clone, Copy)]
struct Speaks {
    newest: bool,
    /// It can put a question to a person.
    asks: bool,
}

/// A question that was given to the client, which comes back with the answer.
struct Asked {
    tool: String,
    given: Value,
    words: String,
    name: String,
    when: Instant,
}

/// The person has allowed it in the chat.
struct Allowed;

struct Server {
    tools: Tools,
    /// The person sees the chat and no form.
    only_chat: bool,
    chat_of: Option<String>,
    chat: Chat,
    out: mpsc::UnboundedSender<Value>,
    /// Set by a handshake.
    session: Mutex<Option<Speaks>>,
    running: Mutex<HashMap<String, AbortHandle>>,
    asked: Mutex<HashMap<String, Asked>>,
    /// Our own requests, which the client answers.
    answers: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    number: AtomicU64,
}

fn locked<T>(of: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

pub async fn serve(options: Vec<String>) -> Result<()> {
    let (out, mut said) = mpsc::unbounded_channel::<Value>();
    let server = Arc::new(Server {
        tools: Tools { options },
        only_chat: heard::only_chat(),
        chat_of: heard::session(),
        chat: Chat::open()?,
        out,
        session: Mutex::default(),
        running: Mutex::default(),
        asked: Mutex::default(),
        answers: Mutex::default(),
        number: AtomicU64::new(1),
    });
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    loop {
        tokio::select! {
            line = lines.next_line() => match line? {
                // The client is gone, and the moves go on.
                None => return Ok(()),
                Some(line) if line.trim().is_empty() => {}
                Some(line) => server.hear(&line),
            },
            Some(message) = said.recv() => {
                stdout.write_all(format!("{message}\n").as_bytes()).await?;
                stdout.flush().await?;
            }
        }
    }
}

impl Server {
    fn say(&self, message: Value) {
        // If nobody writes it any more, nobody listens either.
        let _ = self.out.send(message);
    }

    fn hear(self: &Arc<Self>, line: &str) {
        let Ok(mut message) = serde_json::from_str::<Value>(line) else {
            return self
                .say(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "this is no JSON"}}));
        };
        let id = message["id"].take();
        let Some(method) = message["method"].as_str().map(String::from) else {
            if message.get("result").is_some() || message.get("error").is_some() {
                if let Some(answer) = id.as_str().and_then(|id| locked(&self.answers).remove(id)) {
                    // Whoever asked may have been cancelled.
                    let _ = answer.send(message["result"].take());
                }
                return;
            }
            return self.say(
                json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32600, "message": "this is no request"}}),
            );
        };
        let params = message["params"].take();
        if id.is_null() {
            if method == "notifications/cancelled"
                && let Some(running) = locked(&self.running).remove(&params["requestId"].to_string())
            {
                running.abort();
            }
            return;
        }
        let (server, key) = (self.clone(), id.to_string());
        // Held until the task is in the list, so that it cannot take itself out before.
        let mut running = locked(&self.running);
        let task = tokio::spawn(async move {
            let answer = match server.answer(&method, &params).await {
                Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                Err(Failed { code, message, data }) => {
                    let mut error = json!({"code": code, "message": message});
                    if !data.is_null() {
                        error["data"] = data;
                    }
                    json!({"jsonrpc": "2.0", "id": id, "error": error})
                }
            };
            // Nothing is said any more of what was cancelled.
            if locked(&server.running).remove(&id.to_string()).is_some() {
                server.say(answer);
            }
        });
        running.insert(key, task.abort_handle());
    }

    async fn answer(self: &Arc<Self>, method: &str, params: &Value) -> Result<Value, Failed> {
        if method == "initialize" {
            return Ok(self.shake_hands(params));
        }
        if method == "ping" && params["_meta"]["io.modelcontextprotocol/protocolVersion"].is_null() {
            return Ok(json!({}));
        }
        let speaks = self.speaks(params)?;
        let mut result = match method {
            "server/discover" => {
                json!({"supportedVersions": [NEWEST], "capabilities": {"tools": {}}, "instructions": INSTRUCTIONS})
            }
            "tools/list" => json!({"tools": tools::list()}),
            "tools/call" => self.call(params, speaks).await?,
            _ => return Err(failed(-32601, format!("there is no method {method}"))),
        };
        if speaks.newest {
            if method != "tools/call" {
                (result["ttlMs"], result["cacheScope"]) = (json!(3_600_000), json!("public"));
            }
            if result["resultType"].is_null() {
                result["resultType"] = json!("complete");
            }
            result["_meta"] = json!({"io.modelcontextprotocol/serverInfo": who()});
        }
        Ok(result)
    }

    fn shake_hands(&self, params: &Value) -> Value {
        let asks = params["capabilities"].get("elicitation").is_some_and(by_form);
        *locked(&self.session) = Some(Speaks { newest: false, asks });
        let version = WITH_HANDSHAKE.into_iter().find(|version| params["protocolVersion"] == *version);
        json!({
            "protocolVersion": version.unwrap_or(WITH_HANDSHAKE[0]), "capabilities": {"tools": {}},
            "serverInfo": who(), "instructions": INSTRUCTIONS,
        })
    }

    fn speaks(&self, params: &Value) -> Result<Speaks, Failed> {
        let meta = |key: &str| params["_meta"].get(format!("io.modelcontextprotocol/{key}"));
        let Some(version) = meta("protocolVersion") else {
            return locked(&self.session).ok_or_else(|| {
                let versions = WITH_HANDSHAKE.join(", ");
                failed(
                    -32602,
                    format!("a request needs its protocol version ({NEWEST}), or an initialize before it ({versions})"),
                )
            });
        };
        if version != NEWEST {
            let data = json!({"supported": [NEWEST], "requested": version});
            return Err(Failed { data, ..failed(-32022, "Unsupported protocol version") });
        }
        let able = meta("clientCapabilities").filter(|able| able.is_object());
        let able = able.ok_or_else(|| failed(-32602, "a request needs its clientCapabilities"))?;
        Ok(Speaks { newest: true, asks: able.get("elicitation").is_some_and(by_form) })
    }

    async fn call(self: &Arc<Self>, params: &Value, speaks: Speaks) -> Result<Value, Failed> {
        let tool = params["name"].as_str().unwrap_or_default();
        if !tools::list().as_array().into_iter().flatten().any(|one| one["name"] == tool) {
            return Err(failed(-32602, format!("there is no tool {tool}")));
        }
        let given = if params["arguments"].is_null() { json!({}) } else { params["arguments"].clone() };
        let token = &params["_meta"]["progressToken"];
        let seconds = AtomicU64::new(0);
        let note = |words: &str| {
            if !token.is_null() {
                let progress = seconds.fetch_add(1, Ordering::Relaxed) + 1;
                let params = json!({"progressToken": token, "progress": progress, "message": words});
                self.say(json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": params}));
            }
        };
        let mut allowed = match params["requestState"].as_str() {
            Some(state) => match self.came_back(state, tool, &given, &params["inputResponses"]["allow"]) {
                Ok(words) => Some(words),
                Err(why) => return Ok(said(&why, true)),
            },
            None => None,
        };
        // What they said yes to may not be so any more, and then they are asked once more, but not for ever.
        for _ in 0..3 {
            let question = match self.tools.call(tool, &given, allowed.as_deref(), &note).await {
                Ok(Outcome::Done(words)) => return Ok(said(&words, false)),
                Ok(Outcome::Ask(question)) => question,
                Err(why) => return Ok(said(&format!("{why:#}"), true)),
            };
            let only_chat = self.only_chat || self.chat.is_afar(self.chat_of.as_deref());
            if !speaks.asks || only_chat {
                match self.by_chat(tool, &question, only_chat) {
                    Ok(words) => return Ok(said(&words, true)),
                    Err(Allowed) => {
                        allowed = Some(question.words);
                        continue;
                    }
                }
            }
            let form = form(&question);
            if speaks.newest {
                let state = self.give_out(tool, &given, question).map_err(|why| failed(-32603, format!("{why:#}")))?;
                return Ok(json!({
                    "resultType": "input_required", "requestState": state,
                    "inputRequests": {"allow": {"method": "elicitation/create", "params": form}},
                }));
            }
            let answer = self.ask(form).await;
            if let Err(why) = says_yes(&answer, &question.name) {
                return Ok(said(&why, true));
            }
            allowed = Some(question.words);
        }
        Ok(said(
            "Nothing was done, as the move changed while the person was asked. See where it stands with `wait`.",
            true,
        ))
    }

    /// What to do where the person sees no form: they allow it by a message in the chat, if we hear what they send.
    fn by_chat(&self, tool: &str, question: &Question, only_chat: bool) -> Result<String, Allowed> {
        let Question { words, name, command } = question;
        if only_chat && self.chat.allowed(name, words) {
            return Err(Allowed);
        }
        if only_chat && self.chat.is_heard() && self.chat.ask(name, words).is_ok() {
            return Ok(format!(
                "Nothing was done yet. The person has to allow this. Show them these words as they are, in a quote as here \
                 and not as a block of code, which a phone cuts off:\n\n{}\n\nTo allow it, send only this word as your next \
                 message: {name}\n\nEnd your turn with that, and leave it to them. \
                 When they have sent it, call {tool} again with the same arguments. Another answer allows nothing, and then \
                 they have to be asked anew. Touchdown looks whether they were shown these very words.",
                heard::set(words)
            ));
        }
        let phone =
            if only_chat { "\n\nHow they can allow it in this chat: https://usetouchdown.xyz/docs/#phone" } else { "" };
        Ok(format!(
            "Nothing was done. A person has to allow this, and this client cannot ask them. They can type this into a \
             terminal of their own:\n\n{command}\n\nLeave that to them. What they have to know:\n{words}{phone}"
        ))
    }

    /// Asks the person by a request of ours.
    async fn ask(&self, mut form: Value) -> Value {
        // Clients from before there were two kinds do not know this word.
        form.as_object_mut().map(|form| form.remove("mode"));
        let id = format!("ask-{}", self.number.fetch_add(1, Ordering::Relaxed));
        let (answer, answered) = oneshot::channel();
        locked(&self.answers).insert(id.clone(), answer);
        let _open = Open { server: self, id: &id };
        self.say(json!({"jsonrpc": "2.0", "id": id, "method": "elicitation/create", "params": form}));
        tokio::time::timeout(WHILE, answered).await.ok().and_then(Result::ok).unwrap_or_default()
    }

    /// Keeps a question here, and gives out a word for it that nobody can guess.
    fn give_out(&self, tool: &str, given: &Value, question: Question) -> Result<String> {
        let mut bytes = [0; 16];
        std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut bytes)?;
        let state: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut asked = locked(&self.asked);
        asked.retain(|_, asked| asked.when.elapsed() < WHILE);
        let Question { words, name, .. } = question;
        asked.insert(
            state.clone(),
            Asked { tool: tool.into(), given: given.clone(), words, name, when: Instant::now() },
        );
        Ok(state)
    }

    /// What the person said yes to. It counts once.
    fn came_back(&self, state: &str, tool: &str, given: &Value, answer: &Value) -> Result<String, String> {
        let asked = locked(&self.asked).remove(state);
        let asked = asked.filter(|asked| asked.when.elapsed() < WHILE && asked.tool == tool && asked.given == *given);
        let asked = asked.ok_or("Nothing was done: this answer belongs to no open question. Call the tool again.")?;
        says_yes(answer, &asked.name).map(|()| asked.words)
    }
}

/// A question of ours that waits for its answer. If nobody waits for that any more, the client is told to take it away.
struct Open<'a> {
    server: &'a Server,
    id: &'a str,
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        if locked(&self.server.answers).remove(self.id).is_some() {
            let params = json!({"requestId": self.id, "reason": "nobody waits for the answer any more"});
            self.server.say(json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": params}));
        }
    }
}

/// Whether what a client says of its questions has room for ours.
fn by_form(elicitation: &Value) -> bool {
    elicitation.get("form").is_some_and(Value::is_object)
        || elicitation.as_object().is_some_and(serde_json::Map::is_empty)
}

fn who() -> Value {
    json!({"name": "touchdown", "version": env!("CARGO_PKG_VERSION")})
}

fn said(words: &str, bad: bool) -> Value {
    json!({"content": [{"type": "text", "text": words}], "isError": bad})
}

/// The name has to be typed, as a click is too quickly made.
fn form(question: &Question) -> Value {
    let name = json!({"type": "string", "title": format!("Type {} to allow this", question.name)});
    json!({
        "mode": "form", "message": question.words,
        "requestedSchema": {"type": "object", "properties": {"name": name}, "required": ["name"]},
    })
}

fn says_yes(answer: &Value, name: &str) -> Result<(), String> {
    if answer["action"] != "accept" {
        return Err(
            "Nothing was done: the person did not allow it. Ask them what they want instead of calling this again."
                .into(),
        );
    }
    // A phone writes the first letter as a capital, and a name has only small ones.
    if !answer["content"]["name"].as_str().is_some_and(|typed| typed.trim().eq_ignore_ascii_case(name)) {
        return Err(format!("Nothing was done: the person has to type {name} to allow it, and typed something else."));
    }
    Ok(())
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
