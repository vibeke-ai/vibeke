use super::{Mode, Popup, tick};
use crate::drafts::tests::{ch, commands, fleet_n, named, only, reply, reply_err, screen, typ};
use serde_json::{Value, json};
use vk_proto::input::NamedKey;

fn snapshot(n: usize) -> Value {
    let posts: Vec<_> = (1..=n)
        .map(|i| {
            json!({
                "id": format!("p{i}"), "seq": i, "author": "r1", "harness": "codex",
                "workspace": "w1", "body": format!("message {i}.")
            })
        })
        .collect();
    json!({
        "room": "private", "posts": posts,
        "agents": [{"run":"r1","state":"working","harness":"codex","status":"Preparing tests"}],
        "reservations": [{"id":"l1","service":"api","environment":"staging","owner":"r1"}]
    })
}

fn refresh(app: &mut crate::app::App) {
    let Mode::Popup(Popup::AgentInbox(v)) = &mut app.mode else {
        panic!()
    };
    v.next = Some(crate::time::Instant::now());
    tick(app);
}

#[test]
fn palette_reads_as_user_and_replies_to_the_selected_post() {
    let (mut app, mut rx) = fleet_n(1);
    crate::nav::open_palette(&mut app, "Agent inbox".into());
    app.on_key(named(NamedKey::Enter));
    let (req, params) = only(&commands(&mut rx[0]), "inbox.peek");
    assert_eq!(params, json!({"workspace":"W1"}));
    reply(&mut app, 0, req, snapshot(30));
    assert!(screen(&app).contains("message 30."));
    app.on_key(named(NamedKey::Home));
    assert!(screen(&app).contains("message 1."));
    app.on_key(ch('r'));
    app.on_paste("Ready?".to_string());
    refresh(&mut app);
    let (req, _) = only(&commands(&mut rx[0]), "inbox.peek");
    reply(&mut app, 0, req, snapshot(31));
    assert!(screen(&app).contains("Reply to #1"));
    app.on_key(named(NamedKey::Enter));
    app.on_key(named(NamedKey::Enter));
    let (req, params) = only(&commands(&mut rx[0]), "inbox.publish");
    assert_eq!(
        params,
        json!({"workspace":"W1","room":"private","reply_to":"p1","body":"Ready?"})
    );
    reply(&mut app, 0, req, json!({}));
    only(&commands(&mut rx[0]), "inbox.peek");
}

#[test]
fn attention_shortcut_roster_and_stale_room() {
    let (mut app, mut rx) = fleet_n(1);
    app.action("inbox", None);
    app.on_key(ch('a'));
    let (req, _) = only(&commands(&mut rx[0]), "inbox.peek");
    reply(&mut app, 0, req, snapshot(0));
    assert!(screen(&app).contains("No posts yet"));
    app.on_key(named(NamedKey::Tab));
    let out = screen(&app);
    assert!(out.contains("api / staging") && out.contains("Preparing tests"));
    app.on_key(named(NamedKey::Tab));
    typ(&mut app, "nhello");
    refresh(&mut app);
    let (req, _) = only(&commands(&mut rx[0]), "inbox.peek");
    let mut data = snapshot(0);
    data["room"] = json!("shared");
    reply(&mut app, 0, req, data);
    app.on_key(named(NamedKey::Enter));
    assert!(commands(&mut rx[0]).is_empty());
    assert!(screen(&app).contains("Inbox changed"));
    app.on_key(named(NamedKey::Escape));
    app.on_key(named(NamedKey::Escape));
    tick(&mut app);
    assert!(matches!(app.mode, Mode::Normal));
    assert!(commands(&mut rx[0]).is_empty());
}

#[test]
fn reopen_ignores_late_results_and_preserves_draft_on_error() {
    let (mut app, mut rx) = fleet_n(1);
    app.action("agent_inbox", None);
    let (old, _) = only(&commands(&mut rx[0]), "inbox.peek");
    app.on_key(named(NamedKey::Escape));
    app.action("agent_inbox", None);
    let (req, _) = only(&commands(&mut rx[0]), "inbox.peek");
    reply(&mut app, 0, req, snapshot(0));
    reply(&mut app, 0, old, snapshot(3));
    assert!(screen(&app).contains("No posts yet"));
    typ(&mut app, "nhello");
    app.on_key(named(NamedKey::Enter));
    let (req, p) = only(&commands(&mut rx[0]), "inbox.publish");
    assert_eq!(p, json!({"workspace":"W1","room":"private","body":"hello"}));
    reply_err(&mut app, 0, req, "rate_limited", Value::Null);
    let out = screen(&app);
    assert!(out.contains("hello") && out.contains("rate_limited"));
}

#[test]
fn refresh_follows_latest_until_scrolled_and_stops_when_closed() {
    let (mut app, mut rx) = fleet_n(1);
    let polling = |app: &crate::app::App| {
        app.deadlines(crate::time::Instant::now())
            .get("agent inbox")
            .is_some()
    };
    app.action("agent_inbox", None);
    for n in 30..=32 {
        assert!(!polling(&app));
        let (req, _) = only(&commands(&mut rx[0]), "inbox.peek");
        reply(&mut app, 0, req, snapshot(n));
        assert!(polling(&app));
        if n < 32 {
            assert!(screen(&app).contains(&format!("message {n}.")));
            if n == 31 {
                app.on_key(named(NamedKey::Home));
            }
            refresh(&mut app);
        }
    }
    assert!(screen(&app).contains("message 1."));
    app.on_key(named(NamedKey::End));
    assert!(screen(&app).contains("message 32."));
    app.on_key(named(NamedKey::Escape));
    assert!(!polling(&app));
}
