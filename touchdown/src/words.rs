//! What happens in a move, as a person is told of it.

use serde_json::Value;

/// What a person wants to know of an event, if anything.
pub fn in_words(event: &Value) -> Option<String> {
    let number = |key: &str| event[key].as_f64().unwrap_or_default();
    let text = |key: &str| event[key].as_str().unwrap_or_default();
    let gib = |bytes: f64| bytes / f64::from(1 << 30);
    Some(match text("event") {
        // The agent finds the disk once more when it begins to copy.
        "found" if event["server"].is_null() => return None,
        "found" => {
            let of = |key: &str| event["server"][key].as_str().unwrap_or("?");
            format!(
                "{} can be moved while it runs: {:.1} GiB, {}, Linux {}, starts by {}",
                text("disk"),
                gib(number("size")),
                of("system"),
                of("kernel"),
                of("starts_by")
            )
        }
        "ready" => {
            let open =
                list(&event["open"], ", ", |open| Some(format!("{} for port {}", open["at"].as_str()?, open["port"])));
            let open = if open.is_empty() { open } else { format!(". The new server will be at {open}") };
            format!("the receiver runs on Virtax, at {}{open}", text("receiver"))
        }
        "tracking" => "the agent sees every write from now on".into(),
        "progress" => format!("  {:3.0}% copied", 100.0 * number("done") / number("of").max(1.0)),
        "copied" => format!("first round done: {:.1} GiB in {:.0} s", gib(number("sent")), number("seconds")),
        "cut" => format!(
            "{}: a whole copy, checked, as disk {}. Writes were held for {:.0} ms",
            text("name"),
            text("disk"),
            number("frozen_ms")
        ),
        "held" => format!("{}: a whole copy, checked, as disk {}. Writes are held", text("name"), text("disk")),
        "landing" => "landing: a machine starts on Virtax, and waits for the server's last state".into(),
        "starts_to_follow" => "the new server starts, as far as its database, which is to follow the old one's".into(),
        "following" => "the new server's database follows the old one's, and could take over in a moment".into(),
        "not_following" => {
            let again = event["again_seconds"].as_u64().map(|wait| format!(". It is tried again in {wait} s"));
            format!(
                "the new server's database does not follow the old one's, so a landing starts it anew: {}{}",
                text("why"),
                again.unwrap_or_default()
            )
        }
        "waiting" => "it waits. Now a fence is put in place around the old server, still open".into(),
        "not_open_yet" => format!("the new server cannot be reached yet, and that is tried again: {}", text("why")),
        "holding" => "the old server is held, and nobody is served from now on".into(),
        "catching_up" => format!(
            "still catching up: {:.0} MiB had changed on the old server, and sending that took {:.0} s",
            number("changed") / f64::from(1 << 20),
            number("seconds")
        ),
        "much_left" => format!(
            "this server writes about as fast as its line to Virtax can carry. So nobody will be served for about {:.0} s \
             while its last blocks are sent, and then until the new one has started",
            number("seconds")
        ),
        "link_lost" => format!(
            "the old server does not reach the receiver on Virtax ({}), and tries for {:.0} s",
            text("why"),
            number("seconds")
        ),
        "link_back" => format!("the old server reaches the receiver on Virtax again, after {:.0} s", number("seconds")),
        "left_over" => format!("not all is as it should be on Virtax: {}", text("why")),
        "unheard" => format!("the old server did not answer ({}), and is asked again", text("why")),
        "landed" => {
            let steps = event["steps"].as_object().into_iter().flatten();
            let steps = steps.map(|(step, ms)| {
                format!(
                    "{} {:.1}",
                    step.trim_end_matches("_ms").replace('_', " "),
                    ms.as_f64().unwrap_or_default() / 1e3
                )
            });
            let open = list(&event["open"], "", |open| {
                Some(format!("\n  port {} is at {}", open["port"], open["at"].as_str()?))
            });
            format!(
                "landed: {} serves on Virtax, and the old server is fenced. Nobody was served for {:.1} s\n  in seconds: {}{open}",
                text("name"),
                number("pause_ms") / 1e3,
                steps.collect::<Vec<_>>().join(", ")
            )
        }
        "way_on" => {
            let ended = match event["ended"].as_u64() {
                None | Some(0) => String::new(),
                Some(ended) => format!(". {ended} connections with the old server were ended, so that they come again"),
            };
            match (event["wanted"] == true, event["met"] == true) {
                (false, _) => format!("nobody is passed on who still comes to the old server{ended}"),
                (true, true) => format!("who still comes to the old address is passed on to the new server{ended}"),
                (true, false) => format!(
                    "who still comes to the old address reaches nobody yet, as the new server does not answer the old one: \
                     may that send UDP to {}? It goes on trying{ended}",
                    text("to")
                ),
            }
        }
        "no_way_on" => format!("who still comes to the old address reaches nobody: {}", text("why")),
        "visitors" => {
            let ago = event["seconds_ago"].as_u64();
            let last = ago.map_or_else(String::new, |ago| format!(", the last one {}", since(ago)));
            let tunnel = if event["met"] == true { "" } else { ". The new server does not answer the old one" };
            let who = list(&event["who"], "", |who| {
                let ago = since(who["seconds_ago"].as_u64()?);
                Some(format!("\n  {} from {}, the last one {ago}", who["connections"], who["from"].as_str()?))
            });
            let others = event["others"].as_u64().filter(|others| *others > 0);
            let others = others.map_or_else(String::new, |others| format!("\n  and from {others} more"));
            let counted = event["counted_for"].as_u64().unwrap_or_default();
            // A week has every day in it on which somebody may have something to do.
            let end = match (who.is_empty(), counted) {
                (false, _) => "\n  once nobody of these matters to you, the old server can be turned off",
                (true, 604_800..) => {
                    "\n  so the old server can be turned off, unless somebody comes less often than that"
                }
                (true, _) => "\n  look again when that is a week, before you turn the old server off",
            };
            let anew = if event["anew"] == true { ". It was started again then, and counts anew since" } else { "" };
            let number = match event["number"].as_u64() {
                Some(0) => "nobody".into(),
                Some(1) => "1 connection".into(),
                number => format!("{} connections", number.unwrap_or_default()),
            };
            format!(
                "{number} came by the old address in the last {}{last}{tunnel}{anew}{who}{others}{end}",
                long(counted)
            )
        }
        "went_around" => format!("went around, and the old server goes on: {}", text("why")),
        "unsettled" => format!(
            "it is not known how the landing ended: {}\n  nothing was thrown away. If the old server does not serve by \
             itself, `touchdown settle` finds out from it, and ends it either way",
            text("why")
        ),
        "started_again" => "the new server did not run, and was started again".into(),
        "settled" if text("server") == "new" => "the landing was done: the new server serves".into(),
        "settled" => {
            let disks = list(&event["disks"], ", ", |disk| Some(disk.as_str()?.to_owned()));
            let kept = if disks.is_empty() {
                disks
            } else {
                format!("\n  what the new server had is still on Virtax, on {disks}")
            };
            format!("the landing was called off: the old server serves{kept}")
        }
        "thawed" if event["held"] == true => "the old server goes on".into(),
        "thawed" => "the old server had been let go before, so what landed is not its last state".into(),
        "rehearsing" => "rehearsing: the copy is fitted and started, which takes a minute or so".into(),
        "rehearsed" => rehearsed_in_words(event),
        "before" => format!("what is to run before a cut took {:.1} s", number("seconds")),
        "unable" => format!("no copy was made: {}", text("why")),
        "ignored" => format!("`{}` was not done, as something else goes on, or it is not understood", text("order")),
        "captured" => format!(
            "one moment of {} is kept, with its memory, after {:.1} s. Its copies start from there",
            text("name"),
            number("seconds")
        ),
        "forked" => {
            let open = list(&event["open"], "", |open| {
                Some(format!("\n  port {} is at {}", open["port"], open["at"].as_str()?))
            });
            format!("{} runs after {:.1} s, with no way out{open}", text("name"), number("seconds"))
        }
        "ending_forks" => format!("stopping, and removing the copies of {}", text("name")),
        "ended_forks" => format!("{} copies of {} are gone", event["copies"], text("name")),
        "removed" => format!("removed {} things from Virtax", number("things")),
        "failed" => format!("failed: {}", text("why")),
        _ => return None,
    })
}

/// How long ago something was, as people say it.
fn since(seconds: u64) -> String {
    format!("{} ago", long(seconds))
}

fn long(seconds: u64) -> String {
    match seconds {
        0..=119 => format!("{seconds} s"),
        120..=7199 => format!("{} minutes", seconds / 60),
        7200..=172_799 => format!("{} hours", seconds / 3600),
        _ => format!("{} days", seconds / 86400),
    }
}

fn list(all: &Value, between: &str, words: impl Fn(&Value) -> Option<String>) -> String {
    all.as_array().into_iter().flatten().filter_map(words).collect::<Vec<_>>().join(between)
}

pub fn rehearsed_in_words(event: &Value) -> String {
    let mut lines = Vec::new();
    for change in event["changes"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        lines.push(format!("  changed: {change}"));
    }
    if let Some(why) = event["why"].as_str() {
        lines.push(format!("  the rehearsal could not be done: {why}"));
    }
    for finding in event["found"].as_array().into_iter().flatten() {
        let sign = if finding["bad"] == true { "  ✗" } else { "  note:" };
        lines.push(format!("{sign} {}", finding["what"].as_str().unwrap_or_default()));
    }
    lines.push(if event["passed"] == true {
        let up = event["up_seconds"].as_f64().unwrap_or_default();
        let slow = list(&event["waits_for"], ", ", |step| {
            Some(format!("{} {:.1} s", step["name"].as_str()?, step["seconds"].as_f64()?))
        });
        let slow = if slow.is_empty() { slow } else { format!(". What it waited for longest: {slow}") };
        let hint = if waits_for_postgresql(event) { format!("\n  {CHECKPOINT}") } else { String::new() };
        format!(
            "rehearsal passed: {up:.1} s after it got its disk the copy had all that the old server has{slow}{hint}"
        )
    } else {
        "rehearsal failed: put this right, on the old server or with `fix`, and rehearse again".into()
    });
    lines.join("\n")
}

/// Such a database starts as after a loss of power, and goes through all that it had not written out yet.
const CHECKPOINT: &str = "PostgreSQL starts faster when it writes out what it has right before each cut: \
                          before su postgres -c 'psql -qc checkpoint'";

fn waits_for_postgresql(event: &Value) -> bool {
    let slow = |step: &Value| {
        step["name"].as_str().is_some_and(|name| name.starts_with("postgresql@"))
            && step["seconds"].as_f64() > Some(2.0)
    };
    event["waits_for"].as_array().is_some_and(|steps| steps.iter().any(slow))
}
