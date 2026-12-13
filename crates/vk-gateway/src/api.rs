//! The app API (spec 16 §7.2–§7.6): scope checks, operation ids, normalization and the method table.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use vk_proto::rpc::RpcError;

use crate::Gateway;
use crate::state::{Device, Scope, now_s};

#[derive(Debug, Clone)]
pub struct ApiError {
    pub kind: String,
    pub message: String,
    pub details: Value,
}

impl ApiError {
    pub fn new(kind: &str, message: impl Into<String>) -> Self {
        ApiError {
            kind: kind.into(),
            message: message.into(),
            details: Value::Null,
        }
    }
    pub fn unavailable(m: impl Into<String>) -> Self {
        Self::new("unavailable", m)
    }
    pub fn invalid(m: impl Into<String>) -> Self {
        Self::new("invalid_params", m)
    }
    pub fn from_server(e: RpcError) -> Self {
        ApiError {
            kind: e.data.kind,
            message: e.message,
            details: e.data.details,
        }
    }
    fn code(&self) -> i64 {
        match self.kind.as_str() {
            "invalid_params" => -32602,
            "method_not_found" => -32601,
            "forbidden" => -32003,
            "not_found" => -32004,
            "conflict" | "stale" => -32009,
            "unavailable" => -32010,
            _ => -32000,
        }
    }
    pub fn to_json(&self) -> Value {
        json!({"code": self.code(), "message": self.message, "data": {"kind": self.kind, "details": self.details}})
    }
}

pub type ApiResult = Result<Value, ApiError>;

/// Server methods without side effects (everything else is re-authorized before it runs).
const SERVER_READ_ONLY: &[&str] = &[
    "client.list",
    "session.snapshot",
    "notification.list",
    "pane.read",
    "pane.get",
    "agent.get",
    "agent.list",
    "agent.transcript",
    "agent.harnesses",
    "agent.commands",
    "agent.models",
    "agent.queued",
    "agent.wait",
    "interaction.get",
    "interaction.list",
    "git.status",
    "git.diff",
    "git.log",
    "fs.list",
    "fs.read",
    "server.status",
    "attention.list",
    "task.get",
    "task.review.get",
    "task.review.candidates",
    "task.review.diff",
    "task.check.list",
    "task.check.get",
    "preview.list",
    "preview.get",
    "preview.url",
    "preview.status",
    "screenshot.list",
    "screenshot.get",
    "worktree.list",
    "fs.browse",
    "repo.candidates",
    "handoff.incoming.list",
    "handoff.incoming.get",
    "handoff.jobs",
    "handoff.peers",
    "cloud.providers",
    "cloud.box.list",
    "cloud.jobs",
    "agent.turns",
    "assistant.status",
    "assistant.get",
    "desk.search",
    "search.query",
    "sandbox.list",
    "sandbox.status",
    "browser.list",
    "browser.status",
    "browser.screencast_frame",
    "browser.annotations",
];

/// Assistant operations apps may start (`assistant.generate`): catch-up summaries, decision
/// cards and suggested replies. Each still needs the workspace's consent on the host, and a
/// preview the app confirms unless the host's config auto-sends that operation.
pub const APP_ASSIST_OPS: &[&str] = &[
    "briefing",
    "background_summary",
    "decision_card",
    "reply_suggestions",
];

/// Minimum scope per method; `None` = unknown method.
pub fn required_scope(method: &str) -> Option<Scope> {
    use Scope::*;
    Some(match method {
        "hello" | "ping" | "client.visibility" | "dashboard.get" | "pane.read"
        | "agent.transcript" | "agent.harnesses" | "interaction.list" | "interaction.get"
        | "git.status" | "git.diff" | "notification.list" | "events.subscribe" | "prefs.get"
        | "prefs.set" | "push.subscribe" | "push.unsubscribe" | "push.test" | "devices.list" => {
            View
        }
        // A fresh relay admission ticket for the caller (spec 16 §6.6).
        "relay.ticket" => View,
        // Workspace views (read-only passthroughs).
        "attention.list"
        | "task.review.get"
        | "task.review.candidates"
        | "task.review.diff"
        | "task.check.list"
        | "task.check.get"
        | "preview.list"
        | "preview.get"
        | "preview.url"
        | "preview.status"
        | "screenshot.list"
        | "screenshot.get"
        | "worktree.list"
        | "git.log"
        | "fs.list"
        | "fs.read" => View,
        // Pickers: the slash-command catalog and the model list are reads; switching the model
        // changes what the agent runs, like a prompt.
        "agent.commands" | "agent.models" => View,
        "agent.set_model" => Full,
        // Send now: what waits in the harness's queue is a read; delivering it now interrupts
        // the agent with text the user sent, like a prompt.
        "agent.queued" => View,
        "agent.send_now" => Full,
        // Mention names (spec 19): the composer lists and suggests names; naming a pane lets
        // other agents of its workspace message it.
        "inbox.peek" => View,
        "inbox.publish" => Full,
        "mention.list" | "mention.suggest" => View,
        "mention.set" | "mention.clear" => Full,
        "agent.interrupt"
        | "interaction.answer"
        | "interaction.answer_batch"
        | "interaction.cancel"
        | "notification.read"
        | "attention.update" => Approve,
        "pane.send_text"
        | "pane.send_keys"
        | "pane.rename"
        | "pane.close"
        | "pane.focus"
        | "agent.prompt"
        | "agent.start"
        | "tab.create"
        | "attachment.put"
        | "stt.transcribe"
        | "devices.revoke"
        | "share.create"
        | "handoff.incoming.list"
        | "handoff.incoming.get"
        | "handoff.accept"
        | "handoff.decline"
        | "handoff.resume"
        | "handoff.prefs"
        | "task.check.run"
        | "preview.open"
        | "preview.promote"
        | "preview.forget"
        | "tab.rename"
        | "tab.close"
        | "tab.focus" => Full,
        // Host-wide directory browsing for path pickers: read-only, but sees all of $HOME.
        "fs.browse" | "repo.candidates" => Full,
        // Gateway-to-gateway handoffs (spec 16 §15.2): a peer delivers (handoff_peer.rs); the
        // owner's apps start, follow and cancel outgoing jobs (server records, handoff_send.rs).
        "handoff.offer" | "handoff.status" | "handoff.write" | "handoff.commit"
        | "handoff.discard" | "handoff.send" | "handoff.jobs" | "handoff.cancel"
        | "handoff.peers" => Full,
        // Continue links (spec 20 §4, handoff_link.rs): the owner's apps and the server bridge.
        "handoff.link.create" | "handoff.link.status" | "handoff.link.list"
        | "handoff.link.revoke" | "handoff.link.redeem" | "handoff.link.cancel" => Full,
        // Cloud sandboxes (spec 17): sign-in, boxes and moves belong to the owner's apps.
        "cloud.providers"
        | "cloud.auth.set"
        | "cloud.auth.import"
        | "cloud.auth.clear"
        | "cloud.box.list"
        | "cloud.box.suspend"
        | "cloud.box.resume"
        | "cloud.box.checkpoint"
        | "cloud.box.destroy"
        | "cloud.box.adopt"
        | "cloud.box.forget"
        | "cloud.prune"
        | "cloud.move"
        | "cloud.jobs"
        | "cloud.cancel" => Full,
        // Host-to-host trust and invitation management (spec 16 §15.3–§15.4, peers.rs).
        "peer.invite" | "peer.redeem" | "peer.list" | "peer.remove" | "share.list"
        | "share.revoke" => Full,
        // Approved calls (09 §3.2): a pane asks, the owner's apps review and decide.
        "auth.list" | "auth.approve.decide" => Full,
        // Catch-up, search, sandboxes and live browser previews: reads. Attaching to a
        // screencast only counts this device as a viewer (screencast.rs).
        "agent.turns"
        | "assistant.status"
        | "assistant.get"
        | "desk.search"
        | "search.query"
        | "sandbox.list"
        | "sandbox.status"
        | "browser.list"
        | "browser.status"
        | "browser.attach_screencast"
        | "browser.screencast_frame"
        | "browser.detach_screencast"
        // Reading the notes of a page review (a draft on the owner host).
        | "browser.annotations" => View,
        // New agents in a new folder or worktree. The assistant costs money and sends content
        // to a model provider. Taking over a browser session
        // drives it instead of the agent.
        "worktree.create" | "workspace.create" | "assistant.generate" | "assistant.confirm"
        | "assistant.cancel" | "browser.take_over" | "browser.release" | "browser.click"
        | "browser.type" | "browser.press" | "browser.navigate" | "browser.input"
        // A host-rendered preview for a phone (06 B3.6): opened, driven and closed by the device.
        | "browser.preview_open" | "browser.session_close"
        // Page annotations: picks, notes and sending them to the agent. `browser.feedback` is the
        // agent's own pull and is not exposed.
        | "browser.annotate" | "browser.annotation_pick" | "browser.annotation_add"
        | "browser.annotation_update" | "browser.annotation_remove"
        | "browser.annotations_clear" | "browser.annotations_send" => Full,
        // Held review notes (spec 20 §3.3): only the owner's own devices (Full, no limit; the
        // `browser.` prefix is host-wide) release or discard them.
        "browser.annotations_release" | "browser.annotations_discard" => Full,
        _ => return None,
    })
}

/// Methods that act on or read the whole host rather than a pane, workspace, run or task:
/// refused to every device limited to a pane or workspace (`check_limit`).
const HOST_WIDE: &[&str] = &[
    "share.create",
    "share.list",
    "share.revoke",
    "devices.revoke",
    "auth.list",
    "auth.approve.decide",
    // A new workspace or worktree is outside any shared one.
    "worktree.create",
    "workspace.create",
    // The desk index covers every repository and harness session on the host.
    "desk.search",
];

/// Method families that are host-wide as a whole: the assistant reads
/// across workspaces and spends the owner's budget, browser sessions and sandboxes are not tied
/// to a shared pane in a way the gateway can check.
const HOST_WIDE_PREFIXES: &[&str] = &[
    "inbox.",
    "peer.",
    "handoff.",
    "cloud.",
    "assistant.",
    "browser.",
    "sandbox.",
    "desk.",
];

pub fn host_wide(method: &str) -> bool {
    HOST_WIDE.contains(&method) || HOST_WIDE_PREFIXES.iter().any(|p| method.starts_with(p))
}

/// Full-scope methods without side effects (no op_id needed).
const FULL_READ_ONLY: &[&str] = &[
    "handoff.status",
    "handoff.link.status",
    "handoff.link.list",
    "handoff.jobs",
    "handoff.peers",
    "cloud.providers",
    "cloud.box.list",
    "cloud.jobs",
    "handoff.incoming.list",
    "handoff.incoming.get",
    "peer.list",
    "share.list",
    "fs.browse",
    "repo.candidates",
    "auth.list",
];

pub fn is_mutating(method: &str) -> bool {
    // Chunk reads have no side effect; caching them would hold whole bundles in memory.
    !FULL_READ_ONLY.contains(&method)
        && matches!(required_scope(method), Some(Scope::Approve | Scope::Full))
        || matches!(
            method,
            "push.subscribe" | "push.unsubscribe" | "push.test" | "prefs.set"
        )
}

// ---------------------------------------------------------------------------------------------
// Normalization (spec 16 §7.5): server enums are PascalCase except `interaction.list`'s kind.

const ENUM_KEYS: &[&str] = &[
    "kind",
    "status",
    "delivery",
    "risk",
    "decision",
    "answer_channel",
    "source",
    "health",
    "value",
];

fn snake(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for (i, c) in s.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn is_pascal(s: &str) -> bool {
    s.len() <= 40
        && s.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && s.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Rewrite enum-valued fields to snake_case, recursively.
pub fn normalize(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for (k, val) in m.iter_mut() {
                if ENUM_KEYS.contains(&k.as_str())
                    && let Value::String(s) = val
                    && is_pascal(s)
                {
                    *s = snake(s);
                }
                normalize(val);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(normalize),
        _ => {}
    }
}

fn s<'a>(p: &'a Value, k: &str) -> Option<&'a str> {
    p.get(k).and_then(|v| v.as_str())
}

fn req<'a>(p: &'a Value, k: &str) -> Result<&'a str, ApiError> {
    s(p, k)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| ApiError::invalid(format!("{k} is required")))
}

/// Parameters `screenshot.list` passes to the server.
const SCREENSHOT_LIST_PARAMS: &[&str] = &[
    "task",
    "pane",
    "workspace",
    "environment",
    "since",
    "since_ms",
    "limit",
];

/// `screenshot.list` selectors are strings (or absent/null). Another type would pass the share
/// checks, which read strings only, and then be ignored by the server.
fn screenshot_list_selectors_ok(p: &Value) -> Result<(), ApiError> {
    for k in ["pane", "workspace", "task", "environment"] {
        if p.get(k).is_some_and(|v| !v.is_null() && !v.is_string()) {
            return Err(ApiError::invalid(format!("{k} must be a string")));
        }
    }
    Ok(())
}

/// Like [`pick`] but keeps explicit nulls (`attention.update {snooze_until_ms: null}` clears).
fn pick_nullable(p: &Value, keys: &[&str]) -> Value {
    let mut m = Map::new();
    for k in keys {
        if let Some(v) = p.get(*k) {
            m.insert((*k).into(), v.clone());
        }
    }
    Value::Object(m)
}

fn pick(p: &Value, keys: &[&str]) -> Value {
    let mut m = Map::new();
    for k in keys {
        if let Some(v) = p.get(*k)
            && !v.is_null()
        {
            m.insert((*k).into(), v.clone());
        }
    }
    Value::Object(m)
}

// ---------------------------------------------------------------------------------------------
// Batch eligibility (spec 16 §7.6)

pub fn fingerprint(it: &Value) -> Option<String> {
    let a = it.get("action")?;
    // Exact command bytes: collapsing whitespace would merge `a b` with `a\nb` (two commands).
    let target = match s(a, "command").filter(|c| !c.trim().is_empty()) {
        Some(c) => c.to_string(),
        None => {
            let mut paths: Vec<&str> = a
                .get("paths")?
                .as_array()?
                .iter()
                .filter_map(|p| p.as_str())
                .collect();
            paths.sort();
            paths.join("\n")
        }
    };
    Some(format!(
        "{}\u{1f}{}\u{1f}{}\u{1f}{}",
        s(it, "harness").unwrap_or(""),
        s(a, "tool").unwrap_or(""),
        target,
        s(it, "repo_root").unwrap_or("")
    ))
}

pub fn batch_eligible(it: &Value) -> bool {
    // Sandbox boundary requests (a push, a file copied out) are always decided one by one.
    it.pointer("/action/tool").and_then(|t| t.as_str()) != Some("boundary")
        && s(it, "kind") == Some("approval")
        && s(it, "status") == Some("open")
        && it.get("answerable").and_then(|v| v.as_bool()) == Some(true)
        && matches!(
            it.pointer("/action/risk").and_then(|r| r.as_str()),
            Some("low" | "medium")
        )
}

// ---------------------------------------------------------------------------------------------

/// What a limited (share) device may touch (spec 16 §15.1).
#[derive(Debug, Clone)]
pub struct Allowed {
    pub workspace: Option<String>,
    pub pane: Option<String>,
}

impl Allowed {
    pub fn of(d: &Device) -> Option<Allowed> {
        // A review device never reaches the normal methods (review.rs); should one ever get
        // here, its limit matches nothing.
        if d.is_review() {
            return Some(Allowed {
                workspace: None,
                pane: Some(String::new()),
            });
        }
        d.limit.as_ref().map(|l| Allowed {
            workspace: l.workspace.clone(),
            pane: l.pane.clone(),
        })
    }
    /// A pane JSON object (`{id, workspace}`) inside the limit?
    pub fn pane_ok(&self, pane_id: &str, workspace: Option<&str>) -> bool {
        match (&self.pane, &self.workspace) {
            (Some(p), _) => p == pane_id,
            (None, Some(w)) => workspace == Some(w.as_str()),
            (None, None) => true,
        }
    }
    /// A task (by its workspace) inside the limit? Tasks belong to workspaces, so a pane-only
    /// share sees none.
    pub fn task_ok(&self, workspace: Option<&str>) -> bool {
        match (&self.pane, &self.workspace) {
            (Some(_), _) => false,
            (None, Some(w)) => workspace == Some(w.as_str()),
            (None, None) => true,
        }
    }
    /// A tab inside the limit? A pane-only share sees only the tab holding its pane.
    pub fn tab_ok(&self, workspace: Option<&str>, panes: &[String]) -> bool {
        match (&self.pane, &self.workspace) {
            (Some(p), _) => panes.iter().any(|x| x == p),
            (None, Some(w)) => workspace == Some(w.as_str()),
            (None, None) => true,
        }
    }
    /// An event subject inside the limit?
    pub fn subject_ok(&self, subject: &Value) -> bool {
        let pane = s(subject, "pane");
        let ws = s(subject, "workspace");
        match (&self.pane, &self.workspace) {
            (Some(p), _) => pane == Some(p.as_str()),
            (None, Some(w)) => ws == Some(w.as_str()),
            (None, None) => true,
        }
    }
}

/// Methods never available to share devices.
pub fn kind_allows(kind: &str, method: &str) -> bool {
    match kind {
        // Another Vibeke host (spec 16 §15.3): delivers handoffs, nothing else.
        "peer" => matches!(
            method,
            "hello"
                | "ping"
                | "relay.ticket"
                | "handoff.offer"
                | "handoff.status"
                | "handoff.write"
                | "handoff.commit"
                | "handoff.discard"
        ),
        "share" => {
            !(method.starts_with("devices.")
                || method.starts_with("share.")
                || method.starts_with("peer.")
                || method.starts_with("handoff.")
                || method.starts_with("auth.")
                // Push belongs to the user's own devices: a share device must not hand this
                // host a VAPID private key or trigger pushes (the app only syncs own hosts).
                || method.starts_with("push.")
                || method.starts_with("tab.") && method != "tab.create"
                || host_wide(method)
                || matches!(
                    method,
                    "stt.transcribe"
                        | "task.check.run"
                        | "attention.update"
                        | "preview.status"
                        | "fs.browse"
                        | "repo.candidates"
                ))
        }
        "device" => true,
        // An unknown kind (a newer gateway's registry) gets nothing.
        _ => false,
    }
}

pub struct Call<'a> {
    pub gw: &'a Arc<Gateway>,
    pub device: &'a Device,
}

impl Call<'_> {
    async fn server(&self, method: &str, params: Value) -> ApiResult {
        // Re-check authorization right before every side effect: the device may have been
        // revoked (here or by `vibeke-gateway revoke`) while this request was queued.
        if !SERVER_READ_ONLY.contains(&method) {
            self.still_authorized()?;
        }
        if SERVER_READ_ONLY.contains(&method) {
            return self.gw.server.call(method, params).await;
        }
        self.gw.server.call_as(&self.actor(), method, params).await
    }

    fn still_authorized(&self) -> Result<(), ApiError> {
        let _ = self.gw.reload_devices();
        if self.gw.device(&self.device.id).is_none_or(|d| d.expired()) {
            return Err(ApiError::new(
                "forbidden",
                "this device is no longer authorized",
            ));
        }
        Ok(())
    }

    pub fn actor(&self) -> String {
        format!("gateway:{}", self.device.name)
    }

    async fn interaction(&self, id: &str) -> ApiResult {
        let mut v = self
            .server("interaction.get", json!({"interaction": id}))
            .await?;
        let mut it = v
            .get_mut("interaction")
            .map(Value::take)
            .unwrap_or(Value::Null);
        normalize(&mut it);
        self.enrich(&mut it).await;
        Ok(it)
    }

    /// Add `harness` and `repo_root` for grouping, and `boundary` for a sandbox boundary request.
    async fn enrich(&self, it: &mut Value) {
        if let Some(b) = boundary_of(it) {
            it["boundary"] = b;
        }
        if let Some(run) = s(it, "run").map(str::to_string)
            && let Ok(r) = self.server("agent.get", json!({"target": run})).await
        {
            if let Some(h) = r.pointer("/run/harness").cloned() {
                it["harness"] = h;
            }
            if let Some(cwd) = r.pointer("/run/cwd").and_then(|c| c.as_str()) {
                it["repo_root"] = Value::from(repo_root(cwd));
            }
        }
    }

    /// Answer one interaction the caller decided on at revision `rev`. With `group`, the item must
    /// still be batch-eligible with that fingerprint at execution time (spec 16 §7.6).
    async fn answer_one(
        &self,
        id: &str,
        rev: u64,
        p: &Value,
        op_id: &str,
        group: Option<&str>,
    ) -> ApiResult {
        let it = self.interaction(id).await?;
        let open = s(&it, "status") == Some("open");
        let rev_ok = it.get("decision_rev").and_then(|v| v.as_u64()) == Some(rev);
        let group_ok =
            group.is_none_or(|g| batch_eligible(&it) && fingerprint(&it).as_deref() == Some(g));
        if !open || !rev_ok || !group_ok {
            return Err(stale(&it));
        }
        // A boundary request runs once on "allow" (sandbox_boundary.rs): no standing rule, no
        // text answer.
        if it.get("boundary").is_some()
            && (!matches!(s(p, "decision"), Some("allow" | "deny"))
                || p.get("choices").is_some()
                || p.get("text").is_some())
        {
            return Err(ApiError::invalid(
                "a sandbox boundary request is answered allow (this once) or deny",
            ));
        }
        let mut params = pick(p, &["decision", "choices", "text"]);
        params["interaction"] = id.into();
        params["idempotency_key"] = format!("gw:{}:{op_id}:{id}", self.device.id).into();
        params["actor"] = self.actor().into();
        // The server re-checks the revision under its decision lock.
        params["expected_decision_rev"] = rev.into();
        let mut r = match self.server("interaction.answer", params).await {
            Err(e) if e.message.starts_with("stale") => return Err(stale(&it)),
            other => other?,
        };
        normalize(&mut r);
        Ok(r)
    }

    /// Pane id + workspace of a pane, run or interaction target.
    async fn locate(&self, p: &Value) -> Result<Option<(String, Option<String>)>, ApiError> {
        let pane = if let Some(pane) = s(p, "pane") {
            Some(pane.to_string())
        } else if let Some(t) = s(p, "target") {
            let r = self.server("agent.get", json!({"target": t})).await?;
            r.pointer("/run/pane")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        } else if let Some(i) = s(p, "interaction") {
            let r = self
                .server("interaction.get", json!({"interaction": i}))
                .await?;
            r.pointer("/interaction/pane")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        } else {
            None
        };
        let Some(pane) = pane else { return Ok(None) };
        let r = self.server("pane.get", json!({"pane": pane})).await?;
        let id = r
            .pointer("/pane/id")
            .and_then(|v| v.as_str())
            .unwrap_or(&pane)
            .to_string();
        let ws = r
            .pointer("/pane/workspace")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        Ok(Some((id, ws)))
    }

    /// Enforce a share device's limit before dispatching (spec 16 §15.1).
    async fn check_limit(
        &self,
        allowed: &Allowed,
        method: &str,
        p: &Value,
    ) -> Result<(), ApiError> {
        let deny = || ApiError::new("forbidden", "outside what was shared with you");
        // A selector is resolved on the local machine only: a `machine` parameter could make the
        // same handle (e.g. a preview id) name something on another machine after the check.
        if p.get("machine").is_some_and(|m| !m.is_null()) {
            return Err(deny());
        }
        // A named workspace must be the shared one, whatever else the call names (`tab.create`
        // with a shared `pane` and another `workspace` creates the tab in that workspace).
        if s(p, "workspace").is_some_and(|w| Some(w) != allowed.workspace.as_deref()) {
            return Err(deny());
        }
        match method {
            // A new worktree or folder is a new workspace, outside the shared one.
            "agent.start" if p.get("worktree").is_some() || p.get("new_workspace").is_some() => {
                return Err(deny());
            }
            "tab.create" | "agent.start" if s(p, "pane").is_none() => {
                if allowed.pane.is_some() || s(p, "workspace") != allowed.workspace.as_deref() {
                    return Err(deny());
                }
            }
            // Opens beside whatever the owner has focused, or a host browser window.
            "preview.open" => return Err(deny()),
            // Host-wide do-not-disturb silences every device's approval pushes.
            "prefs.set" if p.get("host").is_some() => return Err(deny()),
            // Only the shared run's session model, never the persistent default for every run.
            "agent.set_model" if s(p, "scope").is_some_and(|sc| sc != "session") => {
                return Err(deny());
            }
            "interaction.answer_batch" => {
                for item in p
                    .get("items")
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                {
                    self.check_selectors(allowed, item).await?;
                }
            }
            // Host-wide management: a share (even a Control share, full scope within its pane or
            // workspace) never creates or revokes access, moves work between hosts or decides
            // approvals for other panes.
            m if host_wide(m) => {
                return Err(deny());
            }
            "worktree.list" | "fs.browse" | "repo.candidates" => {
                // The list covers the whole repository (sibling checkouts, paths, branches), so
                // limited devices can't call it at all.
                return Err(deny());
            }
            "notification.read" => {
                // Only a notification attached to a shared pane, never "all".
                if p.get("all").is_some_and(|v| v != &Value::Bool(false)) {
                    return Err(deny());
                }
                let id = s(p, "notification").ok_or_else(deny)?;
                let list = self
                    .server("notification.list", json!({"limit": 500}))
                    .await?;
                let pane = list
                    .get("notifications")
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                    .find(|n| s(n, "id") == Some(id))
                    .and_then(|n| s(n, "pane").map(str::to_string))
                    .ok_or_else(deny)?;
                self.check_selectors(allowed, &json!({"pane": pane}))
                    .await?;
            }
            _ => {}
        }
        self.check_selectors(allowed, p).await
    }

    /// Every selector present (`pane`, `target`, `run`, `interaction`, `task`, `check_run`,
    /// `tab`, `preview`) must resolve inside the limit, so a request can't pair an allowed pane
    /// with an outside run, interaction, task, tab or preview.
    async fn check_selectors(&self, allowed: &Allowed, p: &Value) -> Result<(), ApiError> {
        let deny = || ApiError::new("forbidden", "outside what was shared with you");
        for key in [
            "pane",
            "target",
            "run",
            "interaction",
            "task",
            "check_run",
            "tab",
            "preview",
        ] {
            let Some(v) = p.get(key) else { continue };
            let Some(v) = v.as_str() else {
                return Err(deny());
            };
            let ok = match key {
                "task" => allowed.task_ok(self.task_workspace(v).await.as_deref()),
                "check_run" => {
                    // A check run belongs to a task; resolve it, then judge the task.
                    let r = self
                        .server("task.check.get", json!({"check_run": v}))
                        .await
                        .map_err(|_| deny())?;
                    match s(&r, "task") {
                        Some(t) => allowed.task_ok(self.task_workspace(t).await.as_deref()),
                        None => false,
                    }
                }
                "tab" => match self.tab_of(v).await? {
                    Some((ws, panes)) => allowed.tab_ok(ws.as_deref(), &panes),
                    None => false,
                },
                "preview" => {
                    let r = self
                        .server("preview.get", json!({"preview": v}))
                        .await
                        .map_err(|_| deny())?;
                    match r.pointer("/preview/pane").and_then(|x| x.as_str()) {
                        Some(pane) => matches!(
                            self.locate(&json!({"pane": pane})).await,
                            Ok(Some((id, ws))) if allowed.pane_ok(&id, ws.as_deref())
                        ),
                        None => false,
                    }
                }
                // A run (`agent.turns`) is located like a `target`.
                "run" => matches!(
                    self.locate(&json!({"target": v})).await?,
                    Some((pane, ws)) if allowed.pane_ok(&pane, ws.as_deref())
                ),
                _ => matches!(
                    self.locate(&json!({key: v})).await?,
                    Some((pane, ws)) if allowed.pane_ok(&pane, ws.as_deref())
                ),
            };
            if !ok {
                return Err(deny());
            }
        }
        Ok(())
    }

    /// The workspace a task belongs to (None when unknown or not in a workspace).
    async fn task_workspace(&self, task: &str) -> Option<String> {
        let r = self.server("task.get", json!({"task": task})).await.ok()?;
        r.pointer("/task/workspace")
            .and_then(|v| v.as_str())
            .map(str::to_string)
    }

    /// A tab's workspace and panes, from the snapshot.
    async fn tab_of(&self, tab: &str) -> Result<Option<(Option<String>, Vec<String>)>, ApiError> {
        let snap = self.server("session.snapshot", json!({})).await?;
        let Some(t) = snap
            .get("tabs")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .find(|t| s(t, "id") == Some(tab) || s(t, "handle") == Some(tab))
        else {
            return Ok(None);
        };
        let tab_id = s(t, "id").unwrap_or(tab);
        let panes: Vec<String> = snap
            .get("panes")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter(|p| s(p, "tab") == Some(tab_id))
            .filter_map(|p| s(p, "id").map(str::to_string))
            .collect();
        Ok(Some((s(t, "workspace").map(str::to_string), panes)))
    }

    /// Panes and tasks visible to a limited device (from the snapshot, as `dashboard.get`).
    async fn visible(&self, allowed: &Allowed) -> Result<(Vec<String>, Vec<String>), ApiError> {
        let raw = self.server("session.snapshot", json!({})).await?;
        let tasks: Vec<String> = raw
            .get("tasks")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter(|t| allowed.task_ok(s(t, "workspace")))
            .filter_map(|t| s(t, "id").map(str::to_string))
            .collect();
        let mut snap = raw;
        Self::filter_snapshot(allowed, &mut snap);
        let panes = snap["panes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| s(p, "id").map(str::to_string))
            .collect();
        Ok((panes, tasks))
    }

    /// Panes visible to a limited device, each with its current workspace.
    async fn visible_panes(
        &self,
        allowed: &Allowed,
    ) -> Result<Vec<(String, Option<String>)>, ApiError> {
        let mut snap = self.server("session.snapshot", json!({})).await?;
        Self::filter_snapshot(allowed, &mut snap);
        Ok(snap["panes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| {
                s(p, "id").map(|id| (id.to_string(), s(p, "workspace").map(str::to_string)))
            })
            .collect())
    }

    /// The workspace and pane a limited device's screenshots must match. A workspace share sees
    /// the records taken in its workspace; a pane share sees its pane's records taken in the
    /// pane's current workspace (a pane moved between workspaces does not carry its older
    /// workspace's screenshots along). `None`: nothing is visible (the shared pane is gone).
    async fn screenshot_scope(
        &self,
        allowed: &Allowed,
    ) -> Result<Option<(String, Option<String>)>, ApiError> {
        if let Some(pane) = &allowed.pane {
            let panes = self.visible_panes(allowed).await?;
            return Ok(panes
                .into_iter()
                .find(|(id, _)| id == pane)
                .and_then(|(id, ws)| ws.map(|ws| (ws, Some(id)))));
        }
        Ok(allowed.workspace.clone().map(|w| (w, None)))
    }

    fn screenshot_visible(m: &Value, scope: &(String, Option<String>)) -> bool {
        let (ws, pane) = scope;
        s(m, "workspace") == Some(ws.as_str())
            && pane.as_deref().is_none_or(|p| s(m, "pane") == Some(p))
    }

    /// `screenshot.list` for a limited device. The scope is expressed as server filters, so the
    /// server's paging, `count` and `total` cover exactly the records the device may see; the
    /// result is checked again here.
    async fn limited_screenshot_list(&self, allowed: &Allowed, p: &Value) -> ApiResult {
        let Some(scope) = self.screenshot_scope(allowed).await? else {
            return Ok(json!({"screenshots": [], "count": 0, "total": 0}));
        };
        let mut params = pick(p, SCREENSHOT_LIST_PARAMS);
        // `check_limit` has refused an explicit pane or workspace outside the limit.
        params["workspace"] = scope.0.clone().into();
        if let Some(pane) = &scope.1 {
            params["pane"] = pane.clone().into();
        }
        let mut r = self.server("screenshot.list", params).await?;
        if !r.is_object() {
            r = json!({});
        }
        let mut list = match r.get_mut("screenshots").map(Value::take) {
            Some(Value::Array(list)) => list,
            _ => Vec::new(),
        };
        let before = list.len();
        list.retain(|m| Self::screenshot_visible(m, &scope));
        if list.len() != before {
            // The server ignored a filter (an older host): never describe what was dropped.
            r["total"] = list.len().into();
        }
        r["count"] = list.len().into();
        r["screenshots"] = Value::Array(list);
        Ok(r)
    }

    /// `screenshot.get` for a limited device. The record is fetched first without image data,
    /// so the host reads or scales no image outside the limit; only then is the image asked
    /// for, by the record's immutable id (a handle could name another record by then).
    async fn limited_screenshot_get(&self, allowed: &Allowed, p: &Value) -> ApiResult {
        let not_found = || ApiError::new("not_found", "screenshot not found");
        let id = req(p, "id")?;
        let meta = self.server("screenshot.get", json!({"id": id})).await?;
        let scope = self
            .screenshot_scope(allowed)
            .await?
            .ok_or_else(not_found)?;
        if !Self::screenshot_visible(&meta, &scope) {
            return Err(not_found());
        }
        let mut params = pick(p, &["inline", "thumb"]);
        if params.as_object().is_none_or(|o| o.is_empty()) {
            return Ok(meta);
        }
        params["id"] = s(&meta, "id").ok_or_else(not_found)?.into();
        let r = self.server("screenshot.get", params).await?;
        if s(&r, "id") != s(&meta, "id") || !Self::screenshot_visible(&r, &scope) {
            return Err(not_found());
        }
        Ok(r)
    }

    /// Filter list results to the limit: attention items by pane (or task, when they have no
    /// pane), previews by pane. Excluded items are counted, never described.
    fn filter_list(method: &str, r: &mut Value, panes: &[String], tasks: &[String]) {
        let has = |list: &[String], v: Option<&str>| v.is_some_and(|v| list.iter().any(|x| x == v));
        match method {
            "attention.list" => {
                let mut kept_keys = Vec::new();
                let mut excluded = 0;
                if let Some(items) = r.get_mut("items").and_then(|v| v.as_array_mut()) {
                    let before = items.len();
                    items.retain(|it| match s(it, "pane") {
                        Some(pane) => has(panes, Some(pane)),
                        None => has(tasks, s(it, "task")),
                    });
                    excluded = before - items.len();
                    kept_keys = items
                        .iter()
                        .filter_map(|it| it.get("key").cloned())
                        .collect();
                }
                if let Some(c) = r.get_mut("coverage").and_then(|v| v.as_object_mut()) {
                    let prior = c.get("excluded").and_then(|v| v.as_u64()).unwrap_or(0);
                    c.insert("excluded".into(), json!(prior + excluded as u64));
                    c.insert("scope".into(), json!("shared"));
                    c.insert("notes".into(), json!([]));
                }
                if let Some(f) = r.get_mut("five_minute").and_then(|v| v.as_object_mut()) {
                    for k in ["keys", "item_notes"] {
                        if let Some(a) = f.get_mut(k).and_then(|v| v.as_array_mut()) {
                            a.retain(|x| {
                                let key = if k == "keys" { Some(x) } else { x.get("key") };
                                key.is_some_and(|key| kept_keys.contains(key))
                            });
                        }
                    }
                }
            }
            "preview.list" => {
                if let Some(list) = r.get_mut("previews").and_then(|v| v.as_array_mut()) {
                    list.retain(|pv| has(panes, s(pv, "pane")));
                }
            }
            // Hits of closed (archived) panes have no live pane to check: dropped.
            "search.query" => {
                if let Some(list) = r.get_mut("hits").and_then(|v| v.as_array_mut()) {
                    list.retain(|h| has(panes, s(h, "pane")));
                }
            }
            _ => {}
        }
    }

    /// `worktree.list` runs in a directory: the pane's cwd, the workspace root, or (devices
    /// without a limit only) an explicit `cwd`/`repo`.
    async fn worktree_dir(&self, p: &Value) -> Result<String, ApiError> {
        if let Some(pane) = s(p, "pane") {
            let r = self.server("pane.get", json!({"pane": pane})).await?;
            return s(&r, "cwd")
                .map(str::to_string)
                .ok_or_else(|| ApiError::new("not_found", "pane has no known working directory"));
        }
        if let Some(w) = s(p, "workspace") {
            let snap = self.server("session.snapshot", json!({})).await?;
            return snap
                .get("workspaces")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
                .find(|x| s(x, "id") == Some(w) || s(x, "handle") == Some(w))
                .and_then(|x| s(x, "root_path"))
                .map(str::to_string)
                .ok_or_else(|| ApiError::new("not_found", "workspace not found"));
        }
        if self.device.limit.is_none()
            && let Some(c) = s(p, "cwd").or(s(p, "repo"))
        {
            return Ok(c.to_string());
        }
        Err(ApiError::invalid("pane or workspace is required"))
    }

    fn filter_snapshot(allowed: &Allowed, snap: &mut Value) {
        // Build an explicit response: only allowlisted keys survive (no previews, tasks, counts).
        let mut out = Map::new();
        for k in [
            "at",
            "at_seq",
            "session",
            "machine",
            "host_name",
            "workspaces",
            "tabs",
            "panes",
            "runs",
            "interactions",
        ] {
            if let Some(v) = snap.get(k) {
                out.insert(k.into(), v.clone());
            }
        }
        out.insert("tasks".into(), json!([]));
        out.insert("notifications_unread".into(), json!(0));
        *snap = Value::Object(out);
        Self::filter_snapshot_lists(allowed, snap);
        if let Some(pane) = &allowed.pane {
            // A single shared pane: only its tab, without the layout of its neighbours.
            if let Some(tabs) = snap.get_mut("tabs").and_then(|v| v.as_array_mut()) {
                let pane_tab = snap_tab_of(pane, tabs);
                tabs.retain(|t| s(t, "id").map(str::to_string) == pane_tab);
                for t in tabs.iter_mut() {
                    if let Some(o) = t.as_object_mut() {
                        o.insert("layout".into(), json!({"Leaf": {"pane": pane}}));
                        o.insert("focused_pane".into(), json!(pane));
                        o.remove("zoomed_pane");
                    }
                }
            }
        }
    }

    fn filter_snapshot_lists(allowed: &Allowed, snap: &mut Value) {
        let panes: Vec<(String, Option<String>)> = snap
            .get("panes")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .map(|p| {
                (
                    s(p, "id").unwrap_or("").to_string(),
                    s(p, "workspace").map(str::to_string),
                )
            })
            .filter(|(id, ws)| allowed.pane_ok(id, ws.as_deref()))
            .collect();
        let pane_ok = |id: Option<&str>| id.is_some_and(|id| panes.iter().any(|(p, _)| p == id));
        let wss: Vec<String> = panes.iter().filter_map(|(_, w)| w.clone()).collect();
        let keep = |arr: &mut Value, f: &dyn Fn(&Value) -> bool| {
            if let Some(a) = arr.as_array_mut() {
                a.retain(|v| f(v));
            }
        };
        if let Some(v) = snap.get_mut("panes") {
            keep(v, &|p| pane_ok(s(p, "id")));
        }
        if let Some(v) = snap.get_mut("workspaces") {
            keep(v, &|w| {
                s(w, "id").is_some_and(|id| wss.iter().any(|x| x == id))
            });
        }
        if let Some(v) = snap.get_mut("tabs") {
            keep(v, &|t| {
                s(t, "workspace").is_some_and(|id| wss.iter().any(|x| x == id))
            });
        }
        for k in ["runs", "interactions"] {
            if let Some(v) = snap.get_mut(k) {
                keep(v, &|r| pane_ok(s(r, "pane")));
            }
        }
        if let Some(v) = snap.get_mut("tasks") {
            *v = json!([]);
        }
    }

    pub async fn dispatch(&self, method: &str, p: Value) -> ApiResult {
        let allowed = Allowed::of(self.device);
        if method == "screenshot.list" {
            screenshot_list_selectors_ok(&p)?;
        }
        if let Some(a) = &allowed {
            self.check_limit(a, method, &p).await?;
            match method {
                "screenshot.list" => return self.limited_screenshot_list(a, &p).await,
                "screenshot.get" => return self.limited_screenshot_get(a, &p).await,
                _ => {}
            }
        }
        let mut r = self.dispatch_inner(method, p).await?;
        if let Some(a) = &allowed {
            match method {
                "dashboard.get" => Self::filter_snapshot(a, &mut r),
                "interaction.list" | "notification.list" => {
                    let key = if method == "interaction.list" {
                        "interactions"
                    } else {
                        "notifications"
                    };
                    let snap = self.server("session.snapshot", json!({})).await?;
                    let mut snap = snap;
                    Self::filter_snapshot(a, &mut snap);
                    let panes: Vec<String> = snap["panes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|p| s(p, "id").map(str::to_string))
                        .collect();
                    if let Some(list) = r.get_mut(key).and_then(|v| v.as_array_mut()) {
                        list.retain(|it| {
                            s(it, "pane").is_some_and(|p| panes.iter().any(|x| x == p))
                        });
                    }
                }
                "attention.list" | "preview.list" | "search.query" => {
                    let (panes, tasks) = self.visible(a).await?;
                    Self::filter_list(method, &mut r, &panes, &tasks);
                }
                _ => {}
            }
        }
        Ok(r)
    }

    async fn dispatch_inner(&self, method: &str, p: Value) -> ApiResult {
        if let Some(r) = crate::handoff_link::dispatch(self.gw, self.device, method, &p).await {
            return r;
        }
        let op_id = s(&p, "op_id").unwrap_or("").to_string();
        match method {
            "ping" => Ok(json!({})),
            "dashboard.get" => {
                let mut snap = self.server("session.snapshot", json!({})).await?;
                normalize(&mut snap);
                let unread = self
                    .server(
                        "notification.list",
                        json!({"unread_only": true, "limit": 200}),
                    )
                    .await
                    .ok()
                    .and_then(|n| {
                        n.get("notifications")
                            .and_then(|a| a.as_array())
                            .map(|a| a.len())
                    })
                    .unwrap_or(0);
                if let Some(its) = snap.get_mut("interactions").and_then(|v| v.as_array_mut()) {
                    for it in its.iter_mut() {
                        self.enrich(it).await;
                    }
                }
                snap["at"] = snap.get("at_seq").cloned().unwrap_or(Value::Null);
                snap["notifications_unread"] = unread.into();
                snap["host_name"] = self.gw.host_name.clone().into();
                Ok(snap)
            }
            "pane.read" => {
                self.server("pane.read", pick(&p, &["pane", "source", "lines"]))
                    .await
            }
            "pane.send_text" => {
                let pane = req(&p, "pane")?;
                let text = s(&p, "text").unwrap_or("");
                let r = self
                    .server(
                        "pane.send_text",
                        json!({"pane": pane, "text": text, "paste": "auto"}),
                    )
                    .await?;
                if p.get("submit").and_then(|v| v.as_bool()) == Some(true) {
                    // Give the TUI a beat to take the paste before Enter (350 ms works well).
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    self.server("pane.send_keys", json!({"pane": pane, "keys": ["Enter"]}))
                        .await?;
                }
                Ok(r)
            }
            "pane.send_keys" => {
                self.server("pane.send_keys", pick(&p, &["pane", "keys"]))
                    .await
            }
            "pane.rename" => {
                self.server("pane.rename", pick(&p, &["pane", "name", "title"]))
                    .await
            }
            "pane.close" => self.server("pane.close", pick(&p, &["pane"])).await,
            "pane.focus" => self.server("pane.focus", pick(&p, &["pane"])).await,
            "agent.prompt" => {
                self.server("agent.prompt", pick(&p, &["target", "text"]))
                    .await
            }
            "agent.interrupt" => self.server("agent.interrupt", pick(&p, &["target"])).await,
            "agent.commands" | "agent.models" | "agent.queued" | "agent.send_now" => {
                req(&p, "target")?;
                self.server(method, pick(&p, &["target"])).await
            }
            "agent.set_model" => {
                req(&p, "target")?;
                req(&p, "model")?;
                self.server("agent.set_model", pick(&p, &["target", "model", "scope"]))
                    .await
            }
            "agent.harnesses" => self.server("agent.harnesses", json!({})).await,
            "agent.transcript" => {
                // Server pages natively for gateway clients: {turns:[{n, ts, items}], next_before}.
                req(&p, "target")?;
                self.server(
                    "agent.transcript",
                    pick(&p, &["target", "before", "limit", "image"]),
                )
                .await
            }
            "agent.start" => {
                let pane = if let Some(wt) = p.get("worktree") {
                    // A new worktree of the repository at `pane`, `workspace` or `cwd`, opened as
                    // its own workspace; the agent starts in its first pane.
                    let mut params = pick(wt, &["branch", "base", "name"]);
                    req(&params, "branch")?;
                    params["cwd"] = self.worktree_dir(&p).await?.into();
                    params["open"] = true.into();
                    let r = self.server("worktree.create", params).await?;
                    root_pane_id(&r, "worktree.create")?
                } else if let Some(nw) = p.get("new_workspace") {
                    // A new workspace in a folder on the host.
                    let mut params = pick(nw, &["cwd", "name"]);
                    // Path pickers show `~/…`; the host takes the folder as given.
                    let cwd = vk_handoff::expand_home(req(&params, "cwd")?);
                    params["cwd"] = cwd.to_string_lossy().into_owned().into();
                    let r = self.server("workspace.create", params).await?;
                    root_pane_id(&r, "workspace.create")?
                } else {
                    match s(&p, "pane") {
                        Some(pane) => pane.to_string(),
                        None => {
                            let t = self
                                .server("tab.create", pick(&p, &["workspace", "cwd"]))
                                .await?;
                            root_pane_id(&t, "tab.create")?
                        }
                    }
                };
                let mut params = pick(&p, &["harness", "prompt", "name"]);
                params["pane"] = pane.clone().into();
                let mut r = self.server("agent.start", params).await?;
                r["pane"] = pane.into();
                Ok(r)
            }
            "tab.create" => {
                let mut r = self
                    .server("tab.create", pick(&p, &["workspace", "cwd", "title"]))
                    .await?;
                // Spec 16 §7.4 shape: {tab, pane} (the server calls it root_pane).
                if let Some(rp) = r.get("root_pane").cloned() {
                    r["pane"] = rp;
                }
                Ok(r)
            }
            "interaction.list" => {
                let mut r = self
                    .server("interaction.list", pick(&p, &["status", "kind"]))
                    .await?;
                normalize(&mut r);
                if let Some(its) = r.get_mut("interactions").and_then(|v| v.as_array_mut()) {
                    for it in its.iter_mut() {
                        self.enrich(it).await;
                    }
                }
                Ok(r)
            }
            "interaction.get" => {
                Ok(json!({"interaction": self.interaction(req(&p, "interaction")?).await?}))
            }
            "interaction.answer" => {
                let id = req(&p, "interaction")?;
                if p.get("decision").is_none()
                    && p.get("choices").is_none()
                    && p.get("text").is_none()
                {
                    return Err(ApiError::invalid("decision, choices or text is required"));
                }
                self.answer_one(id, required_rev(&p)?, &p, &op_id, None)
                    .await
            }
            "interaction.cancel" => self.server(method, pick(&p, &["interaction"])).await,
            "interaction.answer_batch" => {
                let decision = req(&p, "decision")?;
                if !matches!(decision, "allow" | "deny") {
                    return Err(ApiError::invalid("batch decisions are allow or deny"));
                }
                let items = p
                    .get("items")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                if items.is_empty() || items.len() > 50 {
                    return Err(ApiError::invalid("1–50 items"));
                }
                // Re-validate the whole group before answering anything.
                let mut group: Option<String> = None;
                for item in &items {
                    let id = req(item, "interaction")?;
                    let it = self.interaction(id).await?;
                    let fp = fingerprint(&it);
                    let rev_ok = Some(required_rev(item)?)
                        == it.get("decision_rev").and_then(|v| v.as_u64());
                    if !batch_eligible(&it)
                        || fp.is_none()
                        || !rev_ok
                        || (group.is_some() && group != fp)
                    {
                        return Err(ApiError {
                            kind: "stale".into(),
                            message: "batch no longer valid; refresh".into(),
                            details: json!({"interaction": id}),
                        });
                    }
                    group = fp;
                }
                let mut results = Vec::new();
                for item in &items {
                    let id = req(item, "interaction")?;
                    let r = self
                        .answer_one(
                            id,
                            required_rev(item)?,
                            &json!({"decision": decision}),
                            &op_id,
                            group.as_deref(),
                        )
                        .await;
                    results.push(match r {
                        Ok(v) => json!({"interaction": id, "ok": true, "result": v}),
                        Err(e) => json!({"interaction": id, "ok": false, "error": e.to_json()}),
                    });
                }
                Ok(json!({"results": results}))
            }
            "git.status" => self.server("git.status", pick(&p, &["pane"])).await,
            "git.diff" => {
                self.server(
                    "git.diff",
                    pick(&p, &["pane", "file", "staged", "base", "range"]),
                )
                .await
            }
            "git.log" => {
                self.server("git.log", pick(&p, &["pane", "base", "limit"]))
                    .await
            }
            "fs.list" | "fs.read" => {
                req(&p, "pane")?;
                self.server(method, pick(&p, &["pane", "path", "as"])).await
            }
            "attention.list" => {
                let mut r = self
                    .server("attention.list", pick(&p, &["budget_ms", "effort"]))
                    .await?;
                normalize(&mut r);
                Ok(r)
            }
            "attention.update" => {
                self.server(
                    "attention.update",
                    pick_nullable(
                        &p,
                        &[
                            "key",
                            "seen",
                            "snooze_until_ms",
                            "pin",
                            "dismiss",
                            "item_rev",
                        ],
                    ),
                )
                .await
            }
            "task.review.get" | "task.check.list" => {
                self.server(method, pick(&p, &["task", "subject"])).await
            }
            "task.review.candidates" => self.server(method, pick(&p, &["task"])).await,
            "task.review.diff" => {
                self.server(method, pick(&p, &["task", "subject", "path", "max_bytes"]))
                    .await
            }
            "task.check.get" => self.server(method, pick(&p, &["check_run"])).await,
            "task.check.run" => {
                let mut params = pick(
                    &p,
                    &["task", "subject", "check", "definition_digest", "authorize"],
                );
                params["idempotency_key"] = format!("gw:{}:{op_id}", self.device.id).into();
                self.server(method, params).await
            }
            "preview.list" => {
                self.server(
                    method,
                    pick(&p, &["machine", "status", "all", "task", "pane"]),
                )
                .await
            }
            "preview.get" | "preview.url" | "preview.promote" | "preview.forget" => {
                req(&p, "preview")?;
                self.server(method, pick(&p, &["preview", "machine"])).await
            }
            "preview.status" => self.server(method, json!({})).await,
            // Limited devices are served by `limited_screenshot_list`/`_get` (see `dispatch`).
            "screenshot.list" => self.server(method, pick(&p, SCREENSHOT_LIST_PARAMS)).await,
            "screenshot.get" => {
                req(&p, "id")?;
                self.server(method, pick(&p, &["id", "inline", "thumb"]))
                    .await
            }
            "preview.open" => {
                self.server(
                    method,
                    pick(
                        &p,
                        &[
                            "preview", "url", "machine", "window", "split", "focus", "pane",
                        ],
                    ),
                )
                .await
            }
            "worktree.list" => {
                let cwd = self.worktree_dir(&p).await?;
                self.server(method, json!({"cwd": cwd})).await
            }
            // `{branch, base?, name?, open?}` in the repository at `pane`, `workspace` or `cwd`.
            "worktree.create" => {
                req(&p, "branch")?;
                let mut params = pick(&p, &["branch", "base", "name", "open"]);
                params["cwd"] = self.worktree_dir(&p).await?.into();
                self.server(method, params).await
            }
            // A workspace in a host folder (never a `command` or `layout`).
            "workspace.create" => {
                req(&p, "cwd")?;
                self.server(method, pick(&p, &["cwd", "name"])).await
            }
            "agent.turns" => {
                req(&p, "run")?;
                self.server(method, pick(&p, &["run", "after_seq", "limit"]))
                    .await
            }
            "assistant.status" => self.server(method, json!({})).await,
            "assistant.get" | "assistant.cancel" => {
                req(&p, "request")?;
                self.server(method, pick(&p, &["request"])).await
            }
            "assistant.generate" => {
                let op = req(&p, "operation")?;
                if !APP_ASSIST_OPS.contains(&op) {
                    return Err(ApiError::new(
                        "forbidden",
                        format!(
                            "the {op} operation is not available to apps (only {})",
                            APP_ASSIST_OPS.join(", ")
                        ),
                    ));
                }
                // No profile, remote sources or raw `inputs`: the host's defaults and consent
                // decide what is sent where.
                let mut params = pick(
                    &p,
                    &[
                        "operation",
                        "workspace",
                        "pane",
                        "run",
                        "interaction",
                        "turns",
                        "include_screen",
                        "priority",
                    ],
                );
                params["idempotency_key"] = format!("gw:{}:{op_id}", self.device.id).into();
                self.server(method, params).await
            }
            "assistant.confirm" => {
                req(&p, "request")?;
                req(&p, "preview_digest")?;
                self.server(method, pick(&p, &["request", "preview_digest"]))
                    .await
            }
            "desk.search" => {
                req(&p, "text")?;
                self.server(
                    method,
                    pick(
                        &p,
                        &[
                            "text", "repo", "harness", "since", "until", "session", "limit",
                            "sort", "fresh",
                        ],
                    ),
                )
                .await
                .map(|mut r| {
                    // Transcript excerpts leave the host: secrets are redacted (the server does
                    // the same for `search.query` hits of remote clients).
                    for h in r
                        .get_mut("hits")
                        .and_then(|v| v.as_array_mut())
                        .into_iter()
                        .flatten()
                    {
                        let red = h
                            .get("snippet")
                            .and_then(|v| v.as_str())
                            .map(|t| vk_redact::redact(t).to_string());
                        if let Some(red) = red {
                            h["snippet"] = red.into();
                        }
                    }
                    r
                })
            }
            "search.query" => {
                req(&p, "q")?;
                let mut params = pick(
                    &p,
                    &[
                        "q",
                        "pane",
                        "workspace",
                        "sources",
                        "since",
                        "limit",
                        "regex",
                        "context",
                    ],
                );
                // A limited device searches only what was shared (results are filtered again).
                if let Some(a) = Allowed::of(self.device) {
                    match (&a.pane, &a.workspace) {
                        (Some(pane), _) => params["pane"] = pane.clone().into(),
                        (None, Some(w)) => params["workspace"] = w.clone().into(),
                        (None, None) => {}
                    }
                }
                self.server(method, params).await
            }
            "sandbox.list" | "sandbox.status" | "browser.list" | "browser.status" => {
                self.server(method, json!({})).await
            }
            "browser.attach_screencast" => {
                let session = req(&p, "session")?;
                crate::screencast::attach(self.gw, &self.actor(), &self.device.id, session).await
            }
            "browser.detach_screencast" => {
                crate::screencast::detach(self.gw, &self.device.id, req(&p, "session")?).await
            }
            "browser.screencast_frame" => {
                req(&p, "session")?;
                crate::screencast::frame(
                    self.gw,
                    &self.device.id,
                    pick(&p, &["session", "after_seq", "wait_ms"]),
                )
                .await
            }
            "browser.annotations" => {
                self.server(method, pick(&p, &["pane", "session", "preview", "draft"]))
                    .await
            }
            "browser.annotate" => {
                self.server(method, pick(&p, &["pane", "session", "on"]))
                    .await
            }
            "browser.annotation_pick" => {
                self.server(method, pick(&p, &["pane", "session", "x", "y", "w", "h"]))
                    .await
            }
            "browser.annotation_add" => {
                if s(&p, "image_b64").is_some_and(|d| d.len() > 11 * 1024 * 1024) {
                    return Err(ApiError::new(
                        "too_large",
                        "pick images are limited to 8 MiB",
                    ));
                }
                self.server(
                    method,
                    pick(
                        &p,
                        &[
                            "target",
                            "url",
                            "title",
                            "viewport",
                            "kind",
                            "selector",
                            "role",
                            "name",
                            "text",
                            "html",
                            "rect",
                            "covers",
                            "image_b64",
                            "note",
                        ],
                    ),
                )
                .await
            }
            "browser.annotation_update" => {
                req(&p, "draft")?;
                self.server(method, pick(&p, &["draft", "n", "note", "page_note"]))
                    .await
            }
            "browser.annotation_remove" => {
                req(&p, "draft")?;
                self.server(method, pick(&p, &["draft", "n"])).await
            }
            "browser.annotations_clear" => {
                req(&p, "draft")?;
                self.server(method, pick(&p, &["draft"])).await
            }
            "browser.annotations_send" => {
                req(&p, "draft")?;
                // `force` ("send now") is the owner's; a review device goes through
                // `review.rs`, which forwards only `draft` (and the server refuses `force` with
                // an `author`).
                self.server(method, pick(&p, &["draft", "agent", "copy_only", "force"]))
                    .await
            }
            "browser.annotations_release" => {
                req(&p, "draft")?;
                self.server(method, pick(&p, &["draft", "agent", "force"]))
                    .await
            }
            "browser.annotations_discard" => {
                req(&p, "draft")?;
                self.server(method, pick(&p, &["draft"])).await
            }
            "browser.take_over" | "browser.release" => {
                let session = req(&p, "session")?;
                self.still_authorized()?;
                crate::screencast::control(
                    self.gw,
                    &self.actor(),
                    &self.device.id,
                    session,
                    method == "browser.take_over",
                )
                .await
            }
            "browser.preview_open" => {
                let preview = req(&p, "preview")?;
                let dim = |k: &str| {
                    p.get("viewport")
                        .and_then(|v| v.get(k))
                        .and_then(Value::as_u64)
                        .filter(|n| (1..=8192).contains(n))
                        .ok_or_else(|| ApiError::invalid(format!("viewport.{k} must be 1 to 8192")))
                };
                let (width, height) = (dim("width")?, dim("height")?);
                let dpr = p
                    .get("dpr")
                    .and_then(Value::as_f64)
                    .filter(|d| (0.5..=8.0).contains(d))
                    .ok_or_else(|| ApiError::invalid("dpr must be 0.5 to 8"))?;
                let mut params = json!({
                    "preview": preview,
                    "viewport": {"width": width, "height": height},
                    "dpr": dpr,
                    "mobile": true,
                });
                for k in ["machine", "dark"] {
                    if let Some(v) = p.get(k).filter(|v| !v.is_null()) {
                        params[k] = v.clone();
                    }
                }
                self.still_authorized()?;
                // Detached: a request cancelled by revocation or disconnect must not abandon a
                // session the host already opened. Once recorded, the opener's lease closes it.
                let (gw, actor, device) = (self.gw.clone(), self.actor(), self.device.id.clone());
                tokio::spawn(async move {
                    crate::screencast::preview_open(&gw, &actor, &device, params).await
                })
                .await
                .map_err(|_| ApiError::new("internal", "opening the preview failed"))?
            }
            "browser.session_close" => {
                let session = req(&p, "session")?;
                self.still_authorized()?;
                crate::screencast::close_session(self.gw, &self.actor(), &self.device.id, session)
                    .await
            }
            "browser.click" | "browser.type" | "browser.press" | "browser.navigate"
            | "browser.input" => {
                // Input goes to a session this device took over, so the agent is paused meanwhile.
                let session = req(&p, "session")?;
                if self.gw.screencasts.controller(session).as_deref()
                    != Some(self.device.id.as_str())
                {
                    return Err(ApiError::new(
                        "conflict",
                        "take over this browser session first (browser.take_over)",
                    ));
                }
                let keys: &[&str] = match method {
                    "browser.click" => &[
                        "session",
                        "selector",
                        "text",
                        "x",
                        "y",
                        "click_count",
                        "timeout_ms",
                    ],
                    "browser.type" => &[
                        "session",
                        "text",
                        "selector",
                        "clear",
                        "submit",
                        "timeout_ms",
                    ],
                    "browser.press" => &["session", "key"],
                    "browser.input" => &["session", "events"],
                    _ => &["session", "url", "path", "wait", "timeout_ms"],
                };
                self.server(method, pick(&p, keys)).await
            }
            "fs.browse" => self.server(method, pick(&p, &["path", "prefix"])).await,
            "repo.candidates" => {
                req(&p, "origin")?;
                self.server(method, pick(&p, &["origin"])).await
            }
            "inbox.peek" => {
                req(&p, "workspace")?;
                self.server(method, pick(&p, &["workspace"])).await
            }
            "inbox.publish" => {
                req(&p, "workspace")?;
                self.server(method, pick(&p, &["workspace", "room", "body", "reply_to"]))
                    .await
            }
            "mention.list" => {
                self.server(method, pick(&p, &["workspace", "unnamed"]))
                    .await
            }
            "mention.suggest" | "mention.clear" => {
                req(&p, "pane")?;
                self.server(method, pick(&p, &["pane"])).await
            }
            "mention.set" => {
                req(&p, "pane")?;
                self.server(method, pick(&p, &["pane", "name", "kind", "delivery"]))
                    .await
            }
            "tab.rename" => {
                req(&p, "tab")?;
                self.server(method, pick(&p, &["tab", "title"])).await
            }
            "tab.close" | "tab.focus" => {
                req(&p, "tab")?;
                self.server(method, pick(&p, &["tab"])).await
            }
            "attachment.put" => {
                let data = req(&p, "data_b64")?;
                if data.len() > 11 * 1024 * 1024 {
                    return Err(ApiError::new(
                        "too_large",
                        "attachments are limited to 8 MiB",
                    ));
                }
                self.server("image.upload", pick(&p, &["data_b64", "name", "mime"]))
                    .await
            }
            "notification.list" => {
                self.server("notification.list", pick(&p, &["unread_only", "limit"]))
                    .await
            }
            "notification.read" => {
                self.server("notification.read", pick(&p, &["notification", "all"]))
                    .await
            }
            "prefs.get" => {
                let host = self.gw.state.host_prefs().unwrap_or_default();
                Ok(json!({"device": self.device.prefs, "host": host}))
            }
            "prefs.set" => {
                if let Some(dp) = p.get("device") {
                    // Partial update: merge the given fields over the stored prefs.
                    let mut merged = serde_json::to_value(&self.device.prefs).unwrap_or_default();
                    if let (Some(m), Some(patch)) = (merged.as_object_mut(), dp.as_object()) {
                        for (k, v) in patch {
                            m.insert(k.clone(), v.clone());
                        }
                    }
                    let prefs: crate::state::DevicePrefs = serde_json::from_value(merged)
                        .map_err(|e| ApiError::invalid(e.to_string()))?;
                    self.gw
                        .update_device(&self.device.id, |d| d.prefs = prefs.clone())
                        .map_err(internal)?;
                }
                if let Some(h) = p.get("host") {
                    // Host-wide DND silences every device, so it needs full scope.
                    if self.device.scope < Scope::Full {
                        return Err(ApiError::new(
                            "forbidden",
                            "host-wide settings need full scope",
                        ));
                    }
                    let mut hp = self.gw.state.host_prefs().unwrap_or_default();
                    if let Some(u) = h.get("dnd_until").and_then(|v| v.as_u64()) {
                        hp.dnd_until = u;
                    }
                    self.gw.state.save_host_prefs(&hp).map_err(internal)?;
                }
                Ok(json!({}))
            }
            "relay.ticket" => {
                let (ticket, exp) = self.gw.device_ticket(self.device);
                Ok(json!({"ticket": ticket, "exp": exp}))
            }
            "push.subscribe" => {
                let sub: crate::push::Subscription =
                    serde_json::from_value(p.get("subscription").cloned().unwrap_or_default())
                        .map_err(|e| ApiError::invalid(e.to_string()))?;
                if crate::push::endpoint_allowed(&sub.endpoint, &self.gw.push.allowed).is_none() {
                    return Err(ApiError::invalid(
                        "push endpoint is not an allowed push service",
                    ));
                }
                let vapid = req(&p, "vapid_private")?.to_string();
                // The app's service worker closes notifications on a `clear` push (notify.rs).
                let supports_clear =
                    p.get("supports_clear").and_then(|v| v.as_bool()) == Some(true);
                crate::push::vapid_public(
                    &vk_e2e::b64::decode(&vapid).map_err(|_| ApiError::invalid("vapid_private"))?,
                )
                .map_err(|_| ApiError::invalid("vapid_private"))?;
                self.gw
                    .update_device(&self.device.id, |d| {
                        d.vapid_private = Some(vapid.clone());
                        d.supports_clear = supports_clear;
                        d.push.retain(|s| s.endpoint != sub.endpoint);
                        d.push.push(sub.clone());
                        if d.push.len() > 3 {
                            d.push.remove(0);
                        }
                    })
                    .map_err(internal)?;
                Ok(json!({}))
            }
            "push.unsubscribe" => {
                let endpoint = s(&p, "endpoint").map(str::to_string);
                self.gw
                    .update_device(&self.device.id, |d| match &endpoint {
                        Some(e) => d.push.retain(|s| &s.endpoint != e),
                        None => d.push.clear(),
                    })
                    .map_err(internal)?;
                Ok(json!({}))
            }
            "push.test" => {
                let n = self.gw.push_to(&self.device.id, &json!({"title": "Vibeke", "body": format!("Test from {}", self.gw.host_name), "tag": format!("vibeke:{}:test", self.gw.keys.host_id())}), "normal").await;
                Ok(json!({"sent": n}))
            }
            "devices.list" => devices_list_as(self.gw, self.device),
            "devices.revoke" => devices_revoke_as(self.gw, self.device, &p).await,
            "stt.transcribe" => crate::stt::transcribe(self.gw, &p).await,
            "share.create" => self.share_create(&p).await,
            m if m.starts_with("peer.") || m == "share.list" || m == "share.revoke" => {
                crate::peers::dispatch(self.gw, self.device, m, &p).await
            }
            // Outgoing jobs live in the server; this gateway's worker runs them.
            "handoff.send" => {
                req(&p, "peer")?;
                self.server(method, pick(&p, &["pane", "peer", "interrupt"]))
                    .await
            }
            "handoff.cancel" => {
                req(&p, "id")?;
                self.server(method, pick(&p, &["id"])).await
            }
            "handoff.jobs" | "handoff.peers" => self.server(method, json!({})).await,
            // Cloud sandboxes (spec 17). Params are allowlisted; the server redacts `token`
            // and this gateway never logs params (the audit entry records the method only).
            "cloud.providers" => self.server(method, pick(&p, &["verify"])).await,
            "cloud.auth.set" => {
                req(&p, "provider")?;
                req(&p, "token")?;
                self.server(method, pick(&p, &["provider", "token", "storage"]))
                    .await
            }
            "cloud.auth.import" => {
                req(&p, "provider")?;
                req(&p, "source")?;
                self.server(method, pick(&p, &["provider", "source", "storage"]))
                    .await
            }
            "cloud.auth.clear" => {
                req(&p, "provider")?;
                self.server(method, pick(&p, &["provider"])).await
            }
            "cloud.box.list" => {
                self.server(method, pick(&p, &["provider", "ownership", "refresh"]))
                    .await
            }
            "cloud.box.suspend" | "cloud.box.resume" | "cloud.box.forget" => {
                req(&p, "box")?;
                self.server(method, pick(&p, &["box"])).await
            }
            "cloud.box.adopt" => {
                req(&p, "box")?;
                self.server(method, pick(&p, &["box", "repo", "title"]))
                    .await
            }
            "cloud.box.checkpoint" => {
                req(&p, "box")?;
                self.server(method, pick(&p, &["box", "note"])).await
            }
            "cloud.box.destroy" => {
                req(&p, "box")?;
                self.server(method, pick(&p, &["box", "force"])).await
            }
            "cloud.prune" => {
                self.server(
                    method,
                    pick(&p, &["provider", "ownership", "boxes", "dry_run", "force"]),
                )
                .await
            }
            "cloud.move" => {
                self.server(
                    method,
                    pick(
                        &p,
                        &["pane", "run", "box", "to", "interrupt", "source_after"],
                    ),
                )
                .await
            }
            "cloud.jobs" => self.server(method, json!({})).await,
            "cloud.cancel" => {
                req(&p, "id")?;
                self.server(method, pick(&p, &["id"])).await
            }
            // Approved calls (09 §3.2): only the approval requests and standing grants, never
            // the elevation tokens and revocations `auth.list` also returns.
            "auth.list" => {
                let r = self.server(method, json!({})).await?;
                Ok(json!({
                    "approvals": r.get("approvals").cloned().unwrap_or_else(|| json!([])),
                    "grants": r.get("grants").cloned().unwrap_or_else(|| json!([])),
                }))
            }
            "auth.approve.decide" => {
                req(&p, "request")?;
                req(&p, "decision")?;
                self.server(method, pick(&p, &["request", "decision"]))
                    .await
            }
            // Delivery from another host.
            "handoff.offer" | "handoff.status" | "handoff.write" | "handoff.commit"
            | "handoff.discard" => {
                crate::handoff_peer::dispatch(self.gw, self.device, method, &p).await
            }
            // This host's own incoming handoffs (full-scope devices; the server decides).
            m if m.starts_with("handoff.") => {
                crate::handoff::dispatch(self.gw, self.device, m, &p).await
            }
            _ => Err(ApiError::new(
                "method_not_found",
                format!("unknown method {method}"),
            )),
        }
    }
}

/// `devices.list`, for the app API and the server bridge (`gateway.call`): `this` marks `device`.
pub fn devices_list_as(gw: &Arc<Gateway>, device: &Device) -> ApiResult {
    // Another process (`vibeke-gateway revoke`, a claim) may have changed the registry.
    let _ = gw.reload_devices();
    let me = &device.id;
    let list: Vec<Value> = gw
        .devices()
        .iter()
        .map(|d| json!({"id": d.id, "name": d.name, "platform": d.platform, "scope": d.scope, "paired_at": d.paired_at, "fingerprint": d.fingerprint(), "push": !d.push.is_empty(), "this": &d.id == me, "kind": d.kind, "expires_at": d.expires_at, "limit": d.limit, "peer": d.peer}))
        .collect();
    Ok(json!({"devices": list}))
}

/// `devices.revoke {device}`, for the app API and the server bridge. A device never revokes
/// itself here.
pub async fn devices_revoke_as(gw: &Arc<Gateway>, device: &Device, p: &Value) -> ApiResult {
    let id = req(p, "device")?;
    if id == device.id {
        return Err(ApiError::invalid(
            "a device cannot revoke itself here; use Forget host",
        ));
    }
    gw.revoke(id).await.map_err(internal)?;
    Ok(json!({}))
}

/// `share.create` for the server bridge (`gateway.call`): the same code as the app API.
pub async fn share_create_as(gw: &Arc<Gateway>, device: &Device, p: &Value) -> ApiResult {
    Call { gw, device }.share_create(p).await
}

/// Default and largest number of devices a GitHub share makes (spec 20 §2.2).
pub const GITHUB_USES: u32 = 20;

/// 16 random base32 characters (`a-z2-7`): a review's content origin label (spec 20 §3.5).
pub fn new_sid() -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let bytes = vk_e2e::keys::random_bytes::<10>();
    let mut bits: u64 = 0;
    let mut n = 0;
    let mut out = String::with_capacity(16);
    for b in bytes {
        bits = (bits << 8) | b as u64;
        n += 8;
        while n >= 5 {
            n -= 5;
            out.push(ALPHABET[((bits >> n) & 31) as usize] as char);
        }
    }
    out
}

/// An account error while creating a GitHub share. It never turns into a `link` share.
fn account_error(e: vk_account::Error, login: Option<&str>) -> ApiError {
    match e {
        vk_account::Error::UnknownUser => {
            let mut err = ApiError::new(
                "unknown_user",
                format!("GitHub has no user {}", login.unwrap_or("with that login")),
            );
            err.details = json!({"login": login});
            err
        }
        vk_account::Error::LoginRequired | vk_account::Error::Unauthorized => ApiError::new(
            "account_required",
            "this host is not signed in to its account server (run: vibeke login)",
        ),
        e => ApiError::unavailable(format!("account server: {e}")),
    }
}

/// The GitHub side of a share: what it parsed from `github` and `teams`, and who created it.
struct GithubAllow {
    ids: Vec<crate::state::GithubId>,
    any: bool,
    teams: Vec<crate::state::TeamRef>,
    owner: Option<String>,
}

/// Most teams one link may name (spec 20 §2.5).
pub const MAX_TEAMS: usize = 50;

/// The `teams: [id | name]` parameter: `None` when absent. An empty list, or one with
/// something other than non-empty strings, is refused.
pub(crate) fn teams_param(p: &Value) -> Result<Option<Vec<String>>, ApiError> {
    const MSG: &str = "teams is a list of team names or ids";
    match p.get("teams") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(a)) => {
            let list = a
                .iter()
                .map(|v| v.as_str().map(str::trim).filter(|t| !t.is_empty()))
                .collect::<Option<Vec<&str>>>()
                .ok_or_else(|| ApiError::invalid(MSG))?;
            if list.is_empty() {
                return Err(ApiError::invalid(
                    "the teams list is empty: name at least one team",
                ));
            }
            if list.len() > MAX_TEAMS {
                return Err(ApiError::invalid(format!(
                    "at most {MAX_TEAMS} teams per link"
                )));
            }
            Ok(Some(list.into_iter().map(str::to_string).collect()))
        }
        Some(_) => Err(ApiError::invalid(MSG)),
    }
}

/// Match team names or ids against the host account's own teams (spec 20 §2.5): an id matches
/// exactly (any case), a name without case. A team the account is not in is `unknown_team`
/// (with `details.team`); a name several of its teams share is `invalid_params`. The result
/// names each team once, by id, with its current name for display.
pub(crate) fn pick_teams(
    given: &[String],
    mine: &[vk_account::Team],
) -> Result<Vec<crate::state::TeamRef>, ApiError> {
    let mut out: Vec<crate::state::TeamRef> = Vec::new();
    for g in given {
        let lower = g.to_ascii_lowercase();
        let hits: Vec<&vk_account::Team> = if vk_account::teams::valid_team_id(&lower) {
            mine.iter().filter(|t| t.id == lower).collect()
        } else {
            mine.iter()
                .filter(|t| t.name.trim().eq_ignore_ascii_case(g))
                .collect()
        };
        let team = match hits.as_slice() {
            [t] => *t,
            [] => {
                let mut e = ApiError::new(
                    "unknown_team",
                    format!(
                        "you are not in a team called {}: create or join it on your account page",
                        crate::pair::sanitize_label(g, 64)
                    ),
                );
                e.details = json!({"team": crate::pair::sanitize_label(g, 64)});
                return Err(e);
            }
            _ => {
                return Err(ApiError::invalid(format!(
                    "several of your teams are called {}: name the one you mean by its id",
                    crate::pair::sanitize_label(g, 64)
                )));
            }
        };
        if !out.iter().any(|t| t.id == team.id) {
            out.push(crate::state::TeamRef {
                id: team.id.clone(),
                name: crate::pair::sanitize_label(&team.name, 64),
            });
        }
    }
    Ok(out)
}

/// The refusal when a GitHub link names nobody and the account page lists nobody either.
pub(crate) fn nobody_to_share_with(server: &str) -> ApiError {
    ApiError::invalid(format!(
        "nobody is on your sharing list yet: add people or tick a team at {}/account, or name them with --github or --team",
        server.trim_end_matches('/')
    ))
}

/// Most people a default (account page) list may hold: the account server's own limit.
pub const MAX_DEFAULT_PEOPLE: usize = 200;

/// The `github: [login] | ["*"]` parameter: `None` when absent. Anything else that is not a
/// non-empty list of non-empty strings (at most 100, `*` alone) is refused, so a malformed
/// request never falls back to the account's whole list.
pub(crate) fn github_param(p: &Value) -> Result<Option<Vec<String>>, ApiError> {
    const MSG: &str = "github is a list of GitHub logins";
    let logins = match p.get("github") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| v.as_str().map(str::trim).filter(|l| !l.is_empty()))
            .collect::<Option<Vec<&str>>>()
            .ok_or_else(|| ApiError::invalid(MSG))?,
        Some(_) => return Err(ApiError::invalid(MSG)),
    };
    if logins.is_empty() {
        return Err(ApiError::invalid(
            "the github list is empty: name at least one account, or [\"*\"] for any",
        ));
    }
    if logins.len() > 100 {
        return Err(ApiError::invalid("at most 100 GitHub accounts per share"));
    }
    if logins.len() > 1 && logins.contains(&"*") {
        return Err(ApiError::invalid("\"*\" (any GitHub account) stands alone"));
    }
    Ok(Some(logins.into_iter().map(str::to_string).collect()))
}

impl Call<'_> {
    /// `github: [login] | ["*"]` resolved to ids through the account server (spec 20 §2.2), and
    /// `teams: [id | name]` resolved against the host account's teams (§2.5). Without either,
    /// the people and teams of the account page (`<server>/account`). Fails closed: an empty
    /// list, no account server, a host that is not signed in, an unknown login or team is an
    /// error, never a `link` share.
    async fn resolve_github(&self, p: &Value) -> Result<GithubAllow, ApiError> {
        let teams = teams_param(p)?;
        let given_owned = github_param(p)?;
        let given: Option<Vec<&str>> = given_owned
            .as_ref()
            .map(|v| v.iter().map(String::as_str).collect());
        let any = given.as_deref() == Some(&["*"][..]);
        if any && teams.is_some() {
            return Err(ApiError::invalid(
                "\"*\" (any GitHub account) already includes every team",
            ));
        }
        let server = crate::account::account_server(&self.gw.cfg);
        let acct = crate::account::account(&server, &self.gw.state.dir)
            .map_err(|e| ApiError::unavailable(format!("account server: {e:#}")))?;
        let a2 = acct.clone();
        let cred = tokio::task::spawn_blocking(move || a2.credential())
            .await
            .map_err(|_| ApiError::unavailable("reading the account credential failed"))?
            .map_err(|e| account_error(e, None))?;
        let Some(cred) = cred else {
            return Err(account_error(vk_account::Error::LoginRequired, None));
        };
        let mut ids: Vec<crate::state::GithubId> = Vec::new();
        let mut add = |id: u64, login: String| {
            if !ids.iter().any(|g| g.id == id) {
                ids.push(crate::state::GithubId { id, login });
            }
        };
        let mut picked: Vec<crate::state::TeamRef> = Vec::new();
        match (given, &teams) {
            (Some(_), _) if any => {}
            (Some(logins), _) => {
                for login in logins {
                    let u = acct
                        .github_user(login)
                        .await
                        .map_err(|e| account_error(e, Some(login)))?;
                    add(u.id, u.login);
                }
            }
            (None, Some(_)) => {}
            (None, None) => {
                let sharing = acct.sharing().await.map_err(|e| account_error(e, None))?;
                if sharing.people.is_empty() && sharing.teams.is_empty() {
                    return Err(nobody_to_share_with(&server));
                }
                if sharing.people.len() > MAX_DEFAULT_PEOPLE {
                    return Err(ApiError::invalid(format!(
                        "your sharing list has more than {MAX_DEFAULT_PEOPLE} people"
                    )));
                }
                for u in sharing.people {
                    add(u.id, u.login);
                }
                picked = sharing
                    .teams
                    .into_iter()
                    .take(MAX_TEAMS)
                    .map(|t| crate::state::TeamRef {
                        name: crate::pair::sanitize_label(&t.name, 64),
                        id: t.id,
                    })
                    .collect();
            }
        }
        if let Some(names) = &teams {
            let mine = acct.teams().await.map_err(|e| account_error(e, None))?;
            picked = pick_teams(names, &mine)?;
        }
        Ok(GithubAllow {
            ids,
            any,
            teams: picked,
            owner: Some(cred.login),
        })
    }

    /// The preview a review share opens, resolved on the server: `(review, url)`.
    async fn resolve_preview(
        &self,
        preview: &str,
    ) -> Result<(crate::state::Review, Value), ApiError> {
        let r = self
            .gw
            .server
            .call("preview.get", json!({"preview": preview}))
            .await?;
        let pv = r.get("preview").cloned().unwrap_or(Value::Null);
        let id = s(&pv, "id")
            .filter(|v| !v.is_empty())
            .ok_or_else(|| ApiError::new("not_found", format!("no preview {preview}")))?
            .to_string();
        // Review routing works on this host's previews only; a preview on another machine
        // (`devbox/v4`) would lose its machine on every later call.
        let here = self
            .gw
            .server
            .info
            .lock()
            .unwrap()
            .get("machine")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let machine = s(&pv, "machine").unwrap_or_default();
        if preview.contains('/') || !(machine.is_empty() || machine == "local" || machine == here) {
            return Err(ApiError::new(
                "unsupported",
                "design review links work for previews on this host only",
            ));
        }
        let pane = s(&pv, "pane").map(str::to_string);
        let workspace = match &pane {
            Some(pane) => self
                .gw
                .server
                .call("pane.get", json!({"pane": pane}))
                .await
                .ok()
                .and_then(|r| {
                    r.pointer("/pane/workspace")
                        .and_then(|w| w.as_str())
                        .map(str::to_string)
                }),
            None => None,
        };
        Ok((
            crate::state::Review {
                preview: id,
                sid: new_sid(),
                notes: String::new(),
                handle: s(&pv, "handle").map(str::to_string),
                label: s(&pv, "label").map(str::to_string),
                pane,
                workspace,
                owner: None,
            },
            pv.get("url").cloned().unwrap_or(Value::Null),
        ))
    }

    async fn share_create(&self, p: &Value) -> ApiResult {
        let kind = s(p, "kind").unwrap_or("share");
        let (scope, default_ttl) = match kind {
            "share" => (
                match s(p, "scope").unwrap_or("view") {
                    "view" => Scope::View,
                    "approve" => Scope::Approve,
                    // Control: type into and prompt the shared pane(s), still limited to them.
                    "full" | "control" => Scope::Full,
                    _ => return Err(ApiError::invalid("a share is view, approve or full")),
                },
                2 * 3600,
            ),
            // A review reaches one preview through its own allow-list (review.rs).
            "review" => (Scope::View, 24 * 3600),
            "handoff" => (Scope::Full, 24 * 3600),
            _ => return Err(ApiError::invalid("kind is share, review or handoff")),
        };
        let access = match (kind, s(p, "access")) {
            (_, Some(a)) if a != "link" && a != "github" => {
                return Err(ApiError::invalid("access is link or github"));
            }
            ("review", None) => {
                return Err(ApiError::invalid(
                    "a review share needs access: link or github",
                ));
            }
            ("handoff", Some("github")) => {
                return Err(ApiError::invalid(
                    "a handoff invitation is opened by a host: use access link",
                ));
            }
            (_, a) => a.unwrap_or("link"),
        };
        let github_access = access == "github";
        let uses = match p.get("uses") {
            None | Some(Value::Null) if github_access => GITHUB_USES,
            None | Some(Value::Null) => 1,
            Some(v) => {
                v.as_u64()
                    .filter(|n| (1..=crate::pair::MAX_USES as u64).contains(n))
                    .ok_or_else(|| ApiError::invalid("uses is 1 to 100"))? as u32
            }
        };
        if !github_access && !matches!(p.get("teams"), None | Some(Value::Null)) {
            return Err(ApiError::invalid("teams is for access github"));
        }
        if !github_access && uses != 1 {
            return Err(ApiError::invalid(
                "a link share opens once; use access github for more uses",
            ));
        }
        let notes = match (kind, s(p, "notes")) {
            ("review", None) if github_access => "direct",
            ("review", None) => "held",
            ("review", Some(n @ ("direct" | "held"))) => n,
            ("review", Some(_)) => return Err(ApiError::invalid("notes is direct or held")),
            (_, Some(_)) => return Err(ApiError::invalid("notes is for review shares")),
            (_, None) => "",
        };
        let preview = s(p, "preview").filter(|v| !v.is_empty());
        if kind != "review" && preview.is_some() {
            return Err(ApiError::invalid("preview is for review shares"));
        }
        let ttl_s = p
            .get("ttl_s")
            .and_then(|v| v.as_u64())
            .unwrap_or(default_ttl)
            .clamp(60, 7 * 24 * 3600);
        let limit = match (kind, s(p, "workspace"), s(p, "pane")) {
            ("review", None, None) => None,
            ("review", _, _) => {
                return Err(ApiError::invalid(
                    "a review shares one preview, not a pane or workspace",
                ));
            }
            ("share", None, None) => {
                return Err(ApiError::invalid("share a workspace or a pane"));
            }
            (_, None, None) => None,
            (_, w, pane) => Some(crate::state::Limit {
                workspace: w.map(str::to_string),
                pane: pane.map(str::to_string),
                preview: None,
            }),
        };
        // Everything that can refuse runs before the invitation is written.
        let relay = self
            .gw
            .cfg
            .relay
            .clone()
            .ok_or_else(|| ApiError::unavailable("no relay configured"))?;
        let app = self.gw.cfg.app_url.clone().ok_or_else(|| {
            ApiError::unavailable(
                "no app origin configured on this host (vibeke-gateway run --app-url …)",
            )
        })?;
        let (review, preview_url) = match (kind, preview) {
            ("review", None) => return Err(ApiError::invalid("preview is required")),
            ("review", Some(pv)) => {
                let (r, url) = self.resolve_preview(pv).await?;
                (Some(r), url)
            }
            _ => (None, Value::Null),
        };
        let allow = if github_access {
            Some(self.resolve_github(p).await?)
        } else {
            None
        };
        let review = review.map(|mut r| {
            r.notes = notes.to_string();
            r.owner = allow.as_ref().and_then(|a| a.owner.clone());
            r
        });
        let limit = match &review {
            Some(r) => Some(crate::state::Limit {
                workspace: None,
                pane: None,
                preview: Some(r.preview.clone()),
            }),
            None => limit,
        };
        let until = now_s() + ttl_s;
        let label = s(p, "label").or(s(p, "name")).map(str::to_string);
        let spec = crate::state::ShareSpec {
            kind: kind.into(),
            ttl_s,
            until,
            limit,
            label,
            owner: None,
            access: github_access.then(|| "github".to_string()),
            github: allow.as_ref().map(|a| a.ids.clone()).unwrap_or_default(),
            github_any: allow.as_ref().is_some_and(|a| a.any),
            teams: allow.as_ref().map(|a| a.teams.clone()).unwrap_or_default(),
            review: review.clone(),
        };
        // A GitHub link stays open as long as the share; a plain link for 15 minutes.
        let open = if github_access {
            Duration::from_secs(ttl_s)
        } else {
            Duration::from_secs(15 * 60)
        };
        let (pairing, mut link) = crate::pair::create_invitation(
            &self.gw.state,
            &relay,
            &self.gw.host_name,
            scope,
            true,
            open,
            Some(spec),
            uses,
        )
        .map_err(internal)?;
        // The browser signs in with GitHub at this host's account server, whose keys the host
        // checks the attestation with (spec 20 §2.3).
        if github_access && let Some(sh) = link.share.as_mut() {
            sh["account"] = json!(crate::account::account_server(&self.gw.cfg));
        }
        self.gw.state.audit(&json!({"ts": now_s(), "event": "share.created", "by": self.device.id, "kind": kind, "pid": pairing.pid,
                                    "access": access, "uses": uses}));
        let url = if review.is_some() {
            link.to_review_url(&app)
        } else {
            link.to_url(&app)
        };
        let mut out = json!({"link": url, "pid": pairing.pid, "open_by": pairing.exp, "expires_at": until,
                             "expires_after_s": ttl_s, "access": access, "uses": uses});
        if let Some(a) = &allow {
            out["github"] = if a.any { json!("*") } else { json!(a.ids) };
            out["teams"] = json!(a.teams);
        }
        if let Some(r) = &review {
            out["preview"] =
                json!({"id": r.preview, "handle": r.handle, "label": r.label, "url": preview_url});
            out["sid"] = json!(r.sid);
            out["notes"] = json!(r.notes);
        }
        Ok(out)
    }
}

fn stale(it: &Value) -> ApiError {
    ApiError {
        kind: "stale".into(),
        message: "interaction changed; refresh and decide again".into(),
        details: json!({"interaction": it}),
    }
}

/// The first pane's id of a `tab.create`, `workspace.create` or `worktree.create {open}` result.
fn root_pane_id(r: &Value, method: &str) -> Result<String, ApiError> {
    r.get("root_pane")
        .and_then(|r| r.get("id").or(Some(r)))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| ApiError::new("internal", format!("{method} returned no root pane")))
}

/// What a sandbox boundary request (`sandbox.request`, sandbox_boundary.rs) asks for, from the
/// interaction the server opened: `{kind: push|copy_out, pane, remote?, branch?, path?}`.
pub fn boundary_of(it: &Value) -> Option<Value> {
    if it.pointer("/action/tool").and_then(|t| t.as_str()) != Some("boundary") {
        return None;
    }
    // `native_ref` is `boundary:<kind>:<box>`.
    let kind = s(it, "native_ref")?
        .strip_prefix("boundary:")?
        .split(':')
        .next()?
        .to_string();
    let mut b = json!({"kind": kind, "pane": it.get("pane").cloned().unwrap_or(Value::Null)});
    match kind.as_str() {
        "push" => {
            // The summary is `git push <remote> <branch> (from the host, hooks off)`.
            let summary = it
                .pointer("/action/summary")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let mut w = summary
                .strip_prefix("git push ")
                .unwrap_or("")
                .split_whitespace();
            if let (Some(remote), Some(branch)) = (w.next(), w.next()) {
                b["remote"] = remote.into();
                b["branch"] = branch.into();
            }
        }
        "copy_out" => {
            if let Some(path) = it.pointer("/action/paths/0") {
                b["path"] = path.clone();
            }
        }
        _ => {}
    }
    Some(b)
}

fn required_rev(p: &Value) -> Result<u64, ApiError> {
    p.get("decision_rev")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| ApiError::invalid("decision_rev is required (the revision you decided on)"))
}

/// The tab whose layout contains `pane` (searched textually in the layout JSON).
fn snap_tab_of(pane: &str, tabs: &[Value]) -> Option<String> {
    tabs.iter()
        .find(|t| {
            t.get("layout")
                .is_some_and(|l| l.to_string().contains(&format!("\"{pane}\"")))
        })
        .and_then(|t| s(t, "id").map(str::to_string))
}

pub fn internal(e: anyhow::Error) -> ApiError {
    ApiError::new("internal", e.to_string())
}

/// Nearest ancestor containing `.git` (cheap, no subprocess).
pub fn repo_root(cwd: &str) -> String {
    let mut p = std::path::Path::new(cwd);
    loop {
        if p.join(".git").exists() {
            return p.display().to_string();
        }
        match p.parent() {
            Some(parent) => p = parent,
            None => return cwd.to_string(),
        }
    }
}

/// Per-device operation cache (spec 16 §7.3).
type OpKey = (String, String);

enum Slot {
    Running(tokio::sync::watch::Receiver<Option<ApiResult>>),
    Done(ApiResult),
}

/// Per-device operation ids (spec 16 §7.3): the first request with an `op_id` reserves it; a
/// concurrent or later duplicate (same method + params) gets the same result without running
/// again; reuse with different params is refused.
#[derive(Default)]
pub struct Ops {
    map: std::sync::Mutex<std::collections::HashMap<OpKey, (blake3::Hash, Slot, Instant)>>,
}

pub enum OpCheck<'a> {
    New(OpGuard<'a>),
    Wait(tokio::sync::watch::Receiver<Option<ApiResult>>),
    Done(ApiResult),
    Conflict,
}

pub struct OpGuard<'a> {
    ops: &'a Ops,
    key: OpKey,
    tx: tokio::sync::watch::Sender<Option<ApiResult>>,
    done: bool,
}

impl OpGuard<'_> {
    pub fn complete(mut self, r: &ApiResult) {
        let mut m = self.ops.map.lock().unwrap();
        if let Some(e) = m.get_mut(&self.key) {
            e.1 = Slot::Done(r.clone());
            e.2 = Instant::now();
        }
        drop(m);
        let _ = self.tx.send(Some(r.clone()));
        self.done = true;
    }
}

impl Drop for OpGuard<'_> {
    fn drop(&mut self) {
        if !self.done {
            // Cancelled mid-flight: the call may already have reached the server, so keep a
            // tombstone. A retry with this op_id learns the outcome is unknown instead of running
            // again (spec 16 §1.7).
            let unknown: ApiResult = Err(ApiError::new(
                "outcome_unknown",
                "the earlier attempt was interrupted; refresh to see whether it happened",
            ));
            if let Some(e) = self.ops.map.lock().unwrap().get_mut(&self.key) {
                e.1 = Slot::Done(unknown.clone());
                e.2 = Instant::now();
            }
            let _ = self.tx.send(Some(unknown));
        }
    }
}

impl Ops {
    pub fn reserve(&self, device: &str, op_id: &str, method: &str, params: &Value) -> OpCheck<'_> {
        let h = hash_params(method, params);
        let key: OpKey = (device.into(), op_id.into());
        let mut m = self.map.lock().unwrap();
        m.retain(|_, (_, slot, t)| {
            matches!(slot, Slot::Running(_)) || t.elapsed() < Duration::from_secs(600)
        });
        match m.get(&key) {
            Some((eh, _, _)) if *eh != h => OpCheck::Conflict,
            Some((_, Slot::Done(r), _)) => OpCheck::Done(r.clone()),
            Some((_, Slot::Running(rx), _)) => OpCheck::Wait(rx.clone()),
            None => {
                let (tx, rx) = tokio::sync::watch::channel(None);
                m.insert(key.clone(), (h, Slot::Running(rx), Instant::now()));
                OpCheck::New(OpGuard {
                    ops: self,
                    key,
                    tx,
                    done: false,
                })
            }
        }
    }
}

fn hash_params(method: &str, p: &Value) -> blake3::Hash {
    let mut p = p.clone();
    if let Some(m) = p.as_object_mut() {
        m.remove("op_id");
    }
    blake3::hash(format!("{method}\u{0}{p}").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_enums() {
        let mut v = json!({"kind": "PlanReview", "status": "Open", "title": "Approval", "action": {"risk": "High"},
                           "execution": {"value": "RateLimited"}, "delivery": "DeliveryUnknown"});
        normalize(&mut v);
        assert_eq!(v["kind"], "plan_review");
        assert_eq!(v["status"], "open");
        assert_eq!(v["title"], "Approval");
        assert_eq!(v["action"]["risk"], "high");
        assert_eq!(v["execution"]["value"], "rate_limited");
        assert_eq!(v["delivery"], "delivery_unknown");
    }

    #[test]
    fn batch_rules() {
        let it = json!({"kind": "approval", "status": "open", "answerable": true, "harness": "codex", "repo_root": "/r",
                        "action": {"tool": "Bash", "command": "pnpm  test", "risk": "low"}});
        assert!(batch_eligible(&it));
        let mut other = it.clone();
        other["action"]["command"] = "pnpm  test".into();
        assert_eq!(fingerprint(&it), fingerprint(&other));
        // Whitespace is meaningful to a shell: never merge these (Codex review P1-9).
        let mut a1 = it.clone();
        a1["action"]["command"] = "echo harmless rm notes.txt".into();
        let mut a2 = it.clone();
        a2["action"]["command"] = "echo harmless\nrm notes.txt".into();
        assert_ne!(fingerprint(&a1), fingerprint(&a2));
        other["repo_root"] = "/s".into();
        assert_ne!(fingerprint(&it), fingerprint(&other));
        let mut high = it.clone();
        high["action"]["risk"] = "high".into();
        assert!(!batch_eligible(&high));
        let mut unknown = it.clone();
        unknown["action"]["risk"] = "unknown".into();
        assert!(!batch_eligible(&unknown));
    }

    #[test]
    fn scopes() {
        assert_eq!(required_scope("inbox.peek"), Some(Scope::View));
        assert_eq!(required_scope("inbox.publish"), Some(Scope::Full));
        assert!(!is_mutating("inbox.peek"));
        assert!(is_mutating("inbox.publish"));
        for m in ["inbox.peek", "inbox.publish"] {
            assert!(!kind_allows("share", m));
            assert!(host_wide(m));
        }
        for m in [
            "inbox.reserve",
            "inbox.renew",
            "inbox.release",
            "inbox.share",
        ] {
            assert_eq!(required_scope(m), None);
        }
        assert_eq!(required_scope("dashboard.get"), Some(Scope::View));
        assert_eq!(required_scope("interaction.answer"), Some(Scope::Approve));
        assert_eq!(required_scope("agent.prompt"), Some(Scope::Full));
        assert_eq!(required_scope("agent.commands"), Some(Scope::View));
        assert_eq!(required_scope("agent.models"), Some(Scope::View));
        assert_eq!(required_scope("agent.set_model"), Some(Scope::Full));
        assert!(is_mutating("agent.set_model"));
        assert!(!is_mutating("agent.models") && !is_mutating("agent.commands"));
        assert_eq!(required_scope("agent.queued"), Some(Scope::View));
        assert_eq!(required_scope("agent.send_now"), Some(Scope::Full));
        assert!(!is_mutating("agent.queued") && is_mutating("agent.send_now"));
        assert_eq!(required_scope("pane.send_keys"), Some(Scope::Full));
        assert_eq!(required_scope("server.stop"), None);
        assert!(is_mutating("interaction.answer"));
        assert!(!is_mutating("pane.read"));
        // Every device kind may renew its relay ticket; it changes nothing.
        assert_eq!(required_scope("relay.ticket"), Some(Scope::View));
        assert!(!is_mutating("relay.ticket"));
        for kind in ["device", "share", "peer"] {
            assert!(kind_allows(kind, "relay.ticket"), "{kind}");
        }
    }

    #[test]
    fn ops_bind_params() {
        let ops = Ops::default();
        let p = json!({"op_id": "1", "x": 1});
        let OpCheck::New(g) = ops.reserve("d", "1", "m", &p) else {
            panic!("expected new")
        };
        // A concurrent duplicate waits instead of running.
        assert!(matches!(ops.reserve("d", "1", "m", &p), OpCheck::Wait(_)));
        g.complete(&Ok(json!({"ok": true})));
        assert!(matches!(
            ops.reserve("d", "1", "m", &p),
            OpCheck::Done(Ok(_))
        ));
        assert!(matches!(
            ops.reserve("d", "1", "m", &json!({"op_id": "1", "x": 2})),
            OpCheck::Conflict
        ));
        // Same params under another method is a different operation.
        assert!(matches!(
            ops.reserve("d", "1", "other", &p),
            OpCheck::Conflict
        ));
        // A dropped (interrupted) reservation becomes "outcome unknown", never a second run.
        drop(ops.reserve("d", "2", "m", &p));
        assert!(
            matches!(ops.reserve("d", "2", "m", &p), OpCheck::Done(Err(e)) if e.kind == "outcome_unknown")
        );
    }
}

#[cfg(test)]
mod share_tests {
    use super::*;

    #[test]
    fn limits_filter_snapshot_and_events() {
        let a = Allowed {
            workspace: Some("w1".into()),
            pane: None,
        };
        let mut snap = json!({
            "workspaces": [{"id": "w1"}, {"id": "w2"}],
            "tabs": [{"id": "t1", "workspace": "w1"}, {"id": "t2", "workspace": "w2"}],
            "panes": [{"id": "p1", "workspace": "w1"}, {"id": "p2", "workspace": "w2"}],
            "runs": [{"id": "r1", "pane": "p1"}, {"id": "r2", "pane": "p2"}],
            "interactions": [{"id": "i1", "pane": "p1"}, {"id": "i2", "pane": "p2"}],
            "tasks": [{"id": "x"}]
        });
        Call::filter_snapshot(&a, &mut snap);
        assert_eq!(snap["workspaces"], json!([{"id": "w1"}]));
        assert_eq!(snap["panes"].as_array().unwrap().len(), 1);
        assert_eq!(snap["runs"], json!([{"id": "r1", "pane": "p1"}]));
        assert_eq!(snap["interactions"], json!([{"id": "i1", "pane": "p1"}]));
        assert_eq!(snap["tasks"], json!([]));
        assert!(a.subject_ok(&json!({"pane": "p1", "workspace": "w1"})));
        assert!(!a.subject_ok(&json!({"pane": "p2", "workspace": "w2"})));
        assert!(
            !a.subject_ok(&json!({"interaction": "i9"})),
            "events without a scope subject are hidden"
        );

        let only_pane = Allowed {
            workspace: None,
            pane: Some("p2".into()),
        };
        assert!(only_pane.pane_ok("p2", Some("w2")));
        assert!(!only_pane.pane_ok("p1", Some("w2")));
    }

    #[test]
    fn device_kinds() {
        // The retired courier kind gets nothing.
        assert!(!kind_allows("handoff", "handoff.write"));
        assert!(!kind_allows("handoff", "hello"));
        assert!(!kind_allows("share", "devices.revoke"));
        assert!(!kind_allows("share", "share.create"));
        assert!(!kind_allows("share", "handoff.status"));
        assert!(kind_allows("share", "pane.read"));
        for m in [
            "handoff.export",
            "handoff.read",
            "handoff.begin",
            "handoff.finish",
        ] {
            assert_eq!(required_scope(m), None, "{m}");
        }
        // Peers (another host) only deliver handoffs.
        for m in [
            "hello",
            "ping",
            "handoff.offer",
            "handoff.status",
            "handoff.write",
            "handoff.commit",
            "handoff.discard",
        ] {
            assert!(kind_allows("peer", m), "{m}");
        }
        for m in [
            "devices.list",
            "dashboard.get",
            "events.subscribe",
            "handoff.accept",
            "handoff.send",
            "peer.invite",
            "share.list",
            "pane.send_text",
        ] {
            assert!(!kind_allows("peer", m), "{m}");
        }
        for m in [
            "peer.invite",
            "peer.redeem",
            "peer.list",
            "peer.remove",
            "share.list",
            "share.revoke",
        ] {
            assert_eq!(required_scope(m), Some(Scope::Full), "{m}");
            assert!(
                !kind_allows("share", m) && !kind_allows("handoff", m),
                "{m}"
            );
            assert!(kind_allows("device", m), "{m}");
        }
        // Outgoing jobs: the owner's apps only.
        for m in [
            "handoff.send",
            "handoff.jobs",
            "handoff.cancel",
            "handoff.peers",
        ] {
            assert_eq!(required_scope(m), Some(Scope::Full), "{m}");
            assert!(
                !kind_allows("peer", m) && !kind_allows("handoff", m) && !kind_allows("share", m),
                "{m}"
            );
            assert!(kind_allows("device", m), "{m}");
        }
        // Cloud sandboxes: Full scope, never for shares, peers or limited devices.
        for m in [
            "cloud.providers",
            "cloud.auth.set",
            "cloud.auth.import",
            "cloud.auth.clear",
            "cloud.box.list",
            "cloud.box.suspend",
            "cloud.box.resume",
            "cloud.box.checkpoint",
            "cloud.box.destroy",
            "cloud.box.adopt",
            "cloud.box.forget",
            "cloud.prune",
            "cloud.move",
            "cloud.jobs",
            "cloud.cancel",
        ] {
            assert_eq!(required_scope(m), Some(Scope::Full), "{m}");
            assert!(host_wide(m), "{m}");
            assert!(!kind_allows("share", m) && !kind_allows("peer", m), "{m}");
            assert!(kind_allows("device", m), "{m}");
        }
        assert!(is_mutating("cloud.auth.set") && is_mutating("cloud.move"));
        assert!(!is_mutating("cloud.box.list") && !is_mutating("cloud.jobs"));
        assert!(is_mutating("handoff.send") && is_mutating("handoff.cancel"));
        assert!(is_mutating("handoff.offer") && is_mutating("handoff.commit"));
        assert!(!is_mutating("handoff.jobs") && !is_mutating("handoff.status"));
        assert!(is_mutating("peer.redeem") && is_mutating("share.revoke"));
        // Approved calls: the owner's full-scope apps decide; share devices never see them.
        for m in ["auth.list", "auth.approve.decide"] {
            assert_eq!(required_scope(m), Some(Scope::Full), "{m}");
            assert!(!kind_allows("share", m) && !kind_allows("peer", m), "{m}");
            assert!(kind_allows("device", m), "{m}");
        }
        assert!(is_mutating("auth.approve.decide") && !is_mutating("auth.list"));
        assert_eq!(required_scope("auth.elevate.decide"), None);
        assert!(!is_mutating("peer.list") && !is_mutating("share.list"));
        assert!(!kind_allows("from-the-future", "ping"));
        // Push registration: own devices only.
        for m in ["push.subscribe", "push.unsubscribe", "push.test"] {
            assert!(kind_allows("device", m), "{m}");
            assert!(!kind_allows("share", m), "{m}");
            assert!(!kind_allows("peer", m), "{m}");
            assert!(!kind_allows("handoff", m), "{m}");
        }
    }
}

#[cfg(test)]
#[path = "api_share_tests.rs"]
mod share_create_tests;

#[cfg(test)]
mod workspace_tests {
    //! Workspace-view passthroughs: scope table, share-limit denials and result filtering against
    //! a fake server.
    use super::*;
    use crate::state::{Limit, StateDir};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    /// Params of every `screenshot.get` the fake server answered.
    static SHOT_GETS: std::sync::Mutex<Vec<Value>> = std::sync::Mutex::new(Vec::new());

    fn fake_server(path: std::path::PathBuf) {
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let (r, mut w) = stream.into_split();
                    let mut lines = BufReader::new(r).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        let req: Value = serde_json::from_str(&line).unwrap();
                        let p = req["params"].clone();
                        let ws_of = |x: &str| if x.ends_with('1') { "w1" } else { "w2" };
                        let result = match req["method"].as_str().unwrap() {
                            "client.hello" => json!({"capabilities": ["*"]}),
                            "pane.get" => {
                                let id = p["pane"].as_str().unwrap_or("");
                                json!({"pane": {"id": id, "workspace": ws_of(id)}, "cwd": format!("/repo/{id}")})
                            }
                            "session.snapshot" => json!({
                                "at_seq": 1,
                                "workspaces": [{"id": "w1", "root_path": "/ws1"}, {"id": "w2", "root_path": "/ws2"}],
                                "tabs": [{"id": "t1", "workspace": "w1"}, {"id": "t2", "workspace": "w2"}],
                                "panes": [{"id": "p1", "tab": "t1", "workspace": "w1"}, {"id": "p2", "tab": "t2", "workspace": "w2"}],
                                "tasks": [{"id": "k1", "workspace": "w1"}, {"id": "k2", "workspace": "w2"}],
                                "runs": [], "interactions": []
                            }),
                            "task.get" => {
                                let id = p["task"].as_str().unwrap_or("");
                                json!({"task": {"id": id, "workspace": ws_of(id)}})
                            }
                            "task.check.get" => {
                                let id = p["check_run"].as_str().unwrap_or("");
                                json!({"check_run": {"id": id}, "task": if id == "c1" { "k1" } else { "k2" }})
                            }
                            "preview.get" => match p["preview"].as_str().unwrap_or("") {
                                "v1" => json!({"preview": {"id": "v1", "pane": "p1"}}),
                                "v2" => json!({"preview": {"id": "v2", "pane": "p2"}}),
                                _ => json!({"preview": {"id": "v3", "pane": null}}),
                            },
                            "preview.list" => json!({"previews": [
                                {"id": "v1", "pane": "p1"}, {"id": "v2", "pane": "p2"}, {"id": "v3", "pane": null}
                            ]}),
                            // Filters by workspace and pane, pages like the server.
                            "screenshot.list" => {
                                let all = json!([
                                    {"id": "s1", "pane": "p1", "workspace": "w1", "caption": "in"},
                                    {"id": "s2", "pane": "p2", "workspace": "w2", "caption": "secret"},
                                    {"id": "s3", "pane": null, "workspace": "w1", "caption": "no pane"},
                                    {"id": "s4", "pane": "p9", "workspace": "w1", "caption": "closed pane"},
                                    // Taken while p1 was still in w2; p1 has since moved to w1.
                                    {"id": "s5", "pane": "p1", "workspace": "w2", "caption": "moved secret"},
                                    {"id": "s6", "pane": "p1", "workspace": "w1", "caption": "in too"},
                                    {"id": "s7", "pane": "p1", "workspace": "w1", "caption": "in three"}
                                ]);
                                let mut list: Vec<Value> = all
                                    .as_array()
                                    .unwrap()
                                    .iter()
                                    .filter(|m| {
                                        ["workspace", "pane"].iter().all(|k| {
                                            p[k].as_str().is_none_or(|v| m[k].as_str() == Some(v))
                                        })
                                    })
                                    .cloned()
                                    .collect();
                                let total = list.len();
                                list.truncate(
                                    p["limit"].as_u64().unwrap_or(50).clamp(1, 1000) as usize
                                );
                                json!({"echo": p, "count": list.len(), "total": total, "screenshots": list})
                            }
                            // Every call is logged; image data only comes with `inline`.
                            "screenshot.get" => {
                                SHOT_GETS.lock().unwrap().push(p.clone());
                                let (id, pane, ws, data) = match p["id"].as_str().unwrap_or("") {
                                    "s1" | "h1" => ("s1", json!("p1"), "w1", "aW4="),
                                    "s2" => ("s2", json!("p2"), "w2", "c2VjcmV0"),
                                    "s5" => ("s5", json!("p1"), "w2", "bW92ZWQgc2VjcmV0"),
                                    _ => ("s3", Value::Null, "w1", "bm8="),
                                };
                                let mut r =
                                    json!({"id": id, "pane": pane, "workspace": ws, "echo": p});
                                if p["inline"] == true {
                                    r["data_b64"] = data.into();
                                }
                                r
                            }
                            "attention.list" => json!({
                                "items": [
                                    {"key": {"kind": "interaction", "id": "i1"}, "pane": "p1", "title": "in"},
                                    {"key": {"kind": "interaction", "id": "i2"}, "pane": "p2", "title": "secret title"},
                                    {"key": {"kind": "review", "id": "k1"}, "task": "k1", "pane": null},
                                    {"key": {"kind": "review", "id": "k2"}, "task": "k2", "pane": null}
                                ],
                                "coverage": {"complete": true, "notes": ["x"], "scope": "all", "excluded": 0},
                                "five_minute": {"keys": [{"kind": "interaction", "id": "i2"}, {"kind": "interaction", "id": "i1"}],
                                                "item_notes": [{"key": {"kind": "interaction", "id": "i2"}, "note": "n"}]}
                            }),
                            "agent.get" => {
                                let id = p["target"].as_str().unwrap_or("");
                                json!({"run": {"id": id, "pane": if id.ends_with('1') { "p1" } else { "p2" }}})
                            }
                            "browser.session_open" => json!({"session": "b9", "echo": p}),
                            "search.query" => json!({"echo": p, "hits": [
                                {"pane": "p1", "text": "in"}, {"pane": "p2", "text": "secret"},
                                {"pane": "p9", "text": "archived"}, {"text": "no pane"}
                            ]}),
                            "worktree.create" | "workspace.create" => {
                                json!({"echo": p, "root_pane": {"id": "p9"}})
                            }
                            "interaction.get" => json!({"interaction": {
                                "id": "ib", "status": "Open", "kind": "approval", "decision_rev": 0,
                                "pane": "p1", "run": "", "answerable": true,
                                "native_ref": "boundary:copy_out:box1",
                                "action": {"tool": "boundary", "summary": "copy a.txt to the host outbox",
                                           "paths": ["a.txt"], "risk": "Medium"}
                            }}),
                            _ => json!({"echo": p}),
                        };
                        let out = json!({"jsonrpc": "2.0", "id": req["id"], "result": result})
                            .to_string()
                            + "\n";
                        if w.write_all(out.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
    }

    fn device(id: &str, scope: Scope, kind: &str, limit: Option<Limit>) -> Device {
        Device {
            id: id.into(),
            name: id.into(),
            platform: "test".into(),
            public: format!("k-{id}"),
            scope,
            paired_at: 0,
            vapid_private: None,
            push: vec![],
            prefs: Default::default(),
            push_failures: 0,
            kind: kind.into(),
            expires_at: None,
            limit,
            peer: None,
            supports_clear: false,
            github: None,
            invitation: None,
            review: None,
            team_check: None,
        }
    }

    async fn gateway(t: &tempfile::TempDir) -> Arc<crate::Gateway> {
        let sock = t.path().join("s.sock");
        fake_server(sock.clone());
        crate::Gateway::new(
            StateDir::open(t.path().join("gw")).unwrap(),
            crate::server::Server::new(sock),
        )
        .unwrap()
    }

    #[test]
    fn scope_table_for_workspace_methods() {
        for m in [
            "attention.list",
            "task.review.get",
            "task.review.candidates",
            "task.review.diff",
            "task.check.list",
            "task.check.get",
            "preview.list",
            "preview.get",
            "preview.url",
            "preview.status",
            "screenshot.list",
            "screenshot.get",
            "worktree.list",
            "git.log",
            "fs.list",
            "fs.read",
        ] {
            assert_eq!(required_scope(m), Some(Scope::View), "{m}");
            assert!(!is_mutating(m), "{m}");
            assert!(SERVER_READ_ONLY.contains(&m), "{m} must not need an actor");
        }
        assert_eq!(required_scope("attention.update"), Some(Scope::Approve));
        assert!(is_mutating("attention.update"));
        assert_eq!(required_scope("interaction.cancel"), Some(Scope::Approve));
        assert!(is_mutating("interaction.cancel"));
        assert!(kind_allows("share", "interaction.cancel"));
        for m in [
            "task.check.run",
            "preview.open",
            "preview.promote",
            "preview.forget",
            "tab.rename",
            "tab.close",
            "tab.focus",
        ] {
            assert_eq!(required_scope(m), Some(Scope::Full), "{m}");
            assert!(is_mutating(m), "{m}");
        }
        // Shares never run checks, change attention or touch tabs.
        for m in [
            "task.check.run",
            "attention.update",
            "tab.rename",
            "tab.close",
            "tab.focus",
            "preview.status",
        ] {
            assert!(!kind_allows("share", m), "{m}");
            assert!(kind_allows("device", m), "{m}");
        }
        assert!(kind_allows("share", "tab.create"));
        assert!(kind_allows("share", "fs.read"));
        // Screenshots: shares read them (filtered to their limit); nobody adds or deletes them
        // through the gateway.
        for m in ["screenshot.list", "screenshot.get"] {
            assert!(kind_allows("share", m), "{m}");
        }
        for m in ["screenshot.add", "screenshot.delete", "screenshot.open"] {
            assert_eq!(required_scope(m), None, "{m}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn screenshots_stay_inside_the_share() {
        let t = tempfile::tempdir().unwrap();
        let gw = gateway(&t).await;
        let ids = |r: &Value| -> Vec<String> {
            r["screenshots"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["id"].as_str().unwrap().to_string())
                .collect()
        };

        // The owner's device sees everything, with the documented parameters only.
        let me = device("d1", Scope::View, "device", None);
        gw.add_device(me.clone()).unwrap();
        let call = Call {
            gw: &gw,
            device: &me,
        };
        let r = call
            .dispatch(
                "screenshot.list",
                json!({"environment": "agent", "limit": 5, "since_ms": 10, "junk": 1}),
            )
            .await
            .unwrap();
        assert_eq!(ids(&r), ["s1", "s2", "s3", "s4", "s5"]);
        assert_eq!(
            r["echo"],
            json!({"environment": "agent", "limit": 5, "since_ms": 10})
        );
        assert_eq!(r["total"], 7);
        let g = call
            .dispatch(
                "screenshot.get",
                json!({"id": "s2", "inline": true, "thumb": 256, "x": 1}),
            )
            .await
            .unwrap();
        assert_eq!(g["id"], "s2");
        // Only the documented parameters reach the server, `thumb` included.
        assert_eq!(g["echo"], json!({"id": "s2", "inline": true, "thumb": 256}));
        assert_eq!(
            call.dispatch("screenshot.get", json!({}))
                .await
                .unwrap_err()
                .kind,
            "invalid_params"
        );
        // Selectors are strings, for every device.
        for p in [
            json!({"workspace": false}),
            json!({"pane": 1}),
            json!({"task": ["k1"]}),
            json!({"environment": {"kind": "agent"}}),
        ] {
            assert_eq!(
                call.dispatch("screenshot.list", p.clone())
                    .await
                    .unwrap_err()
                    .kind,
                "invalid_params",
                "{p}"
            );
        }

        for (name, limit) in [
            (
                "pane share",
                Limit {
                    workspace: None,
                    pane: Some("p1".into()),
                    preview: None,
                },
            ),
            (
                "workspace share",
                Limit {
                    workspace: Some("w1".into()),
                    pane: None,
                    preview: None,
                },
            ),
        ] {
            let share = device(&name.replace(' ', "-"), Scope::View, "share", Some(limit));
            gw.add_device(share.clone()).unwrap();
            let call = Call {
                gw: &gw,
                device: &share,
            };
            // A pane share: its pane's records from the pane's current workspace (not s5, taken
            // before the pane moved). A workspace share: every record taken in the workspace.
            // The scope is sent as server filters, so `count` and `total` count only those.
            let (visible, hidden): (&[&str], &[&str]) = if name == "pane share" {
                (&["s1", "s6", "s7"], &["s2", "s3", "s5"])
            } else {
                (&["s1", "s3", "s4", "s6", "s7"], &["s2", "s5"])
            };
            let r = call.dispatch("screenshot.list", json!({})).await.unwrap();
            assert_eq!(ids(&r), visible, "{name}");
            assert_eq!(
                (r["count"].clone(), r["total"].clone()),
                (json!(visible.len()), json!(visible.len())),
                "{name}"
            );
            assert!(!r.to_string().contains("secret"), "{name}");
            assert_eq!(r["echo"]["workspace"], "w1", "{name}");
            if name == "pane share" {
                assert_eq!(r["echo"]["pane"], "p1", "{name}");
            }
            // `limit` pages the visible records; `total` still counts all of them.
            let r = call
                .dispatch("screenshot.list", json!({"limit": 2}))
                .await
                .unwrap();
            assert_eq!(ids(&r), visible[..2], "{name}");
            assert_eq!(
                (r["count"].clone(), r["total"].clone()),
                (json!(2), json!(visible.len())),
                "{name}"
            );
            let r = call
                .dispatch("screenshot.list", json!({"limit": 0}))
                .await
                .unwrap();
            assert_eq!(ids(&r), ["s1"], "{name}: limit is at least 1");
            // A non-string selector neither slips past the share checks nor drops the scope:
            // it is refused, so the global total never leaks.
            for p in [
                json!({"workspace": false, "limit": 1}),
                json!({"pane": true, "limit": 1}),
                json!({"task": 0}),
            ] {
                let e = call
                    .dispatch("screenshot.list", p.clone())
                    .await
                    .unwrap_err();
                assert_eq!(e.kind, "invalid_params", "{name} {p}");
            }
            // Filters outside the limit are refused.
            for p in [
                json!({"pane": "p2"}),
                json!({"workspace": "w2"}),
                json!({"task": "k2"}),
            ] {
                assert_eq!(
                    call.dispatch("screenshot.list", p.clone())
                        .await
                        .unwrap_err()
                        .kind,
                    "forbidden",
                    "{name} {p}"
                );
            }
            // Another pane's (or no pane's, or another workspace's) screenshot is not found,
            // never returned, and the host is never asked for its image.
            SHOT_GETS.lock().unwrap().clear();
            for id in hidden {
                for p in [
                    json!({"id": id, "inline": true}),
                    json!({"id": id, "inline": true, "thumb": 128}),
                ] {
                    let e = call.dispatch("screenshot.get", p).await.unwrap_err();
                    assert_eq!(e.kind, "not_found", "{name} {id}");
                    assert!(!e.message.contains("secret"), "{name} {id}");
                }
            }
            let asked = std::mem::take(&mut *SHOT_GETS.lock().unwrap());
            assert!(!asked.is_empty(), "{name}");
            for p in &asked {
                assert_eq!(p.as_object().map(|o| o.len()), Some(1), "{name}: {p}");
            }
            // A visible one: the record first, then its image by the record's id (not the
            // handle that named it).
            let g = call
                .dispatch(
                    "screenshot.get",
                    json!({"id": "h1", "inline": true, "thumb": 128}),
                )
                .await
                .unwrap();
            assert_eq!(g["data_b64"], "aW4=", "{name}");
            let asked = std::mem::take(&mut *SHOT_GETS.lock().unwrap());
            assert_eq!(
                asked,
                [
                    json!({"id": "h1"}),
                    json!({"id": "s1", "inline": true, "thumb": 128})
                ],
                "{name}"
            );
            // Without `inline` one call is enough.
            let g = call
                .dispatch("screenshot.get", json!({"id": "s1"}))
                .await
                .unwrap();
            assert_eq!(g["id"], "s1", "{name}");
            assert!(g.get("data_b64").is_none(), "{name}");
            assert_eq!(SHOT_GETS.lock().unwrap().len(), 1, "{name}");
            SHOT_GETS.lock().unwrap().clear();
        }
    }

    #[test]
    fn path_picker_methods_are_full_scope_reads_never_shared() {
        for m in ["fs.browse", "repo.candidates"] {
            assert_eq!(required_scope(m), Some(Scope::Full), "{m}");
            assert!(!is_mutating(m), "{m}");
            assert!(SERVER_READ_ONLY.contains(&m), "{m}");
            assert!(!kind_allows("share", m), "{m}");
            assert!(!kind_allows("handoff", m), "{m}");
            assert!(kind_allows("device", m), "{m}");
        }
    }

    #[test]
    fn incoming_handoffs_are_for_full_devices() {
        for m in [
            "handoff.incoming.list",
            "handoff.incoming.get",
            "handoff.accept",
            "handoff.decline",
            "handoff.resume",
            "handoff.prefs",
        ] {
            assert_eq!(required_scope(m), Some(Scope::Full), "{m}");
            assert!(kind_allows("device", m), "{m}");
            assert!(!kind_allows("share", m), "{m}");
            assert!(
                !kind_allows("handoff", m),
                "{m}: an invitation only delivers"
            );
        }
        assert!(!is_mutating("handoff.incoming.list"));
        assert!(!is_mutating("handoff.incoming.get"));
        assert!(is_mutating("handoff.accept"));
        assert!(is_mutating("handoff.decline"));
        assert!(is_mutating("handoff.resume"));
    }

    #[test]
    fn task_and_tab_limits() {
        let ws = Allowed {
            workspace: Some("w1".into()),
            pane: None,
        };
        let pane = Allowed {
            workspace: None,
            pane: Some("p1".into()),
        };
        assert!(ws.task_ok(Some("w1")));
        assert!(!ws.task_ok(Some("w2")));
        assert!(!ws.task_ok(None));
        assert!(!pane.task_ok(Some("w1")), "pane-only shares see no tasks");
        assert!(ws.tab_ok(Some("w1"), &[]));
        assert!(!ws.tab_ok(Some("w2"), &["p1".into()]));
        assert!(pane.tab_ok(Some("w2"), &["p1".into()]));
        assert!(!pane.tab_ok(Some("w1"), &["p2".into()]));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn control_shares_stay_inside_their_pane() {
        let t = tempfile::tempdir().unwrap();
        let gw = gateway(&t).await;
        let share = device(
            "s2",
            Scope::Full,
            "share",
            Some(Limit {
                workspace: None,
                pane: Some("p1".into()),
                preview: None,
            }),
        );
        gw.add_device(share.clone()).unwrap();
        let call = Call {
            gw: &gw,
            device: &share,
        };
        for (m, p) in [
            ("share.create", json!({"kind": "share", "pane": "p1"})),
            ("share.list", json!({})),
            ("share.revoke", json!({"id": "x"})),
            ("devices.revoke", json!({"device": "d1"})),
            ("peer.invite", json!({})),
            ("handoff.send", json!({"pane": "p1", "peer": "x"})),
            ("handoff.incoming.list", json!({})),
            ("auth.list", json!({})),
            (
                "auth.approve.decide",
                json!({"request": "r", "decision": "approve"}),
            ),
            ("pane.send_text", json!({"pane": "p2", "text": "ls"})),
            ("tab.create", json!({"pane": "p1", "workspace": "w2"})),
            ("preview.open", json!({"url": "https://example.org"})),
            ("prefs.set", json!({"host": {"dnd_until": 4102444800u64}})),
            (
                "agent.set_model",
                json!({"target": "r1", "model": "m", "scope": "default"}),
            ),
        ] {
            assert_eq!(
                call.dispatch(m, p).await.unwrap_err().kind,
                "forbidden",
                "{m}"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn share_limit_denials_and_filtering() {
        let t = tempfile::tempdir().unwrap();
        let gw = gateway(&t).await;
        let share = device(
            "s1",
            Scope::Approve,
            "share",
            Some(Limit {
                workspace: Some("w1".into()),
                pane: None,
                preview: None,
            }),
        );
        gw.add_device(share.clone()).unwrap();
        let call = Call {
            gw: &gw,
            device: &share,
        };
        let forbidden = |r: ApiResult, what: &str| {
            assert_eq!(r.unwrap_err().kind, "forbidden", "{what}");
        };
        for (m, p) in [
            ("task.review.get", json!({"task": "k2"})),
            ("task.review.candidates", json!({"task": "k2"})),
            ("task.review.diff", json!({"task": "k2", "path": "a.rs"})),
            ("task.check.list", json!({"task": "k2"})),
            ("task.check.get", json!({"check_run": "c2"})),
            ("preview.get", json!({"preview": "v2"})),
            ("preview.url", json!({"preview": "v2"})),
            ("preview.url", json!({"preview": "v3"})),
            ("preview.list", json!({"task": "k2"})),
            ("preview.list", json!({"pane": "p2"})),
            ("git.log", json!({"pane": "p2"})),
            (
                "git.diff",
                json!({"pane": "p2", "file": "a", "range": "a..b"}),
            ),
            ("fs.list", json!({"pane": "p2"})),
            ("fs.read", json!({"pane": "p2", "path": "a.txt"})),
            ("worktree.list", json!({"pane": "p2"})),
            ("worktree.list", json!({"workspace": "w2"})),
            ("worktree.list", json!({"cwd": "/"})),
            ("worktree.list", json!({"pane": "p1", "repo": "/etc"})),
            // An allowed pane can't smuggle an outside task.
            ("fs.read", json!({"pane": "p1", "path": "a", "task": "k2"})),
        ] {
            forbidden(call.dispatch(m, p.clone()).await, &format!("{m} {p}"));
        }
        // Inside the limit.
        for (m, p) in [
            ("task.review.get", json!({"task": "k1"})),
            ("task.check.get", json!({"check_run": "c1"})),
            ("preview.get", json!({"preview": "v1"})),
            ("fs.list", json!({"pane": "p1", "path": "src"})),
            ("git.log", json!({"pane": "p1", "base": "main"})),
        ] {
            call.dispatch(m, p.clone())
                .await
                .unwrap_or_else(|e| panic!("{m} {p}: {e:?}"));
        }
        // The repository-wide worktree list would show sibling checkouts: never for shares.
        forbidden(
            call.dispatch("worktree.list", json!({"workspace": "w1"}))
                .await,
            "worktree.list own workspace",
        );
        // A machine selector could re-target an allowed handle elsewhere after the check.
        forbidden(
            call.dispatch("preview.get", json!({"preview": "v1", "machine": "other"}))
                .await,
            "preview on another machine",
        );
        forbidden(
            call.dispatch("preview.url", json!({"preview": "v1", "machine": "other"}))
                .await,
            "preview url on another machine",
        );
        // Lists are filtered to the limit.
        let a = call.dispatch("attention.list", json!({})).await.unwrap();
        let ids: Vec<&str> = a["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["key"]["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["i1", "k1"]);
        assert_eq!(a["coverage"]["excluded"], 2);
        assert_eq!(a["coverage"]["notes"], json!([]));
        assert_eq!(
            a["five_minute"]["keys"],
            json!([{"kind": "interaction", "id": "i1"}])
        );
        assert_eq!(a["five_minute"]["item_notes"], json!([]));
        assert!(!a.to_string().contains("secret title"));
        let pv = call.dispatch("preview.list", json!({})).await.unwrap();
        assert_eq!(pv["previews"], json!([{"id": "v1", "pane": "p1"}]));

        // A pane-only share sees no tasks.
        let pane_share = device(
            "s2",
            Scope::View,
            "share",
            Some(Limit {
                workspace: None,
                pane: Some("p1".into()),
                preview: None,
            }),
        );
        gw.add_device(pane_share.clone()).unwrap();
        let call = Call {
            gw: &gw,
            device: &pane_share,
        };
        forbidden(
            call.dispatch("task.review.get", json!({"task": "k1"}))
                .await,
            "pane share task",
        );
        forbidden(
            call.dispatch("worktree.list", json!({"workspace": "w1"}))
                .await,
            "pane share workspace",
        );
        let a = call.dispatch("attention.list", json!({})).await.unwrap();
        assert_eq!(a["items"].as_array().unwrap().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn passthrough_params_are_whitelisted() {
        let t = tempfile::tempdir().unwrap();
        let gw = gateway(&t).await;
        let me = device("d1", Scope::Full, "device", None);
        gw.add_device(me.clone()).unwrap();
        let call = Call {
            gw: &gw,
            device: &me,
        };
        let echo = |r: ApiResult| r.unwrap()["echo"].clone();
        assert_eq!(
            echo(
                call.dispatch("fs.read", json!({"pane": "p1", "path": "a", "junk": 1}))
                    .await
            ),
            json!({"pane": "p1", "path": "a"})
        );
        assert_eq!(
            echo(
                call.dispatch(
                    "git.diff",
                    json!({"pane": "p1", "file": "a", "base": "main", "range": "a..b", "x": 1})
                )
                .await
            ),
            json!({"pane": "p1", "file": "a", "base": "main", "range": "a..b"})
        );
        let up = echo(
            call.dispatch(
                "attention.update",
                json!({"key": {"kind": "review", "id": "k1"}, "snooze_until_ms": null, "op_id": "o"}),
            )
            .await,
        );
        assert!(up["snooze_until_ms"].is_null() && up.get("snooze_until_ms").is_some());
        assert_eq!(up["actor"], "gateway:d1");
        let dis = echo(
            call.dispatch(
                "attention.update",
                json!({"key": {"kind": "send_unknown", "id": "m1"}, "dismiss": true, "item_rev": 3, "x": 1, "op_id": "o"}),
            )
            .await,
        );
        assert_eq!(dis["dismiss"], true);
        assert_eq!(dis["item_rev"], 3);
        assert!(dis.get("x").is_none());
        let cancel = echo(
            call.dispatch("interaction.cancel", json!({"interaction": "i1", "x": 1}))
                .await,
        );
        assert_eq!(cancel["interaction"], "i1");
        assert!(cancel.get("x").is_none());
        let run = echo(
            call.dispatch(
                "task.check.run",
                json!({"task": "k1", "subject": "s", "check": "c", "authorize": true, "op_id": "o2"}),
            )
            .await,
        );
        assert_eq!(run["idempotency_key"], "gw:d1:o2");
        assert_eq!(run["authorize"], true);
        assert_eq!(
            echo(
                call.dispatch(
                    "tab.rename",
                    json!({"tab": "t1", "title": "x", "pane": "p9"})
                )
                .await
            )["pane"],
            Value::Null
        );
        assert_eq!(
            echo(call.dispatch("worktree.list", json!({"cwd": "/r"})).await),
            json!({"cwd": "/r"})
        );
        assert_eq!(
            echo(
                call.dispatch(
                    "preview.open",
                    json!({"preview": "v1", "split": "down", "headless": true})
                )
                .await
            ),
            json!({"preview": "v1", "split": "down", "actor": "gateway:d1"})
        );
    }

    /// Methods exposed for the app's catch-up, search, sandbox and preview screens.
    const VIEW_READS: &[&str] = &[
        "agent.turns",
        "assistant.status",
        "assistant.get",
        "desk.search",
        "search.query",
        "sandbox.list",
        "sandbox.status",
        "browser.list",
        "browser.status",
        "browser.screencast_frame",
        "browser.annotations",
    ];
    const FULL_ACTIONS: &[&str] = &[
        "worktree.create",
        "workspace.create",
        "assistant.generate",
        "assistant.confirm",
        "assistant.cancel",
        "browser.take_over",
        "browser.release",
        "browser.click",
        "browser.type",
        "browser.press",
        "browser.navigate",
        "browser.input",
        "browser.preview_open",
        "browser.session_close",
        "browser.annotate",
        "browser.annotation_pick",
        "browser.annotation_add",
        "browser.annotation_update",
        "browser.annotation_remove",
        "browser.annotations_clear",
        "browser.annotations_send",
    ];

    #[test]
    fn scope_table_for_app_lane_methods() {
        for m in VIEW_READS {
            assert_eq!(required_scope(m), Some(Scope::View), "{m}");
            assert!(!is_mutating(m), "{m}");
            assert!(SERVER_READ_ONLY.contains(m), "{m} must not need an actor");
        }
        // Viewer bookkeeping: no op_id, but not a plain server read either (screencast.rs).
        for m in ["browser.attach_screencast", "browser.detach_screencast"] {
            assert_eq!(required_scope(m), Some(Scope::View), "{m}");
            assert!(!is_mutating(m), "{m}");
            assert!(!SERVER_READ_ONLY.contains(&m), "{m}");
        }
        for m in FULL_ACTIONS {
            assert_eq!(required_scope(m), Some(Scope::Full), "{m}");
            assert!(is_mutating(m), "{m} needs an op_id");
            assert!(
                !SERVER_READ_ONLY.contains(m),
                "{m} is re-authorized with an actor"
            );
        }
        // Never exposed: consent, provider settings, goals, raw scripts, box actions.
        for m in [
            "assistant.consent",
            "assistant.revoke",
            "assistant.test",
            "assistant.purge",
            "goal.list",
            "goal.get",
            "goal.approve",
            "goal.cancel",
            "goal.create",
            "goal.plan",
            "goal.plan_submit",
            "goal.start",
            "goal.step_done",
            "browser.eval",
            "browser.open",
            "browser.screencast",
            "browser.feedback",
            "sandbox.request",
            "sandbox.push",
            "sandbox.copy_out",
            "desk.open",
            "desk.resume",
        ] {
            assert_eq!(required_scope(m), None, "{m}");
        }
        // Host-wide: never for share devices (search.query is filtered instead).
        for m in VIEW_READS.iter().chain(FULL_ACTIONS) {
            if *m == "search.query" || *m == "agent.turns" {
                assert!(kind_allows("share", m), "{m}");
                continue;
            }
            assert!(host_wide(m), "{m}");
            assert!(!kind_allows("share", m), "{m}");
            assert!(kind_allows("device", m), "{m}");
            assert!(!kind_allows("peer", m), "{m}");
        }
        assert!(!kind_allows("share", "browser.attach_screencast"));
    }

    fn limited(id: &str, scope: Scope, workspace: Option<&str>, pane: Option<&str>) -> Device {
        device(
            id,
            scope,
            "device",
            Some(Limit {
                workspace: workspace.map(str::to_string),
                pane: pane.map(str::to_string),
                preview: None,
            }),
        )
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn limited_devices_get_no_host_wide_methods() {
        let t = tempfile::tempdir().unwrap();
        let gw = gateway(&t).await;
        // A limited own device (not only shares) is checked the same way.
        let d = limited("l1", Scope::Full, Some("w1"), None);
        gw.add_device(d.clone()).unwrap();
        let call = Call {
            gw: &gw,
            device: &d,
        };
        for (m, p) in [
            ("worktree.create", json!({"workspace": "w1", "branch": "b"})),
            ("workspace.create", json!({"cwd": "/tmp"})),
            ("desk.search", json!({"text": "x"})),
            ("assistant.status", json!({})),
            (
                "assistant.generate",
                json!({"operation": "briefing", "workspace": "w1"}),
            ),
            ("sandbox.list", json!({})),
            ("browser.list", json!({})),
            ("browser.attach_screencast", json!({"session": "b1"})),
            ("browser.take_over", json!({"session": "b1"})),
            (
                "agent.start",
                json!({"workspace": "w1", "harness": "claude", "worktree": {"branch": "b"}}),
            ),
            (
                "agent.start",
                json!({"workspace": "w1", "harness": "claude", "new_workspace": {"cwd": "/tmp"}}),
            ),
            // A run outside the limit.
            ("agent.turns", json!({"run": "r2"})),
            ("search.query", json!({"q": "x", "pane": "p2"})),
            ("search.query", json!({"q": "x", "workspace": "w2"})),
        ] {
            assert_eq!(
                call.dispatch(m, p.clone()).await.unwrap_err().kind,
                "forbidden",
                "{m} {p}"
            );
        }
        // Inside the limit.
        let r = call
            .dispatch("agent.turns", json!({"run": "r1", "limit": 5, "x": 1}))
            .await
            .unwrap();
        assert_eq!(r["echo"], json!({"run": "r1", "limit": 5}));
        // Search is narrowed to the shared workspace and its hits to visible panes.
        let r = call
            .dispatch("search.query", json!({"q": "x", "machine": null}))
            .await
            .unwrap();
        assert_eq!(r["echo"]["workspace"], "w1");
        assert_eq!(r["hits"], json!([{"pane": "p1", "text": "in"}]));
        assert!(!r.to_string().contains("secret"));
        // A pane-only device searches its pane.
        let d = limited("l2", Scope::View, None, Some("p1"));
        gw.add_device(d.clone()).unwrap();
        let call = Call {
            gw: &gw,
            device: &d,
        };
        let r = call
            .dispatch("search.query", json!({"q": "x"}))
            .await
            .unwrap();
        assert_eq!(r["echo"]["pane"], "p1");
        assert!(r["echo"].get("workspace").is_none());
        assert_eq!(r["hits"].as_array().unwrap().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn new_agents_in_a_worktree_or_folder() {
        let t = tempfile::tempdir().unwrap();
        let gw = gateway(&t).await;
        let me = device("d1", Scope::Full, "device", None);
        gw.add_device(me.clone()).unwrap();
        let call = Call {
            gw: &gw,
            device: &me,
        };
        let r = call
            .dispatch(
                "agent.start",
                json!({"pane": "p1", "harness": "claude", "prompt": "hi",
                       "worktree": {"branch": "feat/x", "base": "main", "path": "/etc"}}),
            )
            .await
            .unwrap();
        // The worktree's first pane runs the agent.
        assert_eq!(r["pane"], "p9");
        assert_eq!(
            r["echo"],
            json!({"pane": "p9", "harness": "claude", "prompt": "hi", "actor": "gateway:d1"})
        );
        let r = call
            .dispatch(
                "agent.start",
                json!({"harness": "codex", "new_workspace": {"cwd": "/tmp/x", "name": "x", "command": ["sh"]}}),
            )
            .await
            .unwrap();
        assert_eq!(r["pane"], "p9");
        // worktree.create runs in the source pane's directory; no path or root override.
        let r = call
            .dispatch(
                "worktree.create",
                json!({"pane": "p1", "branch": "b", "path": "/etc", "root": "/"}),
            )
            .await
            .unwrap();
        assert_eq!(
            r["echo"],
            json!({"branch": "b", "cwd": "/repo/p1", "actor": "gateway:d1"})
        );
        let r = call
            .dispatch(
                "workspace.create",
                json!({"cwd": "/tmp/x", "command": ["sh"], "layout": {}}),
            )
            .await
            .unwrap();
        assert_eq!(r["echo"], json!({"cwd": "/tmp/x", "actor": "gateway:d1"}));
        assert_eq!(
            call.dispatch(
                "agent.start",
                json!({"harness": "claude", "worktree": {"base": "main"}, "pane": "p1"})
            )
            .await
            .unwrap_err()
            .kind,
            "invalid_params"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn assistant_and_boundary_requests() {
        let t = tempfile::tempdir().unwrap();
        let gw = gateway(&t).await;
        let me = device("d1", Scope::Full, "device", None);
        gw.add_device(me.clone()).unwrap();
        let call = Call {
            gw: &gw,
            device: &me,
        };
        // Only the catch-up and reply operations, with the host's own profile and sources.
        for op in ["review_summary", "handoff", "navigate", "pane_title"] {
            assert_eq!(
                call.dispatch("assistant.generate", json!({"operation": op}))
                    .await
                    .unwrap_err()
                    .kind,
                "forbidden",
                "{op}"
            );
        }
        let r = call
            .dispatch(
                "assistant.generate",
                json!({"operation": "reply_suggestions", "pane": "p1", "include_screen": true,
                       "profile": "expensive", "remote_sources": [{}], "inputs": {"pane": "p2"}, "op_id": "o1"}),
            )
            .await
            .unwrap();
        assert_eq!(
            r["echo"],
            json!({"operation": "reply_suggestions", "pane": "p1", "include_screen": true,
                   "idempotency_key": "gw:d1:o1", "actor": "gateway:d1"})
        );
        // Boundary requests show what is asked and take allow (once) or deny only.
        let r = call
            .dispatch("interaction.get", json!({"interaction": "ib"}))
            .await
            .unwrap();
        assert_eq!(
            r["interaction"]["boundary"],
            json!({"kind": "copy_out", "pane": "p1", "path": "a.txt"})
        );
        assert!(!batch_eligible(&r["interaction"]));
        for bad in [
            json!({"interaction": "ib", "decision_rev": 0, "decision": "allow_always"}),
            json!({"interaction": "ib", "decision_rev": 0, "text": "sure"}),
            json!({"interaction": "ib", "decision_rev": 0, "decision": "allow", "choices": {}}),
        ] {
            assert_eq!(
                call.dispatch("interaction.answer", bad.clone())
                    .await
                    .unwrap_err()
                    .kind,
                "invalid_params",
                "{bad}"
            );
        }
        let r = call
            .dispatch(
                "interaction.answer",
                json!({"interaction": "ib", "decision_rev": 0, "decision": "allow", "op_id": "o2"}),
            )
            .await
            .unwrap();
        assert_eq!(r["echo"]["decision"], "allow");
        assert_eq!(r["echo"]["expected_decision_rev"], 0);
    }

    #[test]
    fn boundary_push_requests_name_remote_and_branch() {
        let it = json!({"pane": "p1", "native_ref": "boundary:push:box1",
                        "action": {"tool": "boundary", "summary": "git push origin feat/x (from the host, hooks off)", "paths": []}});
        assert_eq!(
            boundary_of(&it),
            Some(json!({"kind": "push", "pane": "p1", "remote": "origin", "branch": "feat/x"}))
        );
        let mut plain = it.clone();
        plain["action"]["tool"] = "Bash".into();
        assert_eq!(boundary_of(&plain), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn browser_input_needs_a_take_over_and_previews_need_an_attach() {
        let t = tempfile::tempdir().unwrap();
        let gw = gateway(&t).await;
        let me = device("d1", Scope::Full, "device", None);
        let other = device("d2", Scope::Full, "device", None);
        gw.add_device(me.clone()).unwrap();
        let mut other = other;
        other.public = "k-other".into();
        gw.add_device(other.clone()).unwrap();
        let call = Call {
            gw: &gw,
            device: &me,
        };
        let theirs = Call {
            gw: &gw,
            device: &other,
        };
        let conflict = |r: ApiResult| r.unwrap_err().kind;
        assert_eq!(
            conflict(
                call.dispatch("browser.screencast_frame", json!({"session": "b1"}))
                    .await
            ),
            "conflict"
        );
        call.dispatch("browser.attach_screencast", json!({"session": "b1"}))
            .await
            .unwrap();
        let f = call
            .dispatch(
                "browser.screencast_frame",
                json!({"session": "b1", "after_seq": 3, "target": "r2"}),
            )
            .await
            .unwrap();
        assert_eq!(f["echo"], json!({"session": "b1", "after_seq": 3}));
        assert_eq!(gw.screencasts.live(), vec!["b1".to_string()]);
        assert_eq!(
            conflict(
                call.dispatch("browser.click", json!({"session": "b1", "x": 1, "y": 2}))
                    .await
            ),
            "conflict"
        );
        // A device that is not watching cannot take over: its take-over would outlive any lease.
        assert_eq!(
            conflict(
                theirs
                    .dispatch("browser.take_over", json!({"session": "b1", "op_id": "t"}))
                    .await
            ),
            "conflict"
        );
        call.dispatch("browser.take_over", json!({"session": "b1", "op_id": "o"}))
            .await
            .unwrap();
        // Only the device that took over types into the page.
        assert_eq!(
            conflict(
                theirs
                    .dispatch("browser.type", json!({"session": "b1", "text": "x"}))
                    .await
            ),
            "conflict"
        );
        let r = call
            .dispatch(
                "browser.type",
                json!({"session": "b1", "text": "hello", "submit": true, "js": "alert(1)"}),
            )
            .await
            .unwrap();
        assert_eq!(
            r["echo"],
            json!({"session": "b1", "text": "hello", "submit": true, "actor": "gateway:d1"})
        );
        // The device goes away: it stops watching and its take-over ends.
        crate::screencast::device_gone(&gw, "d1").await;
        assert!(gw.screencasts.live().is_empty());
        assert_eq!(gw.screencasts.taken_by("b1"), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn phone_previews_belong_to_the_device_that_opened_them() {
        let t = tempfile::tempdir().unwrap();
        let gw = gateway(&t).await;
        let me = device("d1", Scope::Full, "device", None);
        let mut other = device("d2", Scope::Full, "device", None);
        other.public = "k-other".into();
        gw.add_device(me.clone()).unwrap();
        gw.add_device(other.clone()).unwrap();
        let call = Call {
            gw: &gw,
            device: &me,
        };
        let theirs = Call {
            gw: &gw,
            device: &other,
        };
        // Bad sizes are refused before anything reaches the host.
        for p in [
            json!({"preview": "v1", "dpr": 2, "op_id": "a"}),
            json!({"preview": "v1", "viewport": {"width": 0, "height": 10}, "dpr": 2, "op_id": "a"}),
            json!({"preview": "v1", "viewport": {"width": 390, "height": 800}, "op_id": "a"}),
            json!({"viewport": {"width": 390, "height": 800}, "dpr": 2, "op_id": "a"}),
        ] {
            assert_eq!(
                call.dispatch("browser.preview_open", p)
                    .await
                    .unwrap_err()
                    .kind,
                "invalid_params"
            );
        }
        let r = call
            .dispatch(
                "browser.preview_open",
                json!({"preview": "v1", "machine": "m", "viewport": {"width": 390, "height": 800},
                       "dpr": 3, "dark": true, "junk": 1, "op_id": "o1"}),
            )
            .await
            .unwrap();
        assert_eq!(r["session"], "b9");
        assert_eq!(r["human_control"], true);
        assert_eq!(
            r["echo"],
            json!({"preview": "v1", "machine": "m", "viewport": {"width": 390, "height": 800},
                   "dpr": 3.0, "dark": true, "mobile": true, "actor": "gateway:d1"})
        );
        assert_eq!(gw.screencasts.opened_by("b9").as_deref(), Some("d1"));
        assert_eq!(gw.screencasts.controller("b9").as_deref(), Some("d1"));
        assert!(gw.screencasts.is_viewer("b9", "d1"));
        // Input only from the device that holds the take-over; params are whitelisted.
        let ev = json!([{"type": "tap", "x": 1, "y": 2}]);
        assert_eq!(
            theirs
                .dispatch(
                    "browser.input",
                    json!({"session": "b9", "events": ev, "op_id": "i0"})
                )
                .await
                .unwrap_err()
                .kind,
            "conflict"
        );
        let r = call
            .dispatch(
                "browser.input",
                json!({"session": "b9", "events": ev, "junk": 1, "op_id": "i1"}),
            )
            .await
            .unwrap();
        assert_eq!(
            r["echo"],
            json!({"session": "b9", "events": ev, "actor": "gateway:d1"})
        );
        // Only the opener closes it.
        assert_eq!(
            theirs
                .dispatch(
                    "browser.session_close",
                    json!({"session": "b9", "op_id": "c0"})
                )
                .await
                .unwrap_err()
                .kind,
            "forbidden"
        );
        call.dispatch(
            "browser.session_close",
            json!({"session": "b9", "op_id": "c1"}),
        )
        .await
        .unwrap();
        assert!(gw.screencasts.live().is_empty());
        assert_eq!(gw.screencasts.opened_by("b9"), None);
        assert_eq!(gw.screencasts.taken_by("b9"), None);
        // A second device cannot close a session it did not open, even a plain watched one.
        call.dispatch("browser.attach_screencast", json!({"session": "b1"}))
            .await
            .unwrap();
        assert_eq!(
            call.dispatch(
                "browser.session_close",
                json!({"session": "b1", "op_id": "c2"})
            )
            .await
            .unwrap_err()
            .kind,
            "forbidden"
        );
        // A disconnect ends an opened preview with the device.
        call.dispatch(
            "browser.preview_open",
            json!({"preview": "v1", "viewport": {"width": 390, "height": 800}, "dpr": 2, "op_id": "o2"}),
        )
        .await
        .unwrap();
        crate::screencast::device_gone(&gw, "d1").await;
        assert!(gw.screencasts.live().is_empty());
        assert_eq!(gw.screencasts.opened_by("b9"), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn long_polls_are_clamped_and_renew_the_lease() {
        let t = tempfile::tempdir().unwrap();
        let gw = gateway(&t).await;
        let me = device("d1", Scope::Full, "device", None);
        gw.add_device(me.clone()).unwrap();
        let call = Call {
            gw: &gw,
            device: &me,
        };
        call.dispatch("browser.attach_screencast", json!({"session": "b1"}))
            .await
            .unwrap();
        let r = call
            .dispatch(
                "browser.screencast_frame",
                json!({"session": "b1", "after_seq": 2, "wait_ms": 99_999, "junk": 1}),
            )
            .await
            .unwrap();
        assert_eq!(
            r["echo"],
            json!({"session": "b1", "after_seq": 2, "wait_ms": 15_000})
        );
        let r = call
            .dispatch(
                "browser.screencast_frame",
                json!({"session": "b1", "after_seq": 2, "wait_ms": 500}),
            )
            .await
            .unwrap();
        assert_eq!(r["echo"]["wait_ms"], 500);
    }
}
