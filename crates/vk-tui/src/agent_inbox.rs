//! Workspace inbox for a person. Never use an agent's identity or advance its read cursor.
use crate::app::{App, Mode, Pending, Popup, RpcErr, vk_now_ms};
use crate::assist::{visible, wrap};
use crate::drafts::{Area, TextEditor};
use crate::screen::Grid;
use crate::time::{Duration, Instant};
use serde_json::{Value, json};
use vk_proto::input::{Key, KeyEvent, NamedKey};

const POLL: Duration = Duration::from_secs(4);
const LIMIT: usize = 2048;

#[derive(Debug, Clone)]
pub enum Request {
    Peek(u64),
    Publish(u64),
}

#[derive(Debug, Clone)]
struct Draft {
    room: String,
    parent: Option<String>,
    editor: TextEditor,
}

#[derive(Debug, Clone)]
pub struct View {
    id: u64,
    machine: usize,
    workspace: String,
    label: String,
    data: Value,
    next: Option<Instant>,
    sending: bool,
    roster: bool,
    // None follows the newest post. Otherwise anchor by ID and wrapped line across refreshes.
    selected: Option<(String, usize)>,
    draft: Option<Draft>,
    error: Option<String>,
    notice: Option<String>,
}

pub fn open(app: &mut App) {
    if !app.m().capabilities().host {
        return;
    }
    let Some(ws) = app.focused_ws() else {
        app.toast("Select a workspace first");
        return;
    };
    let v = View {
        id: app.next_ui_id(),
        machine: app.cur,
        workspace: ws.id,
        label: format!("{} · {}", app.m().label, ws.handle),
        data: Value::Null,
        next: Some(Instant::now()),
        sending: false,
        roster: false,
        selected: None,
        draft: None,
        error: None,
        notice: None,
    };
    app.mode = Mode::Popup(Popup::AgentInbox(Box::new(v)));
    tick(app);
}

pub fn deadlines(app: &App, d: &mut crate::deadline::Deadlines) {
    if let Mode::Popup(Popup::AgentInbox(v)) = &app.mode
        && let Some(at) = v.next
    {
        d.at("agent inbox", at)
    }
}

pub fn tick(app: &mut App) {
    let Mode::Popup(Popup::AgentInbox(v)) = &mut app.mode else {
        return;
    };
    if !v.next.is_some_and(|at| at <= Instant::now()) {
        return;
    }
    let mi = v.machine;
    if !app
        .machines
        .get(mi)
        .is_some_and(|m| m.connected() && m.capabilities().host)
    {
        app.mode = Mode::Normal;
        app.toast("Agent inbox unavailable");
        return;
    }
    v.next = None;
    let params = json!({"workspace":v.workspace});
    let id = v.id;
    app.command_on(
        mi,
        "inbox.peek",
        params,
        Pending::AgentInbox(Request::Peek(id)),
    );
}

pub fn disconnect(app: &mut App, mi: usize) {
    if let Mode::Popup(Popup::AgentInbox(v)) = &app.mode
        && v.machine == mi
    {
        let msg = if v.sending {
            "Disconnected. Check the inbox before sending again."
        } else {
            "Agent inbox disconnected"
        };
        app.mode = Mode::Normal;
        app.toast(msg)
    }
}

pub fn reply(app: &mut App, req: Request, res: Result<Value, RpcErr>) {
    let fresh_id = app.next_ui_id();
    let Mode::Popup(Popup::AgentInbox(v)) = &mut app.mode else {
        return;
    };
    match req {
        Request::Peek(id) if id == v.id => {
            v.next = Some(Instant::now() + POLL);
            match res {
                Ok(data) => {
                    if v.data["room"] != data["room"] {
                        v.selected = None;
                    }
                    v.data = data;
                    v.error = None;
                }
                Err(e) => {
                    v.data = Value::Null;
                    if e.kind == "method_not_found" || e.kind == "permission_denied" {
                        v.next = None;
                    }
                    v.error = Some(visible(&e.message));
                }
            }
        }
        Request::Publish(id) if id == v.id => {
            v.sending = false;
            match res {
                Ok(_) => {
                    v.draft = None;
                    v.selected = None;
                    v.notice = None;
                    // Ignore any pre-send snapshot still in flight.
                    v.id = fresh_id;
                    v.next = Some(Instant::now());
                    tick(app);
                }
                Err(e) => v.notice = Some(visible(&e.message)),
            }
        }
        _ => {}
    }
}

struct Line {
    id: String,
    offset: usize,
    heading: bool,
    text: String,
}
fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn items<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map_or(&[], Vec::as_slice)
}

impl View {
    fn lines(&self, width: u16) -> Vec<Line> {
        let mut lines = Vec::new();
        let now = vk_now_ms();
        let mut add = |id: &str, header: String, body: &str| {
            let mut offset = 0;
            for (heading, text) in [(true, header.as_str()), (false, body)] {
                for line in text.lines() {
                    for text in wrap(line, width.saturating_sub(4) as usize) {
                        lines.push(Line {
                            id: id.to_owned(),
                            offset,
                            heading,
                            text,
                        });
                        offset += 1;
                    }
                }
            }
        };
        if self.roster {
            for r in items(&self.data, "reservations") {
                let left = r["expires_at_ms"]
                    .as_i64()
                    .unwrap_or_default()
                    .saturating_sub(now);
                add(
                    field(r, "id"),
                    format!(
                        "Reserved · {} / {} · {} left",
                        field(r, "service"),
                        field(r, "environment"),
                        crate::inbox::fmt_age(left)
                    ),
                    &format!(
                        "{} · {} · {:.10}",
                        field(r, "owner"),
                        field(r, "workspace"),
                        field(r, "commit")
                    ),
                );
            }
            for a in items(&self.data, "agents") {
                let name = a["name"]
                    .as_str()
                    .map(|s| format!("@{s} · "))
                    .unwrap_or_default();
                add(
                    field(a, "run"),
                    format!(
                        "{name}{} {} · {} · {} {}",
                        field(a, "harness"),
                        field(a, "run"),
                        field(a, "state"),
                        field(a, "workspace"),
                        field(a, "branch")
                    ),
                    field(a, "status"),
                );
            }
        } else {
            let posts = items(&self.data, "posts");
            for p in posts {
                let age = crate::inbox::fmt_age(
                    now.saturating_sub(p["sent_at_ms"].as_i64().unwrap_or(now)),
                );
                let author = if p["author"] == "user" {
                    "User".to_owned()
                } else {
                    format!("{} {}", field(p, "harness"), field(p, "author"))
                };
                let parent = p["reply_to"]
                    .as_str()
                    .map(|id| {
                        posts.iter().find(|q| q["id"] == id).map_or_else(
                            || " ↳ earlier post".to_owned(),
                            |q| format!(" ↳ #{}", q["seq"]),
                        )
                    })
                    .unwrap_or_default();
                add(
                    field(p, "id"),
                    format!(
                        "#{}  {author} · {} · {age} ago{parent}",
                        p["seq"],
                        field(p, "workspace")
                    ),
                    field(p, "body"),
                );
            }
        }
        lines
    }

    fn index(&self, lines: &[Line]) -> usize {
        if let Some((id, offset)) = &self.selected {
            return lines
                .iter()
                .rposition(|l| l.id == *id && l.offset <= *offset)
                .unwrap_or(0);
        }
        if self.roster {
            0
        } else {
            lines.len().saturating_sub(1)
        }
    }

    pub fn scroll(&mut self, width: u16, by: isize) {
        if self.draft.is_some() {
            return;
        }
        let lines = self.lines(width);
        let i = self
            .index(&lines)
            .saturating_add_signed(by)
            .min(lines.len().saturating_sub(1));
        self.selected = lines
            .get(i)
            .filter(|_| self.roster || i + 1 < lines.len())
            .map(|l| (l.id.clone(), l.offset));
    }

    pub fn paste(&mut self, text: &str) {
        if !self.sending
            && let Some(d) = &mut self.draft
        {
            let text = text.replace(['\r', '\n', '\t'], " ");
            if d.editor.text().len() + text.len() > LIMIT {
                self.notice = Some("Paste exceeds 2048 bytes".into());
                return;
            }
            d.editor.insert_str(&text);
            self.notice = None;
        }
    }
}

pub fn key(app: &mut App, mut v: Box<View>, ev: KeyEvent) {
    if ev.kind == vk_proto::input::KeyKind::Release {
        app.mode = Mode::Popup(Popup::AgentInbox(v));
        return;
    }
    let area = app.pane_area();
    let page = area.h.saturating_sub(4).max(1) as isize;
    if v.sending {
        if ev.key == Key::Named(NamedKey::Escape) {
            app.toast("Still sending. Check the inbox before sending again.");
            return;
        }
        app.mode = Mode::Popup(Popup::AgentInbox(v));
        return;
    }
    if let Some(d) = &mut v.draft {
        v.notice = None;
        match ev.key {
            Key::Named(NamedKey::Escape) => v.draft = None,
            Key::Named(NamedKey::Enter) => {
                let body = d.editor.text();
                if body.trim().is_empty() {
                    v.notice = Some("Write a message first".into())
                } else if v.data["room"] != d.room {
                    v.notice = Some("Inbox changed. Cancel this draft with Esc.".into())
                } else {
                    let mut params = json!({"workspace":v.workspace,"room":d.room,"body":body});
                    if let Some(id) = &d.parent {
                        params["reply_to"] = json!(id)
                    }
                    v.sending = true;
                    app.command_on(
                        v.machine,
                        "inbox.publish",
                        params,
                        Pending::AgentInbox(Request::Publish(v.id)),
                    );
                }
            }
            Key::Char(c)
                if !ev.mods.ctrl()
                    && !ev.mods.alt()
                    && d.editor.text().len() + c.len_utf8() > LIMIT =>
            {
                v.notice = Some("Maximum 2048 bytes".into())
            }
            _ => {
                d.editor.key(&ev);
            }
        }
    } else {
        match ev.key {
            Key::Named(NamedKey::Escape) | Key::Char('q') => {
                app.mode = Mode::Normal;
                return;
            }
            Key::Named(NamedKey::Tab) => {
                v.roster = !v.roster;
                v.selected = None;
            }
            Key::Named(NamedKey::Up) | Key::Char('k') => v.scroll(area.w, -1),
            Key::Named(NamedKey::Down) | Key::Char('j') => v.scroll(area.w, 1),
            Key::Named(NamedKey::PageUp) => v.scroll(area.w, -page),
            Key::Named(NamedKey::PageDown) => v.scroll(area.w, page),
            Key::Named(NamedKey::Home) | Key::Char('g') => v.scroll(area.w, isize::MIN),
            Key::Named(NamedKey::End) | Key::Char('G') => v.scroll(area.w, isize::MAX),
            Key::Char('n' | 'r') | Key::Named(NamedKey::Enter)
                if !v.roster && v.data["room"].is_string() =>
            {
                let parent = if ev.key == Key::Char('n') {
                    None
                } else {
                    let lines = v.lines(area.w);
                    lines.get(v.index(&lines)).map(|l| {
                        v.selected = Some((l.id.clone(), l.offset));
                        l.id.clone()
                    })
                };
                if parent.is_some() || ev.key == Key::Char('n') {
                    v.draft = Some(Draft {
                        room: field(&v.data, "room").into(),
                        parent,
                        editor: TextEditor::new("", false),
                    });
                }
            }
            _ => {}
        }
    }
    app.mode = Mode::Popup(Popup::AgentInbox(v));
}

impl View {
    pub fn draw(&self, app: &App, g: &mut Grid) {
        let t = app.theme;
        let room = self.data["channel"].as_str().unwrap_or("local");
        let title = format!(
            "Agent inbox · {} · {} · {} posts · {} agents · {} reservations",
            self.label,
            room,
            items(&self.data, "posts").len(),
            items(&self.data, "agents").len(),
            items(&self.data, "reservations").len()
        );
        let mut a = Area::open(app, g, &visible(&title));
        let lines = self.lines(a.r.w);
        let selected = self.index(&lines);
        let editor_rows = if self.draft.is_some() { 2 } else { 0 };
        let height = a.left().saturating_sub(editor_rows) as usize;
        if lines.is_empty() && height > 0 {
            let empty = if self.data.is_null() {
                "Loading inbox…"
            } else if self.roster {
                "No active agents or reservations"
            } else {
                "No posts yet. Press n to write the first one."
            };
            a.line(self.error.as_deref().unwrap_or(empty), t.dim());
        }
        let start = selected
            .saturating_sub(height / 2)
            .min(lines.len().saturating_sub(height));
        for (i, line) in lines.iter().enumerate().skip(start).take(height) {
            let mark = if i == selected { "› " } else { "  " };
            let style = if i == selected {
                t.sel(t.accent)
            } else if line.heading {
                t.bold(t.accent)
            } else {
                t.text()
            };
            a.line(&format!("{mark}{}", line.text), style);
        }
        let help = if let Some(d) = &self.draft {
            let prompt = match &d.parent {
                None => "New post".to_owned(),
                Some(id) => items(&self.data, "posts")
                    .iter()
                    .find(|p| p["id"] == *id)
                    .map_or_else(
                        || "Reply target expired".into(),
                        |p| format!("Reply to #{}", p["seq"]),
                    ),
            };
            a.y = a.bottom().saturating_sub(2).max(a.y);
            a.line(
                &format!("{prompt} as User · {} / 2048 bytes", d.editor.text().len()),
                t.dim(),
            );
            let rect = a.rest();
            d.editor.draw(a.g, rect, t.text(), t.rev());
            if self.sending {
                "Sending… · Esc close"
            } else if self.data["room"] != d.room {
                "Inbox changed · Esc cancel"
            } else {
                "Enter send · Esc cancel"
            }
        } else if self.roster {
            "Tab posts · ↑↓ scroll · Esc close"
        } else {
            "n new · r reply · Tab agents & locks · ↑↓ scroll · End latest · Esc close"
        };
        a.footer(self.notice.as_deref().unwrap_or(help), t.dim());
    }
}

#[cfg(test)]
#[path = "agent_inbox_tests.rs"]
mod tests;
