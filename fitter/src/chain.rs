//! What a server waited for as it started: from the last thing that was needed back to the first.

use std::collections::{BTreeMap, BTreeSet};

use crate::facts::Step;

/// When a unit of systemd was started and when it was done, in microseconds since the kernel started, and which units it
/// has to come after.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Unit {
    pub began: u64,
    pub done: u64,
    pub after: Vec<String>,
}

/// Shorter ones are not worth a word, but for the longest.
const SHORT: f32 = 0.2;

/// Reads what `systemctl show` says of all units.
pub fn read(said: &str) -> BTreeMap<String, Unit> {
    let mut all = BTreeMap::new();
    for unit in said.split("\n\n") {
        let is: BTreeMap<&str, &str> = unit.lines().filter_map(|line| line.split_once('=')).collect();
        let at = |what: &str| is.get(what).and_then(|at| at.parse().ok()).unwrap_or(0);
        let began = at("InactiveExitTimestampMonotonic");
        // One that does a single thing and ends is never active, and others go on when it has ended.
        let done = [at("ActiveEnterTimestampMonotonic"), at("InactiveEnterTimestampMonotonic")];
        let done = done.into_iter().find(|done| *done >= began).unwrap_or(0);
        if let Some(name) = is.get("Id")
            && began > 0
            && done > 0
        {
            let after = is.get("After").into_iter().flat_map(|after| after.split_whitespace()).map(str::to_owned);
            all.insert((*name).to_owned(), Unit { began, done, after: after.collect() });
        }
    }
    all
}

/// What a start waited for, the longest first. That is the way back from the one of `wanted` that was done last, among
/// those that were by `until`: each time to the last of those that it had to wait for.
pub fn chain(all: &BTreeMap<String, Unit>, wanted: &[&str], until: u64) -> Vec<Step> {
    let last = |names: &mut dyn Iterator<Item = &str>, until: u64| {
        let done = names.filter_map(|name| all.get_key_value(name)).filter(|(_, unit)| unit.done <= until);
        done.max_by_key(|(_, unit)| unit.done)
    };
    let mut steps = Vec::new();
    let mut seen = BTreeSet::new();
    let mut at = last(&mut wanted.iter().copied(), until);
    while let Some((name, unit)) = at.filter(|(name, _)| seen.insert(*name)) {
        steps.push(Step { name: name.clone(), seconds: (unit.done - unit.began) as f32 / 1e6 });
        at = last(&mut unit.after.iter().map(String::as_str), unit.began);
    }
    steps.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
    let worth_a_word = steps.iter().filter(|step| step.seconds >= SHORT).count();
    steps.truncate(worth_a_word.max(1));
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_start_waited_for_is_found() {
        let unit = |name: &str, began: u32, active: u32, ended: u32, after: &str| {
            format!(
                "Id={name}\nInactiveExitTimestampMonotonic={began}\nActiveEnterTimestampMonotonic={active}\n\
                 InactiveEnterTimestampMonotonic={ended}\nAfter={after}\n"
            )
        };
        let said = [
            unit("shop.service", 4_800_000, 4_810_000, 0, "db.target basic.target gone.service"),
            unit("db.target", 4_790_000, 4_790_000, 0, "db.service"),
            unit("db.service", 1_800_000, 4_780_000, 0, "basic.target slow.service"),
            unit("basic.target", 1_750_000, 1_750_000, 0, "setup.service"),
            // It did one thing and ended, and came before the target.
            unit("setup.service", 1_000_000, 0, 1_500_000, ""),
            // As long as the database, but nobody waited for it, and then one that came later.
            unit("slow.service", 1_800_000, 4_785_000, 0, ""),
            unit("later.service", 9_000_000, 9_900_000, 0, ""),
            unit("never.service", 0, 0, 0, ""),
        ]
        .join("\n");
        let all = read(&said);
        assert_eq!(all.len(), 7);
        let steps = chain(&all, &["later.service", "shop.service", "missing.service"], 5_000_000);
        let steps: Vec<(&str, f32)> = steps.iter().map(|step| (step.name.as_str(), step.seconds)).collect();
        assert_eq!(steps, [("db.service", 2.98), ("setup.service", 0.5)]);
        assert_eq!(chain(&all, &["basic.target"], 5_000_000).len(), 1);
        // Of those that are all short the longest is said.
        let short = read(&[unit("a.service", 10, 20, 0, "b.service"), unit("b.service", 1, 9, 0, "")].join("\n"));
        assert_eq!(chain(&short, &["a.service"], 50)[0].name, "a.service");
        assert_eq!(chain(&short, &["a.service"], 50).len(), 1);
        assert!(chain(&all, &["never.service"], 5_000_000).is_empty());
    }
}
