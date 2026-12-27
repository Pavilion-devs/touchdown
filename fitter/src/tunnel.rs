//! The new server's end of the way by which people get here who still come to the old server's address.
//!
//! What the old server passes on comes out of the tunnel as it arrived there, with the address of who sent it. So the old
//! address is one of this server's own, and what answers from there has to go back through the tunnel, and not to the
//! network that this server is on now. Connections that came by the tunnel are marked for that. The mark is on the
//! connection and not only on what this server's own programs say, as a container may be the one that answers.
//!
//! This runs at each start, after the server's own firewall is up, as that may take all rules away when it starts.

use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use touchdown_fitter::settings;
use touchdown_wire::tunnel::{self, End, NAME, PORT};

/// The number of the routes that lead back, and of the rule that has them used.
const ROUTES: &str = "17462";

/// Opens this end, as the file says.
pub fn open(path: &str) -> Result<Value> {
    let end: End = serde_json::from_slice(&fs::read(path).context(path.to_owned())?).context(path.to_owned())?;
    for address in &end.addresses {
        let there = run("ip", &["-o", "-4", "address", "show", "dev", &end.card], None).unwrap_or_default();
        ensure!(
            !there.contains(&format!(" {address}/")),
            "this server has got the old server's address {address} from its new network"
        );
        run("ip", &["address", "replace", &format!("{address}/32"), "dev", "lo"], None)?;
    }
    tunnel::listen(&end, PORT).context("this kernel's WireGuard")?;
    tunnel::meet(&end, None)?;
    // People come from everywhere, and not only from where the routes would send them an answer by the tunnel.
    fs::write(format!("/proc/sys/net/ipv4/conf/{NAME}/rp_filter"), "2").context("rp_filter")?;
    run("ip", &["route", "replace", "default", "dev", NAME, "table", ROUTES], None)?;
    let (nft, iptables) = (has("nft"), has("iptables"));
    let who = who_goes_back(&end, nft || iptables);
    for one in &who {
        let rule: Vec<&str> = one.iter().map(String::as_str).chain(["lookup", ROUTES, "priority", ROUTES]).collect();
        // Those of an earlier try, as the kernel takes the same one twice.
        while run("ip", &[&["rule", "del"], &rule[..]].concat(), None).is_ok() {}
        run("ip", &[&["rule", "add"], &rule[..]].concat(), None)?;
    }
    if nft {
        run("nft", &["-f", "-"], Some(&settings::way_back(NAME, PORT, &end.addresses, true)))?;
    } else if iptables {
        run("sh", &["-e"], Some(&settings::way_back(NAME, PORT, &end.addresses, false)))?;
    }
    let let_in = let_in(nft, iptables)?;
    Ok(json!({"event": "tunnel", "let_in": let_in}))
}

/// By which rule answers go back: those of marked connections, or, where nothing can mark them, all that this server says
/// from the old address. There is no container there either, nor a rule that leads from the new address to the old one.
fn who_goes_back(end: &End, marks: bool) -> Vec<Vec<String>> {
    if marks {
        return vec![vec!["fwmark".into(), settings::MARK.into()]];
    }
    end.addresses.iter().map(|address| vec!["from".into(), address.to_string()]).collect()
}

/// Has the server's firewall let the tunnel in, if it has one that keeps others out. Answers what was asked to.
fn let_in(nft: bool, iptables: bool) -> Result<Vec<String>> {
    let port = PORT.to_string();
    let mut asked = Vec::new();
    if iptables {
        let rules = run("iptables", &["-S", "INPUT"], None).unwrap_or_default();
        if rules.lines().any(|line| line != "-P INPUT ACCEPT") {
            let rule = ["INPUT", "-p", "udp", "--dport", &port, "-j", "ACCEPT"];
            run("iptables", &[&["-I"], &rule[..]].concat(), None)?;
            asked.push("iptables".to_owned());
        }
    }
    if nft {
        for [family, table, chain] in settings::doors(&run("nft", &["list", "ruleset"], None)?, iptables) {
            let rule = ["insert", "rule", &family, &table, &chain, "udp", "dport", &port, "accept"];
            run("nft", &rule, None)?;
            asked.push(format!("{family} {table} {chain}"));
        }
    }
    Ok(asked)
}

fn has(program: &str) -> bool {
    ["/usr/sbin", "/sbin", "/usr/bin", "/bin"].iter().any(|folder| fs::metadata(format!("{folder}/{program}")).is_ok())
}

fn run(program: &str, words: &[&str], input: Option<&str>) -> Result<String> {
    let mut command = Command::new(program);
    command.args(words).stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().context(program.to_owned())?;
    if let (Some(mut to), Some(input)) = (child.stdin.take(), input) {
        to.write_all(input.as_bytes())?;
    }
    let ran = child.wait_with_output()?;
    if !ran.status.success() {
        bail!("`{program} {}`: {}", words.join(" "), String::from_utf8_lossy(&ran.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&ran.stdout).into_owned())
}
