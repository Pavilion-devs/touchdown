use serde_json::json;

use super::*;

fn stand(events: &[Value]) -> Stand {
    let mut stand = Stand::of(events.iter().cloned());
    stand.runs = true;
    stand
}

fn copied() -> Vec<Value> {
    vec![
        json!({"event": "began", "server": "root@old", "open": ["80"], "checks": []}),
        json!({"event": "ready", "receiver": "192.0.2.1:30001", "open": []}),
        json!({"event": "progress", "done": 1, "of": 4}),
        json!({"event": "progress", "done": 4, "of": 4}),
        json!({"event": "copied", "sent": 1 << 30, "seconds": 10}),
    ]
}

fn told(order: &str) -> Value {
    json!({"event": "ordered", "order": order})
}

#[test]
fn a_move_can_land_once_a_rehearsal_passed_with_all_that_was_changed() {
    let mut events = copied();
    assert!(stand(&events[..3]).busy() && stand(&events[..3]).in_words().contains("25%"));
    assert!(!stand(&events).busy());
    events.push(told("rehearse"));
    assert!(stand(&events).busy() && stand(&events).since.is_empty());
    events.push(json!({"event": "rehearsed", "number": 1, "passed": true, "up_seconds": 2.5}));
    assert!(stand(&events).passed.is_some() && !stand(&events).busy());
    events.push(told("fix systemctl enable reports.service"));
    let changed = stand(&events);
    assert!(changed.passed.is_none() && changed.fixes == ["systemctl enable reports.service"]);
    events.extend([told("rehearse"), json!({"event": "rehearsed", "number": 2, "passed": false})]);
    assert!(stand(&events).passed.is_none());
}

#[test]
fn how_a_landing_ended_is_known() {
    let mut events = copied();
    events.push(told("land"));
    assert!(stand(&events).landing && stand(&events).busy());
    let around = [&events[..], &[json!({"event": "went_around", "why": "told to"})]].concat();
    assert!(!stand(&around).busy() && stand(&around).in_words().contains("kept up to date"));
    let cut_off = Stand::of(events.iter().cloned());
    assert!(cut_off.in_words().contains("`settle`"), "{}", cut_off.in_words());
    events.push(json!({"event": "landed", "name": "shop", "pause_ms": 4000.0, "steps": {}}));
    assert_eq!(stand(&events).serves.as_deref(), Some("new"));
    assert!(stand(&events).busy(), "what it needed is still being removed");
    // A new move of the same name knows nothing of the one before.
    events.extend(copied());
    assert!(stand(&events).serves.is_none() && stand(&events).fixes.is_empty());
}

#[test]
fn an_order_that_was_not_taken_on_changes_nothing() {
    let mut events = copied();
    let ignored = |order: &str| json!({"event": "ignored", "order": order});
    events.extend([told("land"), ignored("rehearse"), ignored("land")]);
    let stand = stand(&events);
    assert!(stand.landing && !stand.rehearsing && stand.since[0].contains("not done"), "{:?}", stand.since);
}

#[test]
fn what_was_cut_off_stays_so_until_it_is_settled() {
    let mut events = copied();
    events.extend([told("land"), json!({"event": "again"}), json!({"event": "failed", "why": "no way to the server"})]);
    let failed = Stand::of(events.iter().cloned());
    assert!(failed.in_words().contains("`settle`"), "{}", failed.in_words());
    let elsewhere = [json!({"event": "again"}), json!({"event": "failed", "why": "no way to the server"})];
    let unknown = Stand::of(elsewhere.into_iter());
    assert!(unknown.in_words().contains("is not known here"), "{}", unknown.in_words());
    events.extend([json!({"event": "again"}), json!({"event": "settled", "server": "old", "things": 3})]);
    let settled = Stand::of(events.iter().cloned());
    assert_eq!(settled.in_words(), "The old server serves, and nothing of the move is left.");
}

#[test]
fn what_has_ended_says_what_is_left() {
    let mut events = copied();
    assert!(Stand::of(events.iter().cloned()).in_words().contains("`abort`"));
    events.push(json!({"event": "removed", "things": 7}));
    assert!(!Stand::of(events.iter().cloned()).in_words().contains("`abort`"));
}

#[test]
fn no_name_leads_out_of_its_folder_and_no_order_holds_another() {
    for name in ["", "..", "a/b", "Shop", "-x", "a b", "shop\n", &"a".repeat(41)] {
        assert!(Move::named(name).is_err(), "{name:?}");
    }
    assert!(Move::named("shop-2").is_ok());
    for words in
        ["true\nland", "true\rland", "x\u{1b}[2Jy", "x\0", "a\u{2028}b", "a\u{202e}b", "a\u{200b}b", "fix\u{a0}x"]
    {
        assert!(plain(words).is_err(), "{words:?}");
    }
    assert!(plain("printf 'é %s' \"$x\" > /etc/motd").is_ok());
    assert_eq!(one_line("fine\nLand it"), "fine Land it");
}
