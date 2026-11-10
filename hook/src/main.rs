//! cs-hook: Claude Code hook that times permission prompts.
//!
//! Documented event order for a tool call (code.claude.com/docs/en/hooks):
//!   PreToolUse -> [PermissionRequest -> you decide] -> PostToolUse | PostToolUseFailure
//! An auto-mode classifier denial fires PermissionDenied instead. A denial you make
//! in the dialog fires no tool event at all, so prompted calls that never complete
//! are closed as `denied` when the turn ends (Stop / UserPromptSubmit / SessionEnd).
//!
//! Privacy: no command text, file content, cwd or user name is ever written to disk.
//! Transient state keeps only the tool name, sizes, and a salted SHA-256 of the input
//! (used to pair PermissionRequest, which has no tool_use_id, with its call).
//! The hook prints nothing and always exits 0.

use chrono::Utc;
use hex::encode as hex_encode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

// ── Input ────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize, Default)]
struct HookInput {
    hook_event_name: Option<String>,
    tool_name: Option<String>,
    tool_input: Option<Value>,
    tool_use_id: Option<String>,
    session_id: Option<String>,
    permission_mode: Option<String>,
    agent_id: Option<String>,
    duration_ms: Option<i64>,
}

// ── State and output records ────────────────────────────────────────────────

/// One tool call seen at PreToolUse (or a prompt that could not be paired: an orphan).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CallRecord {
    ts: i64,
    tool: String,
    hash: String,
    len: usize,
    complexity: f64,
    mode: Option<String>,
    agent: bool,
}

/// Written next to a call record when its permission prompt appears.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PromptMark {
    ts: i64,
    mode: Option<String>,
}

#[derive(Debug, Serialize)]
struct Decision {
    v: u8,
    ts: i64,
    sid: String,
    agent: bool,
    tool: String,
    mode: Option<String>,
    verdict: String,
    cause: Option<String>,
    time_ms: Option<i64>,
    complexity: f64,
    threshold_ms: i64,
    len: usize,
}

// ── Scoring ──────────────────────────────────────────────────────────────────

fn tool_weight(name: &str) -> f64 {
    match name {
        "Bash" | "PowerShell" => 0.85,
        "Write" => 0.75,
        "MultiEdit" => 0.70,
        "Edit" | "NotebookEdit" => 0.65,
        "WebFetch" => 0.25,
        "WebSearch" => 0.15,
        "Read" => 0.10,
        "Glob" | "Grep" | "LS" => 0.05,
        _ => 0.30,
    }
}

const CODE_PATTERN: &str = "function|class|import|export|const |let |def |async |await ";

pub fn compute_complexity(tool: &str, input: &str) -> f64 {
    let mut score = tool_weight(tool);
    if input.len() > 500 { score += 0.10; }
    if input.len() > 2000 { score += 0.10; }
    if CODE_PATTERN.split('|').any(|kw| input.contains(kw)) { score += 0.05; }
    score.min(1.0)
}

pub fn threshold_ms(complexity: f64) -> i64 {
    (1000.0 + complexity * 5000.0).round() as i64
}

/// Tools that never show a permission prompt in any mode (reads and internal bookkeeping).
fn is_read_only(tool: &str) -> bool {
    matches!(
        tool,
        "Read" | "Glob" | "Grep" | "LS" | "NotebookRead" | "TodoRead" | "TodoWrite"
            | "TaskCreate" | "TaskUpdate" | "TaskList" | "TaskGet" | "TaskOutput"
            | "BashOutput" | "ToolSearch" | "ListMcpResourcesTool" | "ReadMcpResourceTool"
    )
}

/// Answering Claude's question is not approving a tool call: kept out of every rate.
fn is_question(tool: &str) -> bool {
    tool == "AskUserQuestion"
}

/// Why a call ran without a prompt, from the documented permission modes.
fn bypass_cause(tool: &str, mode: Option<&str>) -> &'static str {
    if is_read_only(tool) {
        return "read_only";
    }
    match mode {
        Some("auto") => "auto_mode",
        Some("acceptEdits") => "accept_edits",
        Some("bypassPermissions") => "bypass_permissions",
        Some("plan") => "plan_mode",
        // default and dontAsk only run unprompted calls that an allow rule covers
        _ => "allow_rule",
    }
}

// ── Paths and helpers ────────────────────────────────────────────────────────

fn data_dir(home: &Path) -> PathBuf { home.join(".cognitive-surrender") }
fn decisions_dir(home: &Path) -> PathBuf { data_dir(home).join("decisions") }
fn state_root(home: &Path) -> PathBuf { data_dir(home).join("state") }

fn safe_name(s: &str) -> String {
    let out: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(80)
        .collect();
    if out.is_empty() { "unknown".to_string() } else { out }
}

fn session_dir(home: &Path, sid: &str) -> PathBuf { state_root(home).join(safe_name(sid)) }
fn calls_dir(home: &Path, sid: &str) -> PathBuf { session_dir(home, sid).join("calls") }
fn orphans_dir(home: &Path, sid: &str) -> PathBuf { session_dir(home, sid).join("orphans") }

/// Per-install random salt so short inputs (e.g. `ls`) can't be recovered from a hash.
fn salt(home: &Path) -> String {
    let path = data_dir(home).join("salt");
    if let Ok(s) = fs::read_to_string(&path) {
        let s = s.trim().to_string();
        if !s.is_empty() { return s; }
    }
    let mut bytes = [0u8; 16];
    let ok = fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_ok();
    let fresh = if ok {
        hex_encode(bytes)
    } else {
        hex_encode(Sha256::digest(format!("{}-{}", Utc::now().timestamp_nanos_opt().unwrap_or(0), std::process::id()).as_bytes()))
    };
    if let Ok(mut f) = OpenOptions::new().write(true).create_new(true).open(&path) {
        let _ = f.write_all(fresh.as_bytes());
        return fresh;
    }
    // Another hook process created it first: use theirs.
    fs::read_to_string(&path).map(|s| s.trim().to_string()).unwrap_or(fresh)
}

/// Salted hash of the whole input. Never truncates the string, so no UTF-8 boundary issue.
fn input_hash(salt: &str, input: &str) -> String {
    let mut h = Sha256::new();
    h.update(salt.as_bytes());
    h.update([0u8]);
    h.update(input.as_bytes());
    hex_encode(&h.finalize()[..8])
}

/// Truncate to at most `max` bytes on a char boundary (kept for any future display use).
pub fn truncate_on_char_boundary(s: &str, max: usize) -> &str {
    if s.len() <= max { return s; }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) { end -= 1; }
    &s[..end]
}

fn read_json<T: for<'de> Deserialize<'de>>(p: &Path) -> Option<T> {
    fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(&s).ok())
}

fn write_json<T: Serialize>(p: &Path, v: &T) {
    if let Some(dir) = p.parent() { let _ = fs::create_dir_all(dir); }
    // write to temp then rename: readers never see a half-written file
    let tmp = p.with_extension(format!("tmp{}", std::process::id()));
    if let Ok(s) = serde_json::to_string(v) {
        if fs::write(&tmp, s).is_ok() { let _ = fs::rename(&tmp, p); }
    }
}

fn append_decision(home: &Path, d: &Decision, now: i64) {
    let dir = decisions_dir(home);
    let _ = fs::create_dir_all(&dir);
    let day = chrono::DateTime::from_timestamp_millis(now)
        .unwrap_or_else(Utc::now)
        .format("%Y-%m-%d")
        .to_string();
    if let (Ok(mut f), Ok(line)) = (
        OpenOptions::new().create(true).append(true).open(dir.join(format!("{}.jsonl", day))),
        serde_json::to_string(d),
    ) {
        // single write of one line: O_APPEND keeps concurrent writers from interleaving
        let _ = f.write_all(format!("{}\n", line).as_bytes());
    }
}

fn list_json(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    v.retain(|p| p.extension().map(|e| e == "json").unwrap_or(false));
    v
}

fn prompt_path(call: &Path) -> PathBuf { call.with_extension("prompt") }

// ── Event handlers ───────────────────────────────────────────────────────────

struct Ctx<'a> {
    home: &'a Path,
    now: i64,
    sid: String,
    tool: String,
    mode: Option<String>,
    agent: bool,
    input_str: String,
    hash: String,
}

fn on_pre_tool_use(c: &Ctx, tool_use_id: Option<&str>) {
    let Some(id) = tool_use_id else { return };
    let rec = CallRecord {
        ts: c.now,
        tool: c.tool.clone(),
        hash: c.hash.clone(),
        len: c.input_str.len(),
        complexity: compute_complexity(&c.tool, &c.input_str),
        mode: c.mode.clone(),
        agent: c.agent,
    };
    write_json(&calls_dir(c.home, &c.sid).join(format!("{}.json", safe_name(id))), &rec);
}

/// Atomically claim a call for this prompt: create_new on the marker succeeds for one process only.
fn try_claim(call: &Path, mark: &PromptMark) -> bool {
    let p = prompt_path(call);
    match OpenOptions::new().write(true).create_new(true).open(&p) {
        Ok(mut f) => {
            let _ = f.write_all(serde_json::to_string(mark).unwrap_or_default().as_bytes());
            true
        }
        Err(_) => false,
    }
}

fn on_permission_request(c: &Ctx) {
    let mark = PromptMark { ts: c.now, mode: c.mode.clone() };
    let dir = calls_dir(c.home, &c.sid);
    let mut open: Vec<(PathBuf, CallRecord)> = list_json(&dir)
        .into_iter()
        .filter(|p| !prompt_path(p).exists())
        .filter_map(|p| read_json::<CallRecord>(&p).map(|r| (p, r)))
        .filter(|(_, r)| r.tool == c.tool)
        .collect();
    open.sort_by_key(|(_, r)| r.ts);

    // 1) exact match on tool + input hash, oldest first (parallel identical calls are FIFO)
    for (p, r) in &open {
        if r.hash == c.hash && try_claim(p, &mark) { return; }
    }
    // 2) input may differ between events (e.g. ExitPlanMode injects the plan):
    //    accept a tool-name match only when it is unambiguous
    if open.len() == 1 && try_claim(&open[0].0, &mark) { return; }

    // 3) no PreToolUse record (hook added mid-session, or event not sent): keep an orphan
    let rec = CallRecord {
        ts: c.now,
        tool: c.tool.clone(),
        hash: c.hash.clone(),
        len: c.input_str.len(),
        complexity: compute_complexity(&c.tool, &c.input_str),
        mode: c.mode.clone(),
        agent: c.agent,
    };
    write_json(
        &orphans_dir(c.home, &c.sid).join(format!("{}-{}.json", c.now, &c.hash)),
        &rec,
    );
}

fn claim_orphan(c: &Ctx) -> Option<CallRecord> {
    let dir = orphans_dir(c.home, &c.sid);
    let mut cands: Vec<(PathBuf, CallRecord)> = list_json(&dir)
        .into_iter()
        .filter_map(|p| read_json::<CallRecord>(&p).map(|r| (p, r)))
        .filter(|(_, r)| r.tool == c.tool)
        .collect();
    cands.sort_by_key(|(_, r)| r.ts);
    let pick = cands.iter().find(|(_, r)| r.hash == c.hash).cloned()
        .or_else(|| if cands.len() == 1 { Some(cands[0].clone()) } else { None });
    let (p, r) = pick?;
    // remove_file succeeds for exactly one process: that is the claim
    fs::remove_file(&p).ok().map(|_| r)
}

fn decision(c: &Ctx, verdict: &str, cause: Option<&str>, time_ms: Option<i64>, complexity: f64, len: usize, mode: Option<String>) -> Decision {
    Decision {
        v: 2,
        ts: c.now,
        sid: c.sid.clone(),
        agent: c.agent,
        tool: c.tool.clone(),
        mode,
        verdict: verdict.to_string(),
        cause: cause.map(|s| s.to_string()),
        time_ms,
        complexity,
        threshold_ms: threshold_ms(complexity),
        len,
    }
}

fn on_post_tool_use(c: &Ctx, tool_use_id: Option<&str>, duration_ms: Option<i64>) {
    let mut call: Option<CallRecord> = None;
    let mut prompt: Option<PromptMark> = None;

    if let Some(id) = tool_use_id {
        let p = calls_dir(c.home, &c.sid).join(format!("{}.json", safe_name(id)));
        call = read_json(&p);
        prompt = read_json(&prompt_path(&p));
        let _ = fs::remove_file(prompt_path(&p));
        let _ = fs::remove_file(&p);
    }
    if prompt.is_none() {
        if let Some(o) = claim_orphan(c) {
            prompt = Some(PromptMark { ts: o.ts, mode: o.mode.clone() });
            if call.is_none() { call = Some(o); }
        }
    }

    let complexity = call.as_ref().map(|r| r.complexity).unwrap_or_else(|| compute_complexity(&c.tool, &c.input_str));
    let len = call.as_ref().map(|r| r.len).unwrap_or(c.input_str.len());
    let mode = prompt.as_ref().and_then(|p| p.mode.clone())
        .or_else(|| call.as_ref().and_then(|r| r.mode.clone()))
        .or_else(|| c.mode.clone());

    let d = match prompt {
        Some(pm) => {
            // decision moment = tool start = now - execution time (docs: duration_ms
            // excludes time spent in permission prompts and PreToolUse hooks)
            let decided_at = c.now - duration_ms.unwrap_or(0).max(0);
            let t = (decided_at - pm.ts).max(0);
            let verdict = if is_question(&c.tool) {
                "answered"
            } else if t >= threshold_ms(complexity) {
                "reviewed"
            } else {
                "rubber_stamped"
            };
            decision(c, verdict, None, Some(t), complexity, len, mode)
        }
        None => {
            if is_question(&c.tool) {
                decision(c, "answered", None, None, complexity, len, mode)
            } else {
                let cause = bypass_cause(&c.tool, mode.as_deref());
                decision(c, "bypassed", Some(cause), None, complexity, len, mode)
            }
        }
    };
    append_decision(c.home, &d, c.now);
}

fn on_permission_denied(c: &Ctx, tool_use_id: Option<&str>) {
    let mut call: Option<CallRecord> = None;
    if let Some(id) = tool_use_id {
        let p = calls_dir(c.home, &c.sid).join(format!("{}.json", safe_name(id)));
        call = read_json(&p);
        let _ = fs::remove_file(prompt_path(&p));
        let _ = fs::remove_file(&p);
    }
    let complexity = call.as_ref().map(|r| r.complexity).unwrap_or_else(|| compute_complexity(&c.tool, &c.input_str));
    let len = call.as_ref().map(|r| r.len).unwrap_or(c.input_str.len());
    let d = decision(c, "auto_denied", Some("auto_mode"), None, complexity, len, c.mode.clone());
    append_decision(c.home, &d, c.now);
}

/// Prompted calls with no PostToolUse by the end of the turn were refused in the dialog.
/// `main_only`: at turn end only close main-thread calls (subagents may still be running).
/// Entries older than `ttl_ms` are closed regardless.
const STALE_TTL_MS: i64 = 6 * 60 * 60 * 1000;

fn sweep_session(home: &Path, sid: &str, now: i64, main_only: bool) {
    let dir = calls_dir(home, sid);
    for p in list_json(&dir) {
        let Some(r) = read_json::<CallRecord>(&p) else { let _ = fs::remove_file(&p); continue };
        let stale = now - r.ts > STALE_TTL_MS;
        if !(stale || (!main_only || !r.agent)) { continue; }
        let pp = prompt_path(&p);
        if let Some(pm) = read_json::<PromptMark>(&pp) {
            if !is_question(&r.tool) {
                let d = Decision {
                    v: 2, ts: now, sid: sid.to_string(), agent: r.agent, tool: r.tool.clone(),
                    mode: pm.mode.clone().or(r.mode.clone()), verdict: "denied".into(), cause: None,
                    time_ms: None, complexity: r.complexity, threshold_ms: threshold_ms(r.complexity), len: r.len,
                };
                append_decision(home, &d, now);
            }
        }
        // unprompted calls that never completed (blocked or interrupted) are dropped
        let _ = fs::remove_file(&pp);
        let _ = fs::remove_file(&p);
    }
    let odir = orphans_dir(home, sid);
    for p in list_json(&odir) {
        let Some(r) = read_json::<CallRecord>(&p) else { let _ = fs::remove_file(&p); continue };
        let stale = now - r.ts > STALE_TTL_MS;
        if !(stale || (!main_only || !r.agent)) { continue; }
        if !is_question(&r.tool) {
            let d = Decision {
                v: 2, ts: now, sid: sid.to_string(), agent: r.agent, tool: r.tool.clone(),
                mode: r.mode.clone(), verdict: "denied".into(), cause: None, time_ms: None,
                complexity: r.complexity, threshold_ms: threshold_ms(r.complexity), len: r.len,
            };
            append_decision(home, &d, now);
        }
        let _ = fs::remove_file(&p);
    }
}

/// Remove state of sessions untouched for over a day (crashed or closed without SessionEnd).
fn cleanup_old_sessions(home: &Path, now: i64) {
    let Ok(rd) = fs::read_dir(state_root(home)) else { return };
    for e in rd.flatten() {
        let sid = e.file_name().to_string_lossy().to_string();
        let newest = [calls_dir(home, &sid), orphans_dir(home, &sid)]
            .iter()
            .flat_map(|d| list_json(d))
            .filter_map(|p| read_json::<CallRecord>(&p).map(|r| r.ts))
            .max();
        match newest {
            Some(ts) if now - ts <= 24 * 60 * 60 * 1000 => {}
            Some(_) => sweep_session(home, &sid, now, false),
            None => { let _ = fs::remove_dir_all(e.path()); }
        }
    }
}

// ── Entry ────────────────────────────────────────────────────────────────────

pub fn handle(home: &Path, raw: &str, now: i64) {
    let input: HookInput = match serde_json::from_str(raw) { Ok(v) => v, Err(_) => return };
    let Some(event) = input.hook_event_name.clone() else { return };
    let sid = input.session_id.clone().unwrap_or_else(|| "unknown".into());

    match event.as_str() {
        "PreToolUse" | "PermissionRequest" | "PostToolUse" | "PostToolUseFailure" | "PermissionDenied" => {}
        "Stop" | "UserPromptSubmit" => { sweep_session(home, &sid, now, true); return; }
        "SessionEnd" => { sweep_session(home, &sid, now, false); cleanup_old_sessions(home, now); return; }
        _ => return,
    }

    let _ = fs::create_dir_all(data_dir(home));
    let input_str = match &input.tool_input {
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
        None => String::new(),
    };
    let salt = salt(home);
    let c = Ctx {
        home,
        now,
        sid: sid.clone(),
        tool: input.tool_name.clone().unwrap_or_else(|| "Unknown".into()),
        mode: input.permission_mode.clone(),
        agent: input.agent_id.is_some(),
        hash: input_hash(&salt, &input_str),
        input_str,
    };
    let id = input.tool_use_id.as_deref();
    match event.as_str() {
        "PreToolUse" => on_pre_tool_use(&c, id),
        "PermissionRequest" => on_permission_request(&c),
        "PostToolUse" | "PostToolUseFailure" => on_post_tool_use(&c, id, input.duration_ms),
        "PermissionDenied" => on_permission_denied(&c, id),
        _ => {}
    }
}

fn main() {
    let home = std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("/tmp"));
    let mut raw = String::new();
    let _ = io::stdin().read_to_string(&mut raw);
    let now = Utc::now().timestamp_millis();
    // Never fail the user's tool call because of a measurement bug.
    let _ = std::panic::catch_unwind(|| handle(&home, &raw, now));
}

#[cfg(test)]
mod tests;
