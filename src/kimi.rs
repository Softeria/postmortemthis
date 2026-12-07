//! Scratch files that keep Moonshot's `kimi` CLI (kimi-code, the Node rewrite
//! of the old Python kimi-cli) read-only, and a home for it on OpenRouter when
//! it has no login of its own.
//!
//! Kimi has no read-only switch. `-p` runs under the `auto` permission policy,
//! so every tool call goes through, and `--plan` cannot be combined with it.
//! What does hold is an agent file that names the tools it may have, and only
//! those: read, search and a todo list. kimi enforces that list twice, in what
//! the model is shown and again before a call runs. An allowlist rather than
//! excluding the writers, so a write tool added or renamed upstream (the leg
//! auto-updates) stays out. Not Bash, not Write/Edit, not Agent (its `coder`
//! subagent writes), and not the web tools either - a prompt injection in a
//! diff should have nowhere to send anything. MCP tools are `mcp__*` names, so
//! the allowlist keeps those out too.
//!
//! The allowlist is about what the model can call, not what kimi starts. The
//! native leg runs on the user's own `~/.kimi-code`, since that holds the
//! login, so their hooks, plugins and MCP servers load as they would in their
//! own session - the same as the claude leg. So does a repo's own
//! `.kimi-code/mcp.json` when they have trusted that repo or set
//! `require_trust = false`; `command` only drops KIMI_CODE_TRUST_WORKSPACE so
//! this run never grants that trust itself. The OpenRouter leg has a home of
//! its own and loads none of it.
//!
//! No Bash also means no `git diff`, so `agents::decorate_prompt` hands Kimi
//! the working-tree diff as a file in here, and a long prompt goes the same
//! way. Not inline: `-p` takes the prompt as an argument, not on stdin, and one
//! argument is capped at 128 KiB on Linux.

use anyhow::{Context, Result};
use std::collections::HashSet;
use std::fs::DirBuilder;
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// A live scratch dir. Dropping it removes the directory.
pub struct Home {
    dir: PathBuf,
}

static HOME: OnceLock<PathBuf> = OnceLock::new();

/// The scratch dir, once it has been created. Without it the kimi leg has no
/// agent file and must not run (see `Agent::attempt_plan`).
pub fn home() -> Option<PathBuf> {
    HOME.get().cloned()
}

impl Home {
    pub fn create() -> Result<Home> {
        let dir = private_dir().context("creating kimi scratch dir")?;
        std::fs::write(dir.join(AGENT_FILE), AGENT_MD).context("writing kimi agent file")?;
        let _ = HOME.set(dir.clone());
        Ok(Home { dir })
    }
}

pub const AGENT_FILE: &str = "agent.md";

/// KIMI_CODE_HOME on the OpenRouter leg. A home of its own keeps the user's
/// MCP servers, hooks, plugins and skills out of that leg, and its session out
/// of their history; the model comes in by `KIMI_MODEL_*` env. The native leg
/// needs the real home, since that is where `kimi login` keeps the token.
pub fn openrouter_home(scratch: &Path) -> PathBuf {
    scratch.join("home")
}

/// A fresh directory under the temp dir that nobody else could have planted:
/// random name, must not already exist, and owner-only on unix. The agent file
/// in it is what keeps kimi read-only, so a predictable path in a shared /tmp
/// would let another local user pre-create it and swap the file.
fn private_dir() -> Result<PathBuf> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    let mut last = None;
    for _ in 0..8 {
        let mut rand = [0u8; 8];
        getrandom::getrandom(&mut rand).map_err(|e| anyhow::anyhow!("random dir name: {e}"))?;
        let name: String = rand.iter().map(|b| format!("{b:02x}")).collect();
        let dir = std::env::temp_dir().join(format!("postmortemthis-kimi-{name}"));
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) => last = Some(e),
        }
    }
    Err(last.expect("eight attempts").into())
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// `subagents: []` on top of leaving `Agent` out of `tools`: no delegation,
/// whatever the built-in sub-agents could do.
const AGENT_MD: &str = r#"---
name: postmortemthis-reviewer
description: Read-only reviewer for postmortemthis
tools:
  - Read
  - ReadMediaFile
  - Glob
  - Grep
  - TodoList
subagents: []
---

You are a code reviewer in a read-only session. You can read and search files, nothing else: no shell, no edits, no web. Answer the request you are given, and make your last message the complete answer.
"#;

/// Where kimi keeps its config: `~/.kimi-code`, unless KIMI_CODE_HOME moves it.
/// Not `~/.kimi`: that is the old Python kimi-cli, whose login kimi-code does
/// not carry over (`kimi migrate` copies the config, not the token).
pub fn share_dir(home: &Path) -> PathBuf {
    match std::env::var_os("KIMI_CODE_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => home.join(".kimi-code"),
    }
}

/// Does the user's own Kimi config name a model? A credentials file alone is
/// not enough: without `default_model` kimi exits with "LLM not set".
pub fn native_configured(share: &Path) -> bool {
    let Ok(config) = std::fs::read_to_string(share.join("config.toml")) else {
        return false;
    };
    config.lines().any(|line| {
        line.split_once('=').is_some_and(|(k, v)| {
            k.trim() == "default_model" && !v.trim().trim_matches('"').trim().is_empty()
        })
    })
}

/// The kimi home an attempt runs on: the user's own for the native leg, the
/// scratch one for the OpenRouter leg (see `openrouter_home`).
pub fn attempt_share(openrouter: bool) -> Option<PathBuf> {
    if openrouter {
        return home().map(|scratch| openrouter_home(&scratch));
    }
    // Node's os.homedir(), which kimi-code goes by, reads USERPROFILE first on
    // Windows. share_dir honours KIMI_CODE_HOME before it looks at the home.
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let user = if cfg!(windows) {
        var("USERPROFILE").or_else(|| var("HOME"))
    } else {
        var("HOME").or_else(|| var("USERPROFILE"))
    };
    Some(share_dir(Path::new(&user.unwrap_or_default())))
}

/// The session dirs under a kimi home, as they are before an attempt starts.
/// Only names are listed, nothing is opened: `failure_cause` then reads only
/// the sessions the attempt added.
pub fn sessions_before(share: &Path) -> HashSet<PathBuf> {
    let Ok(wds) = std::fs::read_dir(share.join("sessions")) else {
        return HashSet::new();
    };
    wds.flatten()
        .filter_map(|wd| std::fs::read_dir(wd.path()).ok())
        .flat_map(|sessions| sessions.flatten().map(|s| s.path()))
        .collect()
}

/// Why a kimi attempt died, out of kimi-code's own log for that session. On a
/// failed turn kimi prints only "Prompt turn ended with reason: failed" and
/// points at `logs/kimi-code.log`, which does not have the reason either. The
/// reason - a spent quota, an expired login - is only in the session's log,
/// `sessions/wd_*/session_*/logs/kimi-code.log`.
///
/// Which session is ours: kimi prints no session id on a failed turn, so it is
/// one that was not there before the attempt (`before`, from
/// `sessions_before`) and whose `state.json` names this repo as its cwd.
/// Sessions that existed before, the user's own history among them, are never
/// opened. Should another kimi have started one in the same repo meanwhile (a
/// second run, the user's own), a failed turn beats one that is not, then the
/// earliest: ours started first, at the spawn.
pub fn failure_cause(share: &Path, repo: &Path, before: &HashSet<PathBuf>) -> Option<String> {
    let repo_canon = std::fs::canonicalize(repo).ok();
    let mut best: Option<((bool, u64), PathBuf)> = None;
    for dir in sessions_before(share) {
        if before.contains(&dir) {
            continue;
        }
        let Some((failed, created)) = session_for(&dir, repo, repo_canon.as_deref()) else {
            continue;
        };
        let rank = (!failed, created);
        if best.as_ref().is_none_or(|(r, _)| rank < *r) {
            best = Some((rank, dir));
        }
    }
    let log = std::fs::read_to_string(best?.1.join("logs").join("kimi-code.log")).ok()?;
    cause_from_session_log(&log)
}

/// When a session's state says it ran in `repo`: whether its last turn failed,
/// and when it started (ms; 0 when kimi did not say, which sorts it first).
fn session_for(dir: &Path, repo: &Path, repo_canon: Option<&Path>) -> Option<(bool, u64)> {
    let state = std::fs::read_to_string(dir.join("state.json")).ok()?;
    let state: serde_json::Value = serde_json::from_str(&state).ok()?;
    let same = |cwd: &str| {
        let cwd = Path::new(cwd);
        cwd.is_absolute()
            && (cwd == repo
                || std::fs::canonicalize(cwd).ok().is_some_and(|c| Some(c.as_path()) == repo_canon))
    };
    let here = ["cwd", "environmentCwd"]
        .iter()
        .filter_map(|k| state[k].as_str())
        .any(same);
    here.then(|| {
        (
            state["lastTurnReason"] == "failed",
            state["createdAt"].as_u64().unwrap_or(0),
        )
    })
}

/// The failure lines of a session log, boiled down, the one that ended the
/// turn first: `WARN llm request failed ... errorName=quota_exhausted
/// errorMessage="..." statusCode=429` becomes `quota_exhausted (429): ...`.
/// Only WARN and ERROR lines count. A failed request is what ends a turn, so
/// when there is one a bare ERROR line (a plugin that would not start, say) is
/// left out. A retried request logs the same failure over and over, so each
/// comes once.
fn cause_from_session_log(log: &str) -> Option<String> {
    const MAX_LINES: usize = 3;
    let mut requests: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for line in log.lines() {
        // `2026-12-07T08:36:28.065Z WARN  llm request failed  key=value ...`
        let mut words = line.split_whitespace();
        let level = words.nth(1).unwrap_or("");
        if level != "WARN" && level != "ERROR" {
            continue;
        }
        let fields = log_fields(line);
        let field = |k: &str| {
            fields
                .iter()
                .find(|(key, v)| *key == k && !v.trim().is_empty())
                .map(|(_, v)| v.trim())
        };
        let (name, status, msg) = (field("errorName"), field("statusCode"), field("errorMessage"));
        if name.is_some() || status.is_some() || msg.is_some() {
            let status = status.map(|s| format!(" ({s})")).unwrap_or_default();
            let head = format!("{}{status}", name.unwrap_or("error"));
            requests.push(match msg {
                Some(msg) => format!("{head}: {msg}"),
                None => head,
            });
        } else if level == "ERROR" {
            let text = line.splitn(3, char::is_whitespace).nth(2).unwrap_or("").trim();
            errors.push(text.chars().take(300).collect());
        }
    }
    let lines = if requests.is_empty() { errors } else { requests };
    let mut out: Vec<String> = Vec::new();
    for cause in lines.into_iter().rev() {
        if !cause.is_empty() && !out.contains(&cause) {
            out.push(cause);
            if out.len() == MAX_LINES {
                break;
            }
        }
    }
    (!out.is_empty()).then(|| out.join("\n"))
}

/// The `key=value` fields of a kimi-code log line. A value is a bare word or a
/// double-quoted string with backslash escapes; an escaped line break or tab
/// becomes a space, as the cause is shown on one line.
fn log_fields(line: &str) -> Vec<(&str, String)> {
    let mut fields = Vec::new();
    let mut rest = line;
    while let Some(eq) = rest.find('=') {
        let key = rest[..eq].rsplit(char::is_whitespace).next().unwrap_or("");
        let after = &rest[eq + 1..];
        let (value, next) = if let Some(quoted) = after.strip_prefix('"') {
            let mut value = String::new();
            let mut chars = quoted.char_indices();
            let mut end = quoted.len();
            while let Some((i, c)) = chars.next() {
                match c {
                    '\\' => match chars.next() {
                        Some((_, 'n' | 'r' | 't')) => value.push(' '),
                        Some((_, escaped)) => value.push(escaped),
                        None => {}
                    },
                    '"' => {
                        end = i + 1;
                        break;
                    }
                    _ => value.push(c),
                }
            }
            (value, &quoted[end..])
        } else {
            let end = after.find(char::is_whitespace).unwrap_or(after.len());
            (after[..end].to_string(), &after[end..])
        };
        if !key.is_empty() {
            fields.push((key, value));
        }
        rest = next;
    }
    fields
}

/// The working-tree diff, for a leg with no shell to fetch it. None outside a
/// git repo. Capped, but well past what a review reads: kimi pages through the
/// file with Read, so size no longer crowds the request out of the prompt.
fn diff_for_prompt(repo: &Path) -> Option<String> {
    const MAX: usize = 4_000_000;
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let status = git(&["status", "--short"])?;
    // No external diff driver and no textconv: either is a user-configured
    // program, run here outside the agent's controls and before its timeout.
    // HEAD does not exist in a repo with no commits yet; git's empty tree does
    // in every repo, and diffing against it shows the whole index.
    const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
    let diff = git(&["diff", "HEAD", "--no-color", "--no-ext-diff", "--no-textconv"])
        .or_else(|| git(&["diff", EMPTY_TREE, "--no-color", "--no-ext-diff", "--no-textconv"]))
        .unwrap_or_default();
    let mut diff = diff;
    if diff.len() > MAX {
        let mut cut = MAX;
        while !diff.is_char_boundary(cut) {
            cut -= 1;
        }
        diff.truncate(cut);
        diff.push_str("\n[diff truncated]\n");
    }
    Some(format!(
        "git status --short:\n{status}\ngit diff HEAD:\n{diff}"
    ))
}

/// Write the working-tree diff into the scratch dir for kimi to read, and
/// return its path. None outside a git repo, or when it could not be written.
pub fn diff_file(repo: &Path) -> Option<PathBuf> {
    let path = home()?.join("diff.txt");
    std::fs::write(&path, diff_for_prompt(repo)?).ok()?;
    Some(path)
}

/// Prompts longer than this go to kimi as a file (see `decorate_prompt`).
const INLINE_PROMPT_MAX: usize = 8 * 1024;

/// Write a prompt argv cannot carry into the scratch dir and return its path:
/// a long one, and on Windows any with a newline, which a .cmd shim (gg's
/// among them) cuts off. None when it fits inline, or when it could not be
/// written (then it goes inline and the spawn reports the failure).
pub fn request_file(prompt: &str) -> Option<PathBuf> {
    if prompt.len() <= INLINE_PROMPT_MAX && !(cfg!(windows) && prompt.contains('\n')) {
        return None;
    }
    let path = home()?.join("request.txt");
    std::fs::write(&path, prompt).ok()?;
    Some(path)
}

/// The answer out of `--output-format stream-json`: one JSON object per line,
/// an assistant message per step, the steps that call a tool carrying
/// `tool_calls`. The last assistant message without them is the final answer -
/// what `--final-message-only` gave on the old CLI. Text mode has no such cut:
/// it prints every step, and the final one tends to restate the earlier ones.
///
/// A run that ends on a tool call has no such message, so then the last
/// assistant message is the best there is. Hook output arrives as assistant
/// messages too and is skipped (see `is_hook_result`). Output that is not
/// JSON lines at all comes back as it was; JSON with no answer in it comes
/// back empty, not as meta lines posing as a review.
pub fn final_message(out: &str) -> String {
    let mut any_json = false;
    let mut last = None;
    let mut last_final = None;
    for line in out.lines() {
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        any_json = true;
        if msg["role"] != "assistant" {
            continue;
        }
        let text = content_text(&msg["content"]);
        if text.trim().is_empty() || is_hook_result(&text) {
            continue;
        }
        let calls_tool = msg["tool_calls"].as_array().is_some_and(|c| !c.is_empty());
        if !calls_tool {
            last_final = Some(text.clone());
        }
        last = Some(text);
    }
    match last_final.or(last) {
        Some(text) => text,
        None if any_json => String::new(),
        None => out.to_string(),
    }
}

/// kimi-code writes a hook's output as an assistant message titled
/// "<Event> hook" (or "<Event> hook blocked") on its own line, then the body.
/// The native leg runs the user's hooks, and a Stop hook would otherwise land
/// after the answer and replace it.
fn is_hook_result(text: &str) -> bool {
    let title = text.split("\n\n").next().unwrap_or("");
    let event = title
        .strip_suffix(" hook")
        .or_else(|| title.strip_suffix(" hook blocked"));
    event.is_some_and(|e| {
        e.chars().next().is_some_and(|c| c.is_ascii_uppercase())
            && e.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

/// A message's content: a plain string, or a list of parts whose text parts
/// are joined.
fn content_text(content: &serde_json::Value) -> String {
    match content {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(parts) => parts
            .iter()
            .filter(|p| p["type"] == "text")
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::{cause_from_session_log, failure_cause, final_message, sessions_before};

    // From a kimi-code 2.9.0 session log, 2026-12-07.
    const QUOTA: &str = r#"2026-12-07T08:36:27.074Z INFO  llm config  turnStep=0.1 provider=openai model=kimi-for-coding modelAlias=kimi-code/kimi-for-coding thinkingEffort=max systemPromptChars=202 toolCount=6
2026-12-07T08:36:27.074Z INFO  llm request  turnStep=0.1
2026-12-07T08:36:28.065Z WARN  llm request failed  turnStep=0.1 model=kimi-code/kimi-for-coding errorName=quota_exhausted errorMessage="You've reached your monthly usage limit for this billing cycle. Your quota will reset in the next cycle." statusCode=429
2026-12-07T08:36:29.065Z WARN  llm request failed  turnStep=0.1 model=kimi-code/kimi-for-coding errorName=quota_exhausted errorMessage="You've reached your monthly usage limit for this billing cycle. Your quota will reset in the next cycle." statusCode=429"#;

    #[test]
    fn a_spent_quota_is_named_once() {
        assert_eq!(
            cause_from_session_log(QUOTA).as_deref(),
            Some("quota_exhausted (429): You've reached your monthly usage limit for this billing cycle. Your quota will reset in the next cycle.")
        );
    }

    #[test]
    fn quotes_inside_a_message_survive() {
        let log = r#"t WARN  llm request failed  errorName=auth errorMessage="token \"x\" expired" statusCode=401"#;
        assert_eq!(cause_from_session_log(log).as_deref(), Some(r#"auth (401): token "x" expired"#));
    }

    #[test]
    fn an_error_line_without_fields_is_kept() {
        let log = "2026-12-07T08:36:28Z ERROR provider crashed\n2026-12-07T08:36:28Z INFO  fine";
        assert_eq!(cause_from_session_log(log).as_deref(), Some("provider crashed"));
    }

    #[test]
    fn a_log_with_no_failure_says_nothing() {
        assert_eq!(cause_from_session_log("t INFO  llm request  turnStep=0.1"), None);
    }

    #[test]
    fn the_failure_that_ended_the_turn_comes_first() {
        let log = "t WARN  llm request failed  errorName=rate_limited statusCode=429\n\
                   t WARN  llm request failed  errorName=auth statusCode=401";
        assert_eq!(cause_from_session_log(log).as_deref(), Some("auth (401)\nrate_limited (429)"));
    }

    #[test]
    fn a_failed_request_beats_a_stray_error_line() {
        let log = "t ERROR mcp server \"x\" failed to start\n\
                   t WARN  llm request failed  errorName=quota_exhausted statusCode=429";
        assert_eq!(cause_from_session_log(log).as_deref(), Some("quota_exhausted (429)"));
    }

    #[test]
    fn only_warn_and_error_lines_count() {
        let log = "t INFO  retry ok  errorName=timeout\nt INFO  saw an ERROR in the output";
        assert_eq!(cause_from_session_log(log), None);
    }

    #[test]
    fn empty_fields_and_escapes_are_handled() {
        let log = "t\tWARN  llm request failed\terrorName=\"\" statusCode=502 errorMessage=\"Bad\\nGateway\"";
        assert_eq!(cause_from_session_log(log).as_deref(), Some("error (502): Bad Gateway"));
    }

    // From the November kimi-code logs: a JSON blob in a quoted field.
    #[test]
    fn an_escaped_json_field_does_not_derail_the_rest() {
        let log = r#"t WARN  llm request failed  errorName=APIProviderQuotaExhaustedError diagnostics="{\"requestId\":\"r=1\"}" errorMessage="5-hour limit" statusCode=429"#;
        assert_eq!(
            cause_from_session_log(log).as_deref(),
            Some("APIProviderQuotaExhaustedError (429): 5-hour limit")
        );
    }

    #[test]
    fn reads_only_the_session_this_attempt_added() {
        let root = std::env::temp_dir().join(format!("pmt-kimi-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("repo");
        let other = root.join("other");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let share = root.join("share");
        let session = |wd: &str, id: &str, cwd: &std::path::Path, created: u64, failed: bool| {
            let dir = share.join("sessions").join(wd).join(id);
            std::fs::create_dir_all(dir.join("logs")).unwrap();
            let state = serde_json::json!({
                "cwd": cwd, "createdAt": created,
                "lastTurnReason": if failed { "failed" } else { "end_turn" },
            });
            std::fs::write(dir.join("state.json"), state.to_string()).unwrap();
            let log = format!("t WARN  llm request failed  errorName={id} statusCode=1");
            std::fs::write(dir.join("logs").join("kimi-code.log"), log).unwrap();
        };
        // There before the attempt, newer stamp and all: never read.
        session("wd_repo", "old", &repo, 9_000, true);
        let before = sessions_before(&share);
        assert_eq!(before.len(), 1);
        session("wd_other", "elsewhere", &other, 1_000, true);
        session("wd_repo", "user_later", &repo, 3_000, true);
        session("wd_repo", "ours", &repo, 2_000, true);
        session("wd_repo", "fine_earlier", &repo, 1_500, false);
        // Failed beats not failed, then the earliest wins.
        assert_eq!(failure_cause(&share, &repo, &before).as_deref(), Some("ours (1)"));
        assert_eq!(failure_cause(&root.join("nowhere"), &repo, &before), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    // Captured from kimi-code 2.6.0, session id shortened.
    const RUN: &str = r#"{"role":"meta","type":"system.version","version":"2.6.0"}
{"role":"assistant","content":"checking","tool_calls":[{"type":"function","id":"t1","function":{"name":"Read","arguments":"{\"path\":\"a.txt\"}"}}]}
{"role":"tool","tool_call_id":"t1","content":"1\thello"}
{"role":"assistant","content":"checking\n```text\nhello\n```\nThe file's exact content is `hello`."}
{"role":"meta","type":"session.resume_hint","session_id":"s1","command":"kimi -r s1","content":"To resume this session: kimi -r s1"}"#;

    #[test]
    fn keeps_only_the_final_answer() {
        assert_eq!(
            final_message(RUN),
            "checking\n```text\nhello\n```\nThe file's exact content is `hello`."
        );
    }

    #[test]
    fn cut_off_mid_tool_call_keeps_the_last_step() {
        let cut = RUN.lines().take(3).collect::<Vec<_>>().join("\n");
        assert_eq!(final_message(&cut), "checking");
    }

    #[test]
    fn content_parts_are_joined() {
        let out = r#"{"role":"assistant","content":[{"type":"text","text":"a"},{"type":"image_url"},{"type":"text","text":"b"}]}"#;
        assert_eq!(final_message(out), "ab");
    }

    #[test]
    fn hook_output_does_not_replace_the_answer() {
        let out = format!("{RUN}\n{}", r#"{"role":"assistant","content":"Stop hook\n\nformatted 3 files"}"#);
        assert_eq!(
            final_message(&out),
            "checking\n```text\nhello\n```\nThe file's exact content is `hello`."
        );
    }

    #[test]
    fn meta_lines_alone_are_no_answer() {
        let out = RUN.lines().filter(|l| l.contains(r#""role":"meta""#)).collect::<Vec<_>>().join("\n");
        assert_eq!(final_message(&out), "");
    }

    #[test]
    fn non_json_output_passes_through() {
        let out = "Error code: 402 - not enough credits";
        assert_eq!(final_message(out), out);
    }
}
