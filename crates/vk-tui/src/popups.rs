//! User-invoked popups (08 §6, §8): never opened spontaneously over the focused pane.

use crate::app::{App, Mode, Pending, Popup, PromptKind};
use crate::draw::{harness_icon, run_state};
use crate::screen::{Grid, Rect as SRect};
use serde_json::json;
use vk_proto::input::{Key, KeyEvent, NamedKey};
use vk_proto::model::*;
use vk_proto::render::{CursorShape, Style};

pub(crate) struct BoxDraw<'a> {
    g: &'a mut Grid,
    r: SRect,
    y: u16,
}

impl BoxDraw<'_> {
    pub(crate) fn width(&self) -> u16 {
        self.r.w
    }
    /// Write at column `dx` of the current row without advancing; `next` moves on.
    pub(crate) fn put(&mut self, dx: u16, s: &str, st: Style) {
        if self.y + 1 >= self.r.y + self.r.h {
            return;
        }
        let max = self.r.w.saturating_sub(4).saturating_sub(dx);
        if max > 0 {
            self.g.put_str(self.r.x + 2 + dx, self.y, s, st, max);
        }
    }
    pub(crate) fn next(&mut self) {
        self.y += 1;
    }
    pub(crate) fn line(&mut self, s: &str, st: Style) {
        if self.y + 1 >= self.r.y + self.r.h {
            return;
        }
        self.g
            .put_str(self.r.x + 2, self.y, s, st, self.r.w.saturating_sub(4));
        self.y += 1;
    }
}

pub(crate) fn frame<'a>(app: &App, g: &'a mut Grid, w: u16, h: u16, title: &str) -> BoxDraw<'a> {
    let area = app.pane_area();
    let w = w.min(area.w.saturating_sub(2)).max(20);
    let h = h.min(area.h.saturating_sub(1)).max(5);
    let x = area.x + (area.w.saturating_sub(w)) / 2;
    let y = area.y + (area.h.saturating_sub(h)) / 3;
    frame_at(app, g, SRect { x, y, w, h }, title)
}

/// A bordered, titled box at `r` (the caller keeps it inside the pane area).
pub(crate) fn frame_at<'a>(app: &App, g: &'a mut Grid, r: SRect, title: &str) -> BoxDraw<'a> {
    let SRect { x, y, w, h } = r;
    let t = app.theme;
    let st = t.text();
    g.fill(SRect { x, y, w, h }, st);
    let b = t.border(true);
    for i in x..x + w {
        g.put_str(i, y, "─", b, 1);
        g.put_str(i, y + h - 1, "─", b, 1);
    }
    for j in y..y + h {
        g.put_str(x, j, "│", b, 1);
        g.put_str(x + w - 1, j, "│", b, 1);
    }
    g.put_str(x, y, "┌", b, 1);
    g.put_str(x + w - 1, y, "┐", b, 1);
    g.put_str(x, y + h - 1, "└", b, 1);
    g.put_str(x + w - 1, y + h - 1, "┘", b, 1);
    g.put_str(
        x + 2,
        y,
        &format!(" {title} "),
        t.bold(t.accent),
        w.saturating_sub(4),
    );
    BoxDraw {
        g,
        r: SRect { x, y, w, h },
        y: y + 1,
    }
}

/// Open interactions on agents the user isn't looking at, oldest first (08 §6.6).
pub fn inbox(app: &App) -> Vec<(usize, Interaction)> {
    let focused = app.focused_pane();
    let mut v: Vec<(usize, Interaction)> = Vec::new();
    for (mi, m) in app.machines.iter().enumerate() {
        for i in &m.model.interactions {
            if i.status == InteractionStatus::Open
                && !(mi == app.cur && Some(&i.pane) == focused.as_ref())
            {
                v.push((mi, i.clone()));
            }
        }
    }
    v.sort_by_key(|(_, i)| i.opened_at_ms);
    v
}

fn find_interaction(app: &App, id: &str) -> Option<(usize, Interaction)> {
    app.machines.iter().enumerate().find_map(|(mi, m)| {
        m.model
            .interactions
            .iter()
            .find(|i| i.id == id)
            .map(|i| (mi, i.clone()))
    })
}

pub fn key(app: &mut App, ev: KeyEvent, p: Popup) {
    let esc = matches!(ev.key, Key::Named(NamedKey::Escape));
    match p {
        Popup::Message { .. } => {}
        Popup::Confirm { action, message } => match ev.key {
            Key::Char('y' | 'Y') | Key::Named(NamedKey::Enter) => app.confirm(*action),
            Key::Char('n' | 'N') | Key::Named(NamedKey::Escape) => {}
            _ => app.mode = Mode::Popup(Popup::Confirm { action, message }),
        },
        // Opened deliberately via `review_clipboard`; only explicit keys act, others are ignored.
        Popup::ClipboardAsk {
            machine,
            data,
            primary,
        } => match ev.key {
            Key::Char('y' | 'Y') => {
                app.machines[machine].clipboard_allowed = Some(true);
                app.set_clipboard(&data, primary);
            }
            Key::Char('o' | 'O') => app.set_clipboard(&data, primary),
            Key::Char('n' | 'N') => {
                app.machines[machine].clipboard_allowed = Some(false);
                app.toast(format!(
                    "clipboard writes from {} denied",
                    app.machines[machine].label
                ));
            }
            // Dismiss without a decision; the machine can ask again.
            Key::Named(NamedKey::Escape) => {}
            _ => {
                app.mode = Mode::Popup(Popup::ClipboardAsk {
                    machine,
                    data,
                    primary,
                })
            }
        },
        p @ Popup::PasteAsk { .. } => crate::upload::ask_key(app, ev, p),
        Popup::BrowserDrop(a) => crate::browser_io::drop_key(app, ev, a),
        p @ (Popup::GroupPick { .. } | Popup::Search(_) | Popup::LayoutPick { .. }) => {
            crate::parity::popup_key(app, ev, p)
        }
        Popup::Goto { filter, sel } => crate::nav::goto_key(app, ev, filter, sel),
        Popup::MovePane(p) => crate::pane_controls::key(app, ev, p),
        Popup::MentionPicker(p) => crate::mention::key(app, ev, p),
        Popup::Palette { filter, sel } => crate::nav::palette_key(app, ev, filter, sel),
        Popup::Hints(h) => crate::nav::hints_key(app, ev, h),
        Popup::PluginLink(c) => crate::plugins::link_key(app, ev, c),
        Popup::ClipboardRead(r) => crate::osc::read_key(app, ev, r),
        Popup::AgentInbox(v) => crate::agent_inbox::key(app, v, ev),
        Popup::Inbox => crate::inbox::key(app, ev),
        Popup::Track => crate::tasks::track_key(app, ev),
        Popup::Task => crate::tasks::task_key(app, ev),
        Popup::PendingOps { sel, confirm } => crate::app::pending_ops_key(app, ev, sel, confirm),
        Popup::Previews => crate::preview_manager::key(app, ev),
        Popup::Gallery => crate::gallery::key(app, ev),
        Popup::ImageViewer => crate::viewer::key(app, ev),
        Popup::Desk => crate::desk::key(app, ev),
        Popup::Drafts => crate::drafts::key(app, ev),
        Popup::Assist => crate::assist::key(app, ev),
        Popup::Scrollback => crate::scrollback::key(app, ev),
        p @ (Popup::Onboarding | Popup::Batch | Popup::Fleet | Popup::TrustRepo) => {
            crate::ux::popup_key(app, ev, p)
        }
        Popup::Elevate => crate::elevate::key(app, ev),
        Popup::Collision => crate::collision::key(app, ev),
        Popup::Agents { filter, sel } => crate::agent_list::key(app, ev, filter, sel),
        Popup::Path(p) => crate::path_picker::popup_key(app, ev, p),
        Popup::HandoffAccept => crate::handoff::accept_key(app, ev),
        Popup::Handoffs => crate::connections::key(app, ev, crate::connections::Tab::Handoffs),
        Popup::HandoffSend => crate::handoff::send_key(app, ev),
        Popup::HeldNotes => crate::held_notes::key(app, ev),
        Popup::Sharing => crate::connections::key(app, ev, crate::connections::Tab::Hosts),
        Popup::Devices => crate::connections::key(app, ev, crate::connections::Tab::Devices),
        Popup::People => crate::connections::key(app, ev, crate::connections::Tab::People),
        Popup::CloudSend => crate::cloud::key(app, ev),
        Popup::Sandboxes => crate::sandboxes::key(app, ev),
        Popup::Updates => crate::updates::key(app, &ev),
        Popup::Peek { pane } => match ev.key {
            _ if esc => {}
            Key::Named(NamedKey::Enter) => {
                let mi = app.cur;
                app.focus_pane(mi, &pane);
            }
            // Track this work, or open the tracked task's details.
            Key::Char('t') => {
                let mi = app.cur;
                let run = app.machines[mi]
                    .model
                    .runs
                    .iter()
                    .find(|r| r.pane == pane)
                    .cloned();
                match run
                    .as_ref()
                    .and_then(|r| crate::tasks::task_for_run(app, mi, r))
                {
                    Some(t) => {
                        app.return_to.push(Popup::Peek { pane: pane.clone() });
                        crate::tasks::open_task(app, mi, &t);
                    }
                    None if run.is_some() => {
                        app.return_to.push(Popup::Peek { pane: pane.clone() });
                        crate::tasks::open_track(app, mi, &pane);
                    }
                    None => app.mode = Mode::Popup(Popup::Peek { pane }),
                }
            }
            Key::Char('a') => {
                let int = app
                    .m()
                    .model
                    .interactions
                    .iter()
                    .find(|i| i.pane == pane && i.status == InteractionStatus::Open)
                    .map(|i| i.id.clone());
                match int {
                    Some(i) => {
                        let mi = app.cur;
                        crate::popup_pane::open_card(app, mi, &i);
                    }
                    None => app.mode = Mode::Popup(Popup::Peek { pane }),
                }
            }
            // Watch the agent's browser session (06 B7).
            Key::Char('w') => {
                let mi = app.cur;
                app.return_to.clear();
                crate::nav::watch_session(app, mi, json!({"agent_pane": pane}));
            }
            Key::Char('r') | Key::Char('i') => {
                app.mode = Mode::Prompt(crate::app::Prompt {
                    kind: PromptKind::AgentReply { pane },
                    label: "reply (enter send · ctrl+d save as draft)".into(),
                    input: String::new(),
                });
            }
            // Drafts for this agent's workspace, its screenshots, a suggested title (08 §6.7,
            // 06 B8, 14).
            Key::Char('d') => crate::drafts::open_from_peek(app, &pane),
            Key::Char('p') => crate::gallery::open_from_peek(app, &pane),
            Key::Char('s') => {
                let mi = app.cur;
                crate::assist::suggest_title(
                    app,
                    mi,
                    &pane,
                    crate::assist::Origin::Peek(pane.clone()),
                );
            }
            _ => app.mode = Mode::Popup(Popup::Peek { pane }),
        },
        Popup::Card {
            interaction,
            mut sel,
        } => {
            let Some((mi, it)) = find_interaction(app, &interaction) else {
                return;
            };
            let open = it.status == InteractionStatus::Open && it.answerable;
            // `x` twice dismisses; any other key cancels the confirmation.
            let ikey = crate::inbox::ItemKey {
                machine: mi,
                kind: "interaction".into(),
                id: it.id.clone(),
            };
            let confirmed =
                app.inbox.confirm.take() == Some(crate::inbox::Confirm::Item(ikey.clone()));
            match (it.kind, ev.key) {
                (_, Key::Named(NamedKey::Escape)) => {}
                (_, Key::Char('x')) => {
                    if it.status != InteractionStatus::Open {
                        app.toast("this question is already closed");
                    } else if !app.machines[mi].capabilities().host {
                        app.toast("Dismiss is unavailable in a shared terminal");
                    } else if !confirmed {
                        app.inbox.confirm = Some(crate::inbox::Confirm::Item(ikey));
                        app.mode = Mode::Popup(Popup::Card { interaction, sel });
                    } else {
                        crate::inbox::dismiss_interaction(app, mi, &it.id);
                    }
                }
                (_, Key::Char('o')) => {
                    app.focus_pane(mi, &it.pane);
                }
                (InteractionKind::Approval | InteractionKind::PlanReview, Key::Char('y'))
                    if open =>
                {
                    app.answer(mi, &it.id, json!({"decision": "allow"}))
                }
                (InteractionKind::Approval, Key::Char('s')) if open => app.answer(
                    mi,
                    &it.id,
                    json!({"decision": "allow_always", "scope": "session"}),
                ),
                (InteractionKind::Approval | InteractionKind::PlanReview, Key::Char('n'))
                    if open =>
                {
                    app.answer(mi, &it.id, json!({"decision": "deny"}))
                }
                (InteractionKind::Approval | InteractionKind::PlanReview, Key::Char('e'))
                    if open =>
                {
                    app.mode = Mode::Prompt(crate::app::Prompt {
                        kind: PromptKind::CardText {
                            interaction: it.id.clone(),
                        },
                        label: "deny with message".into(),
                        input: String::new(),
                    });
                }
                // Several questions: pick per question, move between them, send when complete.
                (
                    InteractionKind::Question,
                    Key::Named(NamedKey::Tab | NamedKey::Left | NamedKey::Right),
                ) if multi_question(&it) => {
                    let back = matches!(ev.key, Key::Named(NamedKey::Left))
                        || (matches!(ev.key, Key::Named(NamedKey::Tab)) && ev.mods.shift());
                    sel = draft_move(app, &it, if back { -1 } else { 1 });
                    app.mode = Mode::Popup(Popup::Card { interaction, sel });
                }
                (InteractionKind::Question, Key::Named(NamedKey::Enter) | Key::Char(' '))
                    if open && multi_question(&it) =>
                {
                    match draft_pick(app, &it, sel) {
                        Some(a) => app.answer(mi, &it.id, a),
                        None => {
                            sel = draft_move(app, &it, 0);
                            app.mode = Mode::Popup(Popup::Card { interaction, sel });
                        }
                    }
                }
                (InteractionKind::Question, Key::Char(c))
                    if open && multi_question(&it) && c.is_ascii_digit() =>
                {
                    let idx = c.to_digit(10).unwrap_or(1).saturating_sub(1) as usize;
                    match draft_pick(app, &it, idx) {
                        Some(a) => app.answer(mi, &it.id, a),
                        None => {
                            sel = draft_move(app, &it, 0);
                            app.mode = Mode::Popup(Popup::Card { interaction, sel });
                        }
                    }
                }
                (
                    InteractionKind::Question | InteractionKind::Picker,
                    Key::Char('j') | Key::Named(NamedKey::Down),
                ) => {
                    let cur = if multi_question(&it) {
                        draft(app, &it).cur
                    } else {
                        0
                    };
                    let n = it.questions.get(cur).map(|q| q.options.len()).unwrap_or(0);
                    sel = (sel + 1).min(n.saturating_sub(1));
                    app.mode = Mode::Popup(Popup::Card { interaction, sel });
                }
                (
                    InteractionKind::Question | InteractionKind::Picker,
                    Key::Char('k') | Key::Named(NamedKey::Up),
                ) => {
                    sel = sel.saturating_sub(1);
                    app.mode = Mode::Popup(Popup::Card { interaction, sel });
                }
                (
                    InteractionKind::Question | InteractionKind::Picker,
                    Key::Named(NamedKey::Enter) | Key::Char(' '),
                ) if open => {
                    if let Some(a) = choice_answer(&it, sel) {
                        app.answer(mi, &it.id, a);
                    }
                }
                (InteractionKind::Question | InteractionKind::Picker, Key::Char(c))
                    if open && c.is_ascii_digit() =>
                {
                    let idx = c.to_digit(10).unwrap_or(1).saturating_sub(1) as usize;
                    if let Some(a) = choice_answer(&it, idx) {
                        app.answer(mi, &it.id, a);
                    }
                }
                (InteractionKind::Picker, Key::Char('c')) if open => {
                    app.answer(mi, &it.id, json!({"decision": "cancel"}))
                }
                // The batch view of equivalent approvals (08 §8).
                (_, Key::Char('A')) => crate::batch::open(app, Some((mi, it.id.clone()))),
                (_, Key::Char(']')) => {
                    let items = inbox(app);
                    let pos = items.iter().position(|(_, x)| x.id == it.id).unwrap_or(0);
                    if let Some((m2, n)) = items.get((pos + 1) % items.len().max(1)) {
                        app.cur = *m2;
                        app.mode = Mode::Popup(Popup::Card {
                            interaction: n.id.clone(),
                            sel: 0,
                        });
                    }
                }
                _ => app.mode = Mode::Popup(Popup::Card { interaction, sel }),
            }
        }
    }
    let _ = Pending::Ignore;
}

pub fn draw(app: &App, g: &mut Grid) -> Option<(u16, u16, CursorShape)> {
    let t = app.theme;
    match &app.mode {
        Mode::Prompt(p) => {
            let area = app.pane_area();
            let y = area.y + area.h.saturating_sub(1);
            g.fill(
                SRect {
                    x: area.x,
                    y,
                    w: area.w,
                    h: 1,
                },
                t.text(),
            );
            let s = format!(" {}: {}", p.label, p.input);
            let used = g.put_str(area.x, y, &s, t.bold(t.fg), area.w);
            return Some((
                area.x + used.min(area.w.saturating_sub(1)),
                y,
                CursorShape::Bar,
            ));
        }
        Mode::Popup(p) => match p {
            Popup::Message { title, body } => {
                let mut b = frame(app, g, 70, 12, title);
                for l in body.lines() {
                    b.line(l, t.text());
                }
            }
            Popup::Confirm { message, .. } => {
                let mut b = frame(app, g, 56, 5, "confirm");
                b.line(message, t.text());
                b.line("[y] yes   [n] no", t.dim());
            }
            Popup::PasteAsk {
                machine,
                pane,
                items,
                sel,
                ..
            } => {
                let h = (items.len().min(6) + 6) as u16;
                let mut b = frame(app, g, 72, h, "paste local files");
                let total: u64 = items.iter().map(|i| i.size).sum();
                b.line(
                    &format!(
                        "Upload {} file(s) ({}) to {} for pane {}?",
                        items.len(),
                        crate::upload::human(total),
                        app.machines[*machine].label,
                        pane
                    ),
                    t.text(),
                );
                for it in items.iter().take(6) {
                    b.line(
                        &format!("  {}  {}", it.name, crate::upload::human(it.size)),
                        t.dim(),
                    );
                }
                if items.len() > 6 {
                    b.line(&format!("  … and {} more", items.len() - 6), t.dim());
                }
                let btn = |i: usize, s: &str| {
                    if i == *sel {
                        format!("[> {s} <]")
                    } else {
                        format!("[ {s} ]")
                    }
                };
                b.line(
                    &format!(
                        "{} {} {}",
                        btn(0, "u upload+paste paths"),
                        btn(1, "o paste original"),
                        btn(2, "esc cancel")
                    ),
                    t.text(),
                );
                b.line(
                    "tab/arrows select, enter confirm; other keys are ignored",
                    t.dim(),
                );
            }
            Popup::ClipboardAsk { machine, data, .. } => {
                let mut b = frame(app, g, 66, 7, "clipboard");
                b.line(
                    &format!(
                        "{} wants to set your clipboard ({} bytes).",
                        app.machines[*machine].label,
                        data.len()
                    ),
                    t.text(),
                );
                b.line("[y] allow for this machine   [o] allow once", t.dim());
                b.line("[n] deny for this machine   [esc] dismiss", t.dim());
                if app.clip.dropped > 0 {
                    b.line(
                        &format!("{} further write(s) dropped (size/rate)", app.clip.dropped),
                        t.dim(),
                    );
                }
            }
            Popup::Goto { filter, sel } => {
                let (x, y) = crate::nav::draw_goto(app, g, filter, *sel);
                return Some((x, y, CursorShape::Bar));
            }
            Popup::MovePane(p) => {
                crate::pane_controls::draw(app, g, p);
            }
            Popup::MentionPicker(p) => {
                let (x, y) = crate::mention::draw(app, g, p);
                return Some((x, y, CursorShape::Bar));
            }
            Popup::Palette { filter, sel } => {
                let (x, y) = crate::nav::draw_palette(app, g, filter, *sel);
                return Some((x, y, CursorShape::Bar));
            }
            Popup::Hints(h) => crate::nav::draw_hints(app, g, h),
            Popup::PluginLink(c) => crate::plugins::draw_link(app, g, c),
            Popup::ClipboardRead(r) => crate::osc::draw_read(app, g, r),
            p @ (Popup::GroupPick { .. } | Popup::Search(_) | Popup::LayoutPick { .. }) => {
                return crate::parity::popup_draw(app, g, p);
            }
            Popup::AgentInbox(v) => v.draw(app, g),
            Popup::Inbox => crate::inbox::draw(app, g),
            Popup::Task => crate::tasks::draw_task(app, g),
            Popup::Track => crate::tasks::draw_track(app, g),
            Popup::PendingOps { sel, confirm } => {
                crate::app::draw_pending_ops(app, g, *sel, *confirm)
            }
            Popup::Previews => crate::preview_manager::draw(app, g),
            Popup::Gallery => crate::gallery::draw(app, g),
            Popup::ImageViewer => crate::viewer::draw(app, g),
            Popup::Desk => crate::desk::draw(app, g),
            Popup::Drafts => crate::drafts::draw(app, g),
            Popup::Assist => crate::assist::draw(app, g),
            Popup::Scrollback => crate::scrollback::draw(app, g),
            p @ (Popup::Onboarding | Popup::Batch | Popup::Fleet | Popup::TrustRepo) => {
                crate::ux::popup_draw(app, g, p)
            }
            Popup::Elevate => crate::elevate::draw(app, g),
            Popup::Collision => crate::collision::draw(app, g),
            Popup::Agents { filter, sel } => {
                let (x, y) = crate::agent_list::draw(app, g, filter, *sel);
                return Some((x, y, CursorShape::Bar));
            }
            Popup::Path(p) => {
                let (x, y) = crate::path_picker::popup_draw(app, g, p);
                return Some((x, y, CursorShape::Bar));
            }
            Popup::HandoffAccept => {
                let (x, y) = crate::handoff::draw_accept(app, g)?;
                return Some((x, y, CursorShape::Bar));
            }
            Popup::Handoffs => crate::handoff::draw_list(app, g),
            Popup::HeldNotes => crate::held_notes::draw(app, g),
            Popup::HandoffSend => {
                let (x, y) = crate::handoff::draw_send(app, g)?;
                return Some((x, y, CursorShape::Bar));
            }
            Popup::Sharing => {
                let (x, y) = crate::sharing::draw(app, g)?;
                return Some((x, y, CursorShape::Bar));
            }
            Popup::Devices => crate::devices::draw(app, g),
            Popup::People => {
                let (x, y) = crate::people::draw(app, g)?;
                return Some((x, y, CursorShape::Bar));
            }
            Popup::CloudSend => {
                let (x, y) = crate::cloud::draw(app, g)?;
                return Some((x, y, CursorShape::Bar));
            }
            Popup::Sandboxes => {
                let (x, y) = crate::sandboxes::draw(app, g)?;
                return Some((x, y, CursorShape::Bar));
            }
            Popup::Updates => crate::updates::draw(app, g),
            Popup::BrowserDrop(a) => crate::browser_io::draw_drop(app, g, a),
            Popup::Peek { pane } => {
                let m = app.m();
                let run = m.model.runs.iter().find(|r| &r.pane == pane);
                let title = match run {
                    Some(r) => format!(
                        "{} {} · {}",
                        harness_icon(&r.harness),
                        r.label(),
                        r.execution.value.as_str()
                    ),
                    None => "peek".into(),
                };
                let mut b = frame(app, g, 90, 26, &title);
                if let Some(r) = run {
                    let (glyph, label, color, inferred) = run_state(app, m, r);
                    b.line(
                        &format!(
                            "{glyph} {label}{}",
                            if inferred {
                                "  (inferred from screen)"
                            } else {
                                ""
                            }
                        ),
                        t.s(color),
                    );
                    if let Some(msg) = &r.last_message {
                        for l in msg.lines().take(8) {
                            b.line(l, t.text());
                        }
                    }
                    if let Some(tool) = &r.last_tool {
                        b.line(&format!("last tool: {tool}"), t.dim());
                    }
                    for bg in r.bg_tasks.iter().take(6) {
                        b.line(
                            &format!(
                                "⧗ {} · {} · {}",
                                bg.kind,
                                crate::draw::truncate(&bg.label, 60),
                                crate::draw::bg_age(bg.since_ms)
                            ),
                            t.dim(),
                        );
                    }
                    if let Some(v) = crate::plugins::agent_view(app, app.cur, &r.id) {
                        let c = match v.tone.as_str() {
                            "ok" => t.green,
                            "warn" => t.yellow,
                            "error" => t.red,
                            _ => t.accent,
                        };
                        b.line(&format!("▸ {} ({})", v.text, v.plugin), t.s(c));
                        if let Some(d) = &v.detail {
                            for l in d.lines().take(6) {
                                b.line(l, t.dim());
                            }
                        }
                    }
                }
                if let Some(buf) = m.panes.get(pane) {
                    b.line("─── screen ───", t.dim());
                    let lines: Vec<String> = buf
                        .lines
                        .iter()
                        .map(|l| l.text().trim_end().to_string())
                        .collect();
                    let last = lines
                        .iter()
                        .rposition(|l| !l.is_empty())
                        .map(|i| i + 1)
                        .unwrap_or(0);
                    for l in &lines[last.saturating_sub(14)..last] {
                        b.line(l, t.text());
                    }
                }
                let tracked = run.and_then(|r| crate::tasks::task_for_run(app, app.cur, r));
                let browsing = crate::nav::session_of_pane(app, app.cur, pane);
                if let Some(s) = browsing {
                    b.line(
                        &format!(
                            "◉ browsing {} · {}{}  [w] watch",
                            s.handle,
                            s.url
                                .trim_start_matches("http://")
                                .trim_start_matches("https://"),
                            if s.human_control {
                                " · taken over"
                            } else {
                                ""
                            }
                        ),
                        t.s(t.accent),
                    );
                }
                if let Some(n) = crate::gallery::badge(app, app.cur, pane) {
                    b.line(
                        &format!("📷 {n} new screenshot(s)  [p] screenshots"),
                        t.s(t.accent),
                    );
                }
                b.line(
                    if tracked.is_some() {
                        "[enter] focus  [a] answer  [r] reply  [t] task details  [w] watch browser  [esc] close"
                    } else {
                        "[enter] focus  [a] answer  [r] reply  [t] track this work  [w] watch browser  [esc] close"
                    },
                    t.dim(),
                );
                b.line(
                    "[d] drafts  [p] screenshots  [s] suggest title (assistant)",
                    t.dim(),
                );
            }
            Popup::Card { interaction, sel } => {
                let (mi, it) = find_interaction(app, interaction)?;
                let m = &app.machines[mi];
                let run = m.model.runs.iter().find(|r| r.id == it.run);
                let ws = m
                    .model
                    .panes
                    .iter()
                    .find(|p| p.id == it.pane)
                    .and_then(|p| m.model.workspaces.iter().find(|w| w.id == p.workspace))
                    .map(|w| w.display_name().to_string())
                    .unwrap_or_default();
                let who = run.map(|r| r.label().to_string()).unwrap_or_default();
                let kind = match it.kind {
                    InteractionKind::Approval => "needs approval",
                    InteractionKind::Question => "question",
                    InteractionKind::PlanReview => "plan review",
                    InteractionKind::Notice => "notice",
                    InteractionKind::Picker => "picker",
                };
                let mut b = frame(
                    app,
                    g,
                    80,
                    22,
                    &format!("{who} · {ws} · {kind} · {}", it.handle),
                );
                let mut lines = Vec::new();
                card_lines(app, mi, &it, *sel, &mut lines);
                for (s, st) in lines {
                    b.line(&s, st);
                }
                let keys = if !it.answerable {
                    "this dialog can only be answered in the pane · [o] open pane  [esc] later"
                        .to_string()
                } else {
                    match it.kind {
                        InteractionKind::Approval => "[y] allow once  [s] allow for session  [n] deny  [e] deny with message  [A] batch  [x] dismiss  [o] open  [esc] later".into(),
                        InteractionKind::PlanReview => "[y] approve  [e] request changes  [n] reject  [x] dismiss  [o] open  [esc] later".into(),
                        InteractionKind::Question if multi_question(&it) => "[j/k] choose  [enter/1-9] pick  [tab/←/→] question  [x] dismiss  [o] open  [esc] later".into(),
                        InteractionKind::Question => "[j/k] choose  [enter] answer  [1-9] pick  [x] dismiss  [o] open  [esc] later".into(),
                        InteractionKind::Notice => "[o] open  [esc] close".into(),
                        InteractionKind::Picker if it.questions.iter().all(|q| q.options.is_empty()) => "[c] cancel the dialog  [o] open  [esc] later".into(),
                        InteractionKind::Picker if it.questions.first().is_some_and(|q| q.multi) => "[j/k] choose  [enter] toggle and confirm  [c] cancel  [o] open  [esc] later".into(),
                        InteractionKind::Picker => "[j/k] choose  [enter] pick  [c] cancel  [o] open  [esc] later".into(),
                    }
                };
                b.line("", t.text());
                let confirming = app.inbox.confirm
                    == Some(crate::inbox::Confirm::Item(crate::inbox::ItemKey {
                        machine: mi,
                        kind: "interaction".into(),
                        id: it.id.clone(),
                    }));
                if confirming {
                    b.line(
                        "The agent may still be waiting in the pane. Press x again to dismiss.",
                        t.s(t.yellow),
                    );
                }
                b.line(&keys, t.dim());
            }
        },
        Mode::Prefix(p) if p.menu => crate::menu::draw(app, g),
        Mode::Resize => crate::menu::draw_resize(app, g),
        _ => {}
    }
    None
}

/// The `interaction.answer` params for picking row `idx`: one option, or for a multi-select
/// picker the full desired checked set (the current set with that row toggled).
pub fn choice_answer(it: &Interaction, idx: usize) -> Option<serde_json::Value> {
    let q = it.questions.first()?;
    let o = q.options.get(idx)?;
    let ids: Vec<String> = if it.kind == InteractionKind::Picker && q.multi {
        q.options
            .iter()
            .filter(|x| x.selected != (x.id == o.id))
            .map(|x| x.id.clone())
            .collect()
    } else {
        vec![o.id.clone()]
    };
    let mut a = json!({"choices": {q.id.clone(): ids}});
    if let Some(p) = &it.picker {
        a["expected_signature"] = json!(p.signature);
    }
    Some(a)
}

/// The body of an interaction card (shared by the card popup and the inbox detail).
pub fn card_lines(
    app: &App,
    _mi: usize,
    it: &Interaction,
    sel: usize,
    out: &mut Vec<(String, Style)>,
) {
    let t = app.theme;
    let mut b = Lines(out);
    if let Some(a) = &it.action {
        let risk = match a.risk {
            Risk::High => ("high", t.red),
            Risk::Medium => ("medium", t.yellow),
            Risk::Low => ("low", t.green),
            Risk::Unknown => ("unknown", t.muted),
        };
        b.line(&format!("{}   risk: {}", a.tool, risk.0), t.bold(risk.1));
        if let Some(c) = &a.command {
            for l in c.lines().take(4) {
                b.line(&format!("  {l}"), t.text());
            }
        }
        for p in a.paths.iter().take(3) {
            b.line(&format!("  {p}"), t.text());
        }
        if !a.risk_reasons.is_empty() {
            b.line(&format!("reasons: {}", a.risk_reasons.join(", ")), t.dim());
        }
        if let Some(d) = &a.diff {
            for l in d.lines().take(8) {
                let c = if l.starts_with('+') {
                    t.green
                } else if l.starts_with('-') {
                    t.red
                } else {
                    t.muted
                };
                b.line(l, t.s(c));
            }
        }
    } else if !title_is_first_prompt(it) {
        // A question's title is usually its first prompt, which follows below.
        b.line(&it.title, t.bold(t.fg));
    }
    if let Some(plan) = &it.plan_md {
        for l in plan.lines().take(10) {
            b.line(l, t.text());
        }
    }
    if multi_question(it) {
        question_steps(app, it, sel, &mut b);
    }
    for q in it.questions.iter().filter(|_| !multi_question(it)) {
        b.line(&q.prompt, t.bold(t.fg));
        for (i, o) in q.options.iter().enumerate() {
            let st = if i == sel { t.sel(t.accent) } else { t.text() };
            let d = o
                .description
                .as_ref()
                .map(|d| format!(" — {d}"))
                .unwrap_or_default();
            // Pickers mark the harness's current row (or checked boxes in a multi-select).
            let mark = match (it.kind, q.multi, o.selected) {
                (InteractionKind::Picker, true, true) => "[x] ",
                (InteractionKind::Picker, true, false) => "[ ] ",
                (InteractionKind::Picker, false, true) => "● ",
                (InteractionKind::Picker, false, false) => "  ",
                _ => "",
            };
            b.line(&format!("{}. {mark}{}{d}", i + 1, o.label), st);
        }
    }
    if let Some(lr) = it.picker.as_ref().and_then(|p| p.left_right.as_ref()) {
        b.line(
            &format!(
                "{}: {} (current: {})",
                lr.verb,
                lr.values.join(" · "),
                lr.current.as_deref().unwrap_or("?")
            ),
            t.dim(),
        );
    }
    if it.source == StateSource::Screen {
        b.line(
            &format!("inferred from screen ({:.2})", it.confidence),
            t.dim(),
        );
    }
    if let Some(t) = crate::gateway::interaction_answered_text(it) {
        b.line(&format!("📱 {t}"), app.theme.s(app.theme.accent));
    }
    match it.delivery {
        DeliveryState::DecisionRecorded | DeliveryState::Delivering => {
            b.line("delivering…", t.s(t.yellow))
        }
        DeliveryState::Delivered => b.line("✓ delivered", t.s(t.green)),
        DeliveryState::DeliveryUnknown => b.line(
            &match it.delivery_error.as_deref() {
                Some(e) if !e.is_empty() => {
                    format!("couldn't confirm delivery ({e}) — check the pane")
                }
                _ => "couldn't confirm delivery — check the pane".to_string(),
            },
            t.s(t.red),
        ),
        DeliveryState::Failed => b.line(
            &delivery_failed_text(it.delivery_error.as_deref().unwrap_or_default()),
            t.s(t.red),
        ),
        _ => {}
    }
}

/// A failed delivery in words: a reason Vibeke recognises says what to do in the pane.
pub fn delivery_failed_text(error: &str) -> String {
    if let Some(why) = error.strip_prefix("answer_in_pane: ") {
        format!("✗ not sent: {why} — answer it in the pane ([o] open pane)")
    } else if error.starts_with("dialog_changed") || error.starts_with("selection_mismatch") {
        "✗ not sent: the pane shows a different dialog — answer it in the pane ([o] open pane)"
            .to_string()
    } else {
        format!("✗ delivery failed: {error}")
    }
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The interaction's title is its first question's text (Claude's `AskUserQuestion`).
pub fn title_is_first_prompt(it: &Interaction) -> bool {
    it.questions
        .first()
        .is_some_and(|q| !q.prompt.trim().is_empty() && norm(&q.prompt) == norm(&it.title))
}

/// A question card with several questions (Claude's tabbed `AskUserQuestion`): answered one
/// question at a time, sent once every question has an answer.
pub fn multi_question(it: &Interaction) -> bool {
    it.kind == InteractionKind::Question && it.questions.len() > 1
}

/// The answers being put together for a multi-question interaction (kept per interaction while
/// the TUI runs, shared by the inbox detail and the card).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuestionDraft {
    /// The question being answered (index into `questions`).
    pub cur: usize,
    /// The picked option per question.
    pub picks: Vec<Option<usize>>,
}

impl QuestionDraft {
    pub fn complete(&self) -> bool {
        self.picks.iter().all(Option::is_some)
    }

    pub fn answered(&self) -> usize {
        self.picks.iter().filter(|p| p.is_some()).count()
    }
}

/// The draft for `it` (a fresh one when none matches its questions).
pub fn draft(app: &App, it: &Interaction) -> QuestionDraft {
    app.inbox
        .drafts
        .get(&it.id)
        .filter(|d| d.picks.len() == it.questions.len())
        .cloned()
        .unwrap_or_else(|| QuestionDraft {
            cur: 0,
            picks: vec![None; it.questions.len()],
        })
}

/// Move to the question `delta` steps away (clamped); returns the cursor row to show there
/// (its picked option, else the first).
pub fn draft_move(app: &mut App, it: &Interaction, delta: i32) -> usize {
    let mut d = draft(app, it);
    let last = it.questions.len().saturating_sub(1) as i32;
    d.cur = (d.cur as i32 + delta).clamp(0, last) as usize;
    let row = d.picks.get(d.cur).copied().flatten().unwrap_or(0);
    app.inbox.drafts.insert(it.id.clone(), d);
    row
}

/// Pick option `idx` for the current question, then move to the next question without an
/// answer. Returns the `interaction.answer` params once every question has one.
pub fn draft_pick(app: &mut App, it: &Interaction, idx: usize) -> Option<serde_json::Value> {
    let mut d = draft(app, it);
    it.questions.get(d.cur)?.options.get(idx)?;
    d.picks[d.cur] = Some(idx);
    let n = d.picks.len();
    if let Some(next) = (1..=n)
        .map(|k| (d.cur + k) % n)
        .find(|&i| d.picks[i].is_none())
    {
        d.cur = next;
    }
    let params = d.complete().then(|| {
        let mut choices = serde_json::Map::new();
        for (q, p) in it.questions.iter().zip(&d.picks) {
            if let Some(o) = p.and_then(|i| q.options.get(i)) {
                choices.insert(q.id.clone(), json!([o.id]));
            }
        }
        json!({ "choices": choices })
    });
    app.inbox.drafts.insert(it.id.clone(), d);
    params
}

/// The short label of question `i`: its header, else `Q<n>`.
fn question_label(q: &Question, i: usize) -> String {
    q.header
        .clone()
        .filter(|h| !h.trim().is_empty())
        .unwrap_or_else(|| format!("Q{}", i + 1))
}

/// The multi-question body: a tab strip, the current question with its options (`sel`: the
/// card's cursor row), and the answers picked so far.
fn question_steps(app: &App, it: &Interaction, sel: usize, b: &mut Lines<'_>) {
    let t = app.theme;
    let d = draft(app, it);
    let n = it.questions.len();
    let tabs: Vec<String> = it
        .questions
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let mark = if d.picks[i].is_some() { "☒" } else { "☐" };
            let label = question_label(q, i);
            if i == d.cur {
                format!("[{mark} {label}]")
            } else {
                format!(" {mark} {label} ")
            }
        })
        .collect();
    b.line(&tabs.join(" "), t.dim());
    let Some(q) = it.questions.get(d.cur) else {
        return;
    };
    b.line(
        &format!("Question {}/{n} · {}", d.cur + 1, question_label(q, d.cur)),
        t.bold(t.accent),
    );
    b.line(&q.prompt, t.bold(t.fg));
    for (i, o) in q.options.iter().enumerate() {
        let st = if i == sel { t.sel(t.accent) } else { t.text() };
        let mark = if d.picks[d.cur] == Some(i) {
            "✓ "
        } else {
            ""
        };
        let desc = o
            .description
            .as_ref()
            .map(|x| format!(" — {x}"))
            .unwrap_or_default();
        b.line(&format!("{}. {mark}{}{desc}", i + 1, o.label), st);
    }
    for (i, (q, p)) in it.questions.iter().zip(&d.picks).enumerate() {
        if let Some(o) = p.and_then(|x| q.options.get(x)) {
            b.line(&format!("  {}: {}", question_label(q, i), o.label), t.dim());
        }
    }
    b.line(
        &format!(
            "{} of {n} answered · the answer is sent when every question has one",
            d.answered()
        ),
        t.dim(),
    );
}

struct Lines<'a>(&'a mut Vec<(String, Style)>);

impl Lines<'_> {
    fn line(&mut self, s: &str, st: Style) {
        self.0.push((s.to_string(), st));
    }
}
