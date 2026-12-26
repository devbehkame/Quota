//! Tokens used this week, counted from the logs Claude Code and Codex keep on
//! this PC (the same numbers their own usage reports add up). Only read; nothing
//! is sent anywhere. Only files changed since the window started are opened.
//! The app decides where each window (week, 5-hour session) starts, since it
//! notices early resets, and calls [`for_account`] after each refresh. The logs
//! can run to hundreds of megabytes, so what they hold is kept in a [`LogCache`]
//! and only what was added since the last refresh is read.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Utc};
use memchr::memmem;
use serde::Deserialize;
use serde_json::Value;

use crate::util::timestamp;
use crate::{Account, Meter, ProviderKind, TokenUsage};

/// The weekly limit that defines "this week": Claude's all-models week, else the
/// first weekly gauge.
pub fn weekly_meter(meters: &[Meter]) -> Option<&Meter> {
    meters
        .iter()
        .find(|m| m.label == "Weekly · all models")
        .or_else(|| meters.iter().find(|m| m.label.starts_with("Weekly")))
}

/// The 5-hour session limit.
pub fn session_meter(meters: &[Meter]) -> Option<&Meter> {
    meters.iter().find(|m| m.label.starts_with("Session"))
}

/// A Claude Code sign-in seen on this PC: from this time on, this email was signed in.
pub type Login = (DateTime<Utc>, String);

/// Whether a reply logged at `ts` was made while `email` was signed in, going by
/// the sign-ins seen. Replies from before the first one seen count as its.
pub fn made_by(logins: &[Login], email: &str, ts: DateTime<Utc>) -> bool {
    let at = logins.iter().rev().find(|(t, _)| *t <= ts).or(logins.first());
    at.is_none_or(|(_, e)| e == email)
}

/// What one account's logs held when they were last read.
#[derive(Default)]
pub struct LogCache {
    claude: HashMap<PathBuf, Log<Reply>>,
    codex: HashMap<PathBuf, Log<Total>>,
}

/// Tokens this account's local tool logged since each of `sinces`, in the same
/// order; `None` when it keeps no logs on this PC. Claude replies are counted
/// only when `keep` accepts their time. Blocking: the first read of the logs can
/// be large, so call it off the async threads.
pub fn for_account(
    account: &Account,
    cache: &mut LogCache,
    sinces: &[DateTime<Utc>],
    keep: &dyn Fn(DateTime<Utc>) -> bool,
) -> Option<Vec<TokenUsage>> {
    let over = account.data_path.as_deref();
    match account.kind {
        ProviderKind::ClaudePlan => {
            Some(claude(cache, &super::config_dir(over, "CLAUDE_CONFIG_DIR", ".claude")?, sinces, keep))
        }
        ProviderKind::CodexPlan => Some(codex(cache, &super::codex_plan::sessions_dir(over)?, sinces)),
        _ => None,
    }
}

/// Tokens spent in one project.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectUsage {
    /// The folder its sessions were started in. Empty when the logs don't say.
    pub folder: String,
    pub tokens: TokenUsage,
}

/// Like [`for_account`], from one moment on and split by project, most used
/// first. Give it a cache of its own: one only holds the logs of its last window.
pub fn by_project(
    account: &Account,
    cache: &mut LogCache,
    since: DateTime<Utc>,
    keep: &dyn Fn(DateTime<Utc>) -> bool,
) -> Option<Vec<ProjectUsage>> {
    let over = account.data_path.as_deref();
    match account.kind {
        ProviderKind::ClaudePlan => {
            Some(claude_projects(cache, &super::config_dir(over, "CLAUDE_CONFIG_DIR", ".claude")?, since, keep))
        }
        ProviderKind::CodexPlan => Some(codex_projects(cache, &super::codex_plan::sessions_dir(over)?, since)),
        _ => None,
    }
}

fn empty(sinces: &[DateTime<Utc>]) -> Vec<TokenUsage> {
    sinces.iter().map(|&since| TokenUsage { since, ..Default::default() }).collect()
}

fn earliest(sinces: &[DateTime<Utc>]) -> DateTime<Utc> {
    sinces.iter().copied().min().unwrap_or_else(Utc::now)
}

/// `.jsonl` files under `dir` changed at or after `since`.
fn logs_since(dir: &Path, since: DateTime<Utc>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), 0u8)];
    while let Some((d, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let p = e.path();
            if ft.is_dir() && depth < 5 {
                stack.push((p, depth + 1));
            } else if ft.is_file() && p.extension().is_some_and(|x| x == "jsonl") {
                let m = e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
                if DateTime::<Utc>::from(m) >= since {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// How much of the text before the point read up to is remembered, to tell a log
/// that grew from one that was rewritten.
const SEEN_TAIL: usize = 256;

trait Timed {
    fn timestamp(&self) -> Option<DateTime<Utc>>;
}

/// The entries of one log file, and how far it has been read.
struct Log<T> {
    /// The folder the tool was in when the log began.
    folder: Option<String>,
    /// Size and write time when last read.
    stamp: Option<(u64, SystemTime)>,
    /// The end of the last whole line read, and the text just before it.
    offset: u64,
    tail: Vec<u8>,
    entries: Vec<T>,
    /// Only complete lines with known, nondecreasing timestamps can be searched.
    ordered: bool,
    /// From a last line with no line break yet; it's read again next time.
    unfinished: Option<T>,
}

impl<T> Default for Log<T> {
    fn default() -> Self {
        Log { folder: None, stamp: None, offset: 0, tail: Vec::new(), entries: Vec::new(), ordered: true, unfinished: None }
    }
}

impl<T: Timed> Log<T> {
    /// Reads what was added since the last time. Only lines containing `needle` are parsed.
    fn update(&mut self, path: &Path, needle: &memmem::Finder, parse: fn(&[u8]) -> Option<T>) -> std::io::Result<()> {
        let mut file = File::open(path)?;
        // Asked of the open file: a folder listing can lag behind a file that's still being written.
        let meta = file.metadata()?;
        let stamp = (meta.len(), meta.modified().unwrap_or(SystemTime::UNIX_EPOCH));
        if self.stamp == Some(stamp) {
            return Ok(());
        }
        if !self.continues(&mut file, meta.len())? {
            *self = Log::default();
            file.seek(SeekFrom::Start(0))?;
        }
        self.unfinished = None;
        let mut reader = BufReader::with_capacity(256 * 1024, file);
        let mut line = Vec::new();
        let cwd = memmem::Finder::new("\"cwd\"");
        while reader.read_until(b'\n', &mut line)? > 0 {
            if self.folder.is_none() && cwd.find(&line).is_some() {
                self.folder = parse_folder(&line);
            }
            let entry = needle.find(&line).and_then(|_| parse(&line));
            if line.last() != Some(&b'\n') {
                self.unfinished = entry;
                break;
            }
            if let Some(entry) = entry {
                self.ordered &= entry.timestamp().is_some_and(|at| {
                    self.entries.last().and_then(Timed::timestamp).is_none_or(|previous| previous <= at)
                });
                self.entries.push(entry);
            }
            self.offset += line.len() as u64;
            self.tail.extend_from_slice(&line[line.len().saturating_sub(SEEN_TAIL)..]);
            self.tail.drain(..self.tail.len().saturating_sub(SEEN_TAIL));
            line.clear();
        }
        self.stamp = Some(stamp);
        Ok(())
    }

    /// Whether `file` still has what was read before, leaving it at the first unread byte.
    fn continues(&self, file: &mut File, len: u64) -> std::io::Result<bool> {
        if len < self.offset {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(self.offset - self.tail.len() as u64))?;
        let mut now = vec![0; self.tail.len()];
        file.read_exact(&mut now)?;
        Ok(now == self.tail)
    }

    fn split_at_time(&self, since: DateTime<Utc>) -> Option<usize> {
        self.ordered.then(|| self.entries.partition_point(|e| e.timestamp().is_some_and(|at| at < since)))
    }
}

/// Brings `logs` up to date with the files changed since `since`, and returns
/// what they hold, file by file.
fn read_logs<'a, T: Timed>(
    logs: &'a mut HashMap<PathBuf, Log<T>>,
    dir: &Path,
    since: DateTime<Utc>,
    needle: &str,
    parse: fn(&[u8]) -> Option<T>,
) -> Vec<(PathBuf, &'a Log<T>)> {
    let paths = logs_since(dir, since);
    let current: HashSet<&PathBuf> = paths.iter().collect();
    logs.retain(|path, _| current.contains(path));
    let needle = memmem::Finder::new(needle);
    for path in &paths {
        // One that can't be read now (gone, or locked) is tried again next time.
        let log = match logs.get_mut(path) {
            Some(log) => log,
            None => logs.entry(path.clone()).or_default(),
        };
        let _ = log.update(path, &needle, parse);
    }
    let logs = &*logs;
    paths.into_iter().filter_map(|path| logs.get(&path).map(|log| (path, log))).collect()
}

/// The working folder in a log line: Claude Code writes it on most lines, Codex
/// where the session starts.
fn parse_folder(line: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    struct Line {
        cwd: Option<String>,
        payload: Option<Payload>,
    }
    #[derive(Deserialize)]
    struct Payload {
        cwd: Option<String>,
    }
    let v: Line = serde_json::from_slice(line).ok()?;
    v.cwd.or(v.payload.and_then(|p| p.cwd)).filter(|folder| !folder.is_empty())
}

fn n(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

/// One reply in a Claude Code log.
struct Reply {
    at: DateTime<Utc>,
    /// Its message and request ids, hashed; `None` when it has neither.
    key: Option<u64>,
    input: u64,
    output: u64,
    cache_write: u64,
    cache_read: u64,
}

impl Timed for Reply {
    fn timestamp(&self) -> Option<DateTime<Utc>> {
        Some(self.at)
    }
}

fn parse_reply(line: &[u8]) -> Option<Reply> {
    // Only these fields are decoded: the rest of a line is the conversation itself.
    #[derive(Deserialize)]
    struct Line {
        #[serde(default)]
        timestamp: Value,
        #[serde(default, rename = "type")]
        kind: Value,
        #[serde(default, rename = "requestId")]
        request: Value,
        message: Option<Message>,
    }
    #[derive(Deserialize)]
    struct Message {
        #[serde(default)]
        id: Value,
        usage: Option<Used>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Used {
        input_tokens: Value,
        output_tokens: Value,
        cache_creation_input_tokens: Value,
        cache_read_input_tokens: Value,
    }
    let v: Line = serde_json::from_slice(line).ok()?;
    if v.kind.as_str() != Some("assistant") {
        return None;
    }
    let at = timestamp(&v.timestamp)?;
    let message = v.message?;
    let used = message.usage?;
    let ids = (message.id.as_str().unwrap_or(""), v.request.as_str().unwrap_or(""));
    let key = (ids != ("", "")).then(|| {
        let mut hasher = DefaultHasher::new();
        ids.hash(&mut hasher);
        hasher.finish()
    });
    Some(Reply {
        at,
        key,
        input: n(&used.input_tokens),
        output: n(&used.output_tokens),
        cache_write: n(&used.cache_creation_input_tokens),
        cache_read: n(&used.cache_read_input_tokens),
    })
}

/// Claude Code: `projects/**/<session>.jsonl`, one line per reply with its
/// `message.usage`. A reply can be written more than once (streaming, resumed
/// sessions), so each message/request pair is counted once.
fn unique_replies<'a>(
    log: &'a Log<Reply>,
    since: DateTime<Utc>,
    keep: &'a dyn Fn(DateTime<Utc>) -> bool,
    seen: &'a mut HashSet<u64>,
) -> impl Iterator<Item = &'a Reply> {
    let first = log.split_at_time(since).unwrap_or(0);
    log.entries[first..].iter().chain(&log.unfinished).filter(move |reply| {
        reply.at >= since && keep(reply.at) && reply.key.is_none_or(|key| seen.insert(key))
    })
}

fn add_reply(t: &mut TokenUsage, reply: &Reply) {
    t.input += reply.input;
    t.output += reply.output;
    t.cache_write += reply.cache_write;
    t.cache_read += reply.cache_read;
}

fn claude(
    cache: &mut LogCache,
    config_dir: &Path,
    sinces: &[DateTime<Utc>],
    keep: &dyn Fn(DateTime<Utc>) -> bool,
) -> Vec<TokenUsage> {
    let mut out = empty(sinces);
    let mut seen = HashSet::new();
    let since = earliest(sinces);
    for (_, log) in read_logs(&mut cache.claude, &config_dir.join("projects"), since, "\"usage\"", parse_reply) {
        for reply in unique_replies(log, since, keep, &mut seen) {
            out.iter_mut().filter(|t| reply.at >= t.since).for_each(|t| add_reply(t, reply));
        }
    }
    out
}

/// Claude Code keeps the logs of each project in a folder named after the
/// project's path, with everything but letters and digits replaced. A session
/// can move to other folders, so that name says which of them the project is.
fn claude_projects(
    cache: &mut LogCache,
    config_dir: &Path,
    since: DateTime<Utc>,
    keep: &dyn Fn(DateTime<Utc>) -> bool,
) -> Vec<ProjectUsage> {
    let dir = config_dir.join("projects");
    let mut projects: HashMap<String, ProjectUsage> = HashMap::new();
    let mut seen = HashSet::new();
    for (path, log) in read_logs(&mut cache.claude, &dir, since, "\"usage\"", parse_reply) {
        let mut replies = unique_replies(log, since, keep, &mut seen).peekable();
        // Only sessions with matching replies should influence the folder name.
        if replies.peek().is_none() {
            continue;
        }
        let within = path.strip_prefix(&dir).unwrap_or(&path);
        let name = within.iter().next().unwrap_or_default().to_string_lossy();
        let project = projects.entry(name.to_string()).or_insert_with(|| no_usage(String::new(), since));
        if let Some(folder) = log.folder.as_ref().filter(|folder| **folder != project.folder) {
            if project.folder.is_empty() || named_after(&name, folder) {
                project.folder.clone_from(folder);
            }
        }
        for reply in replies {
            add_reply(&mut project.tokens, reply);
        }
    }
    ranked(projects.into_values())
}

fn named_after(name: &str, folder: &str) -> bool {
    let flat = folder.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' });
    flat.map(|c| c.to_ascii_lowercase()).eq(name.chars().map(|c| c.to_ascii_lowercase()))
}

fn no_usage(folder: String, since: DateTime<Utc>) -> ProjectUsage {
    ProjectUsage { folder, tokens: TokenUsage { since, ..Default::default() } }
}

/// Adds up what belongs to the same folder, most used first.
fn ranked(parts: impl Iterator<Item = ProjectUsage>) -> Vec<ProjectUsage> {
    let mut folders: HashMap<String, ProjectUsage> = HashMap::new();
    for part in parts.filter(|p| p.tokens.total() > 0) {
        let folder = part.folder.trim_start_matches(r"\\?\").trim_end_matches(['/', '\\']);
        // Windows paths are the same whatever their case.
        let key = if folder.contains('\\') { folder.to_lowercase() } else { folder.to_string() };
        let whole = folders.entry(key).or_insert_with(|| no_usage(folder.into(), part.tokens.since));
        whole.tokens.input += part.tokens.input;
        whole.tokens.output += part.tokens.output;
        whole.tokens.cache_write += part.tokens.cache_write;
        whole.tokens.cache_read += part.tokens.cache_read;
    }
    let mut out: Vec<_> = folders.into_values().collect();
    out.sort_by(|a, b| b.tokens.total().cmp(&a.tokens.total()).then_with(|| a.folder.cmp(&b.folder)));
    out
}

/// A Codex session's running total: input without cached, cached input, output.
struct Total {
    at: Option<DateTime<Utc>>,
    tokens: (u64, u64, u64),
}

impl Timed for Total {
    fn timestamp(&self) -> Option<DateTime<Utc>> {
        self.at
    }
}

fn parse_total(line: &[u8]) -> Option<Total> {
    #[derive(Deserialize)]
    struct Line {
        #[serde(default)]
        timestamp: Value,
        payload: Payload,
    }
    #[derive(Deserialize)]
    struct Payload {
        #[serde(default, rename = "type")]
        kind: Value,
        info: Option<Info>,
    }
    #[derive(Deserialize)]
    struct Info {
        total_token_usage: Option<Used>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Used {
        input_tokens: Value,
        cached_input_tokens: Value,
        output_tokens: Value,
    }
    let v: Line = serde_json::from_slice(line).ok()?;
    if v.payload.kind.as_str() != Some("token_count") {
        return None;
    }
    let used = v.payload.info?.total_token_usage?;
    let cached = n(&used.cached_input_tokens);
    let tokens = (n(&used.input_tokens).saturating_sub(cached), cached, n(&used.output_tokens));
    Some(Total { at: timestamp(&v.timestamp), tokens })
}

/// Codex: `sessions/YYYY/MM/DD/rollout-*.jsonl`, whose `token_count` events
/// carry the session's running total. A session's share of the window is its
/// last total minus the total it had when the window started.
fn add_growth(t: &mut TokenUsage, session: &Log<Total>) {
    // The running total just before the window began, and the last one inside it.
    let (mut before, mut last) = ((0, 0, 0), None);
    // On an ordered log, only the entries on either side of the boundary
    // matter. An unterminated last line is always considered separately.
    let scan = if let Some(split) = session.split_at_time(t.since) {
        let (earlier, current) = session.entries.split_at(split);
        if let Some(total) = earlier.last() {
            before = total.tokens;
        }
        last = current.last().map(|total| total.tokens);
        &[][..]
    } else {
        &session.entries[..]
    };
    for total in scan.iter().chain(&session.unfinished) {
        match total.at {
            Some(at) if at < t.since => before = total.tokens,
            _ => last = Some(total.tokens),
        }
    }
    if let Some(last) = last {
        t.input += last.0.saturating_sub(before.0);
        t.cache_read += last.1.saturating_sub(before.1);
        t.output += last.2.saturating_sub(before.2);
    }
}

fn codex(cache: &mut LogCache, sessions_dir: &Path, sinces: &[DateTime<Utc>]) -> Vec<TokenUsage> {
    let mut out = empty(sinces);
    for (_, session) in read_logs(&mut cache.codex, sessions_dir, earliest(sinces), "token_count", parse_total) {
        out.iter_mut().for_each(|t| add_growth(t, session));
    }
    out
}

fn codex_projects(cache: &mut LogCache, sessions_dir: &Path, since: DateTime<Utc>) -> Vec<ProjectUsage> {
    let sessions = read_logs(&mut cache.codex, sessions_dir, since, "token_count", parse_total);
    ranked(sessions.into_iter().map(|(_, session)| {
        let mut project = no_usage(session.folder.clone().unwrap_or_default(), since);
        add_growth(&mut project.tokens, session);
        project
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn replies_go_to_whoever_was_signed_in() {
        let logins: Vec<Login> = vec![(at("2026-10-10T00:00:00Z"), "a@x".into()), (at("2026-10-12T00:00:00Z"), "b@x".into())];
        assert!(made_by(&logins, "a@x", at("2026-10-01T00:00:00Z"))); // before tracking: the first login's
        assert!(made_by(&logins, "a@x", at("2026-10-11T00:00:00Z")));
        assert!(!made_by(&logins, "b@x", at("2026-10-11T00:00:00Z")));
        assert!(made_by(&logins, "b@x", at("2026-10-12T00:00:00Z")));
        assert!(!made_by(&logins, "a@x", at("2026-10-13T00:00:00Z")));
        assert!(made_by(&[], "a@x", at("2026-10-13T00:00:00Z")));
    }

    #[test]
    fn weekly_meter_prefers_all_models() {
        let meters = vec![
            Meter::percent("Session (5-hour)", 10.0, None),
            Meter::percent("Weekly · Opus", 50.0, None),
            Meter::percent("Weekly · all models", 30.0, None),
        ];
        assert_eq!(weekly_meter(&meters).unwrap().label, "Weekly · all models");
        assert_eq!(weekly_meter(&meters[..2]).unwrap().label, "Weekly · Opus");
    }

    /// A folder of logs, removed again at the end of the test.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("quota-logs-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("projects/a")).unwrap();
            Folder(dir)
        }
        fn write(&self, name: &str, text: &str) {
            std::fs::write(self.0.join("projects/a").join(name), text).unwrap();
        }
        fn append(&self, name: &str, text: &str) {
            use std::io::Write;
            let path = self.0.join("projects/a").join(name);
            File::options().append(true).open(path).unwrap().write_all(text.as_bytes()).unwrap();
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn reply(id: &str, ts: &str) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"{ts}","requestId":"r-{id}","message":{{"id":"m-{id}","usage":{{"input_tokens":10,"output_tokens":5,"cache_creation_input_tokens":100,"cache_read_input_tokens":1000}}}}}}"#
        ) + "\n"
    }

    fn total(ts: &str, input: u64, cached: u64, output: u64) -> String {
        format!(
            r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{input},"cached_input_tokens":{cached},"output_tokens":{output}}}}}}}}}"#
        ) + "\n"
    }

    #[test]
    fn claude_counts_each_reply_once() {
        let logs = Folder::new("claude");
        logs.write(
            "one.jsonl",
            &[
                reply("a", "2026-10-13T10:00:00Z"),
                reply("a", "2026-10-13T10:00:00Z"), // written twice
                reply("b", "2026-10-14T10:00:00Z"),
                reply("old", "2026-10-01T10:00:00Z"), // before the window
                r#"{"type":"user","timestamp":"2026-10-13T10:00:00Z","message":{"usage":{"input_tokens":99}}}"#.into(),
            ]
            .concat(),
        );
        logs.write("resumed.jsonl", &reply("b", "2026-10-14T10:00:00Z"));
        let sinces = [at("2026-10-12T00:00:00Z"), at("2026-10-14T00:00:00Z")];
        let mut cache = LogCache::default();
        // The second time, nothing changed and it all comes from the cache.
        for _ in 0..2 {
            let out = claude(&mut cache, &logs.0, &sinces, &|_| true);
            let t = &out[0];
            assert_eq!((t.input, t.output, t.cache_write, t.cache_read), (20, 10, 200, 2000));
            // The later window only has the reply from the 14th.
            let t = &out[1];
            assert_eq!((t.input, t.output, t.cache_write, t.cache_read), (10, 5, 100, 1000));
        }
        // Neither the window nor whose replies count is baked into the cache.
        let only_b = |ts| ts >= at("2026-10-14T00:00:00Z");
        assert_eq!(claude(&mut cache, &logs.0, &sinces, &only_b)[0].input, 10);
        assert_eq!(claude(&mut cache, &logs.0, &[at("2026-09-01T00:00:00Z")], &|_| true)[0].input, 30);
    }

    #[test]
    fn claude_tokens_go_to_the_project_the_session_began_in() {
        let logs = Folder::new("claude-projects");
        let put = |file: &str, lines: &[String]| {
            let path = logs.0.join("projects").join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, lines.concat()).unwrap();
        };
        let moved = |cwd: &str| format!(r#"{{"type":"user","cwd":{cwd:?},"message":{{"content":"cwd"}}}}"#) + "\n";
        let day = "2026-10-13T10:00:00Z";
        // A helper's log starts in a folder the session had moved to.
        put("d--code-shop/s/subagents/a.jsonl", &[moved(r"d:\code\shop\api"), reply("a", day)]);
        put("d--code-shop/s.jsonl", &[moved(r"d:\code\shop"), reply("b", day), moved(r"d:\code\shop\api"), reply("c", day)]);
        // The same folder, with its drive letter written the other way.
        put("D--code-shop2/s.jsonl", &[moved(r"D:\code\shop2"), reply("d", day)]);
        put("d--code-shop2-/s.jsonl", &[moved(r"d:\code\shop2\\"), reply("e", day), reply("a", day)]);
        put("lost/s.jsonl", &[reply("f", day), reply("old", "2026-10-01T10:00:00Z")]);

        let mut cache = LogCache::default();
        for _ in 0..2 {
            let out = claude_projects(&mut cache, &logs.0, at("2026-10-12T00:00:00Z"), &|_| true);
            let all: u64 = out.iter().map(|p| p.tokens.input).sum();
            assert_eq!(all, claude(&mut cache, &logs.0, &[at("2026-10-12T00:00:00Z")], &|_| true)[0].input);
            assert_eq!(all, 60);
            assert_eq!(out.len(), 3);
            assert!(out.iter().any(|p| p.folder == r"d:\code\shop"));
            assert!(out.iter().any(|p| p.folder.eq_ignore_ascii_case(r"d:\code\shop2")));
            let lost = out.iter().find(|p| p.folder.is_empty()).unwrap();
            assert_eq!(lost.tokens.input, 10);
        }
    }

    #[test]
    fn a_growing_log_is_read_on_from_where_it_ended() {
        let logs = Folder::new("grow");
        let since = [at("2026-10-12T00:00:00Z")];
        let mut cache = LogCache::default();
        let mut input = || claude(&mut cache, &logs.0, &since, &|_| true)[0].input;

        logs.write("s.jsonl", &reply("a", "2026-10-13T10:00:00Z"));
        assert_eq!(input(), 10);
        logs.append("s.jsonl", &reply("b", "2026-10-13T11:00:00Z"));
        assert_eq!(input(), 20);

        // Half a line counts once the rest of it is there.
        let line = reply("c", "2026-10-13T12:00:00Z");
        logs.append("s.jsonl", &line[..60]);
        assert_eq!(input(), 20);
        logs.append("s.jsonl", line[60..].trim_end());
        assert_eq!(input(), 30);
        logs.append("s.jsonl", "\n");
        assert_eq!(input(), 30);

        // A log that was replaced is read from the start, whether it got shorter or longer.
        logs.write("s.jsonl", &reply("d", "2026-10-13T13:00:00Z"));
        assert_eq!(input(), 10);
        let longer: String = ["e", "f", "g", "h", "i"].map(|id| reply(id, "2026-10-13T14:00:00Z")).concat();
        logs.write("s.jsonl", &longer);
        assert_eq!(input(), 50);
        std::fs::remove_file(logs.0.join("projects/a/s.jsonl")).unwrap();
        assert_eq!(input(), 0);
    }

    #[test]
    fn codex_keeps_file_order_with_unfinished_missing_or_out_of_order_times() {
        let logs = Folder::new("codex-order");
        let since = [at("2026-10-12T01:00:00Z")];
        let mut cache = LogCache::default();
        let mut input = || codex(&mut cache, &logs.0, &since)[0].input;
        let before = "2026-10-12T00:00:00Z";
        let inside = "2026-10-12T01:00:00Z";
        logs.write("s.jsonl", &total(before, 10, 0, 0));
        logs.append("s.jsonl", total(inside, 50, 0, 0).trim_end());
        assert_eq!(input(), 40);
        logs.append("s.jsonl", "\n");
        logs.append("s.jsonl", &total(inside, 60, 0, 0));
        assert_eq!(input(), 50);
        // A late write updates the baseline, even without a final newline.
        logs.append("s.jsonl", total(before, 30, 0, 0).trim_end());
        assert_eq!(input(), 30);
        logs.append("s.jsonl", "\n");
        assert_eq!(input(), 30);
        // A missing timestamp counts as inside the window.
        logs.write("s.jsonl", &[total(before, 20, 0, 0), total("", 70, 0, 0), total(before, 40, 0, 0)].concat());
        assert_eq!(input(), 30);
    }

    #[test]
    fn codex_takes_the_growth_within_the_window() {
        let logs = Folder::new("codex");
        logs.write(
            "rollout.jsonl",
            &[
                total("2026-10-11T23:00:00Z", 1000, 400, 50), // before the window
                total("2026-10-12T01:00:00Z", 3000, 1400, 150),
                total("2026-10-12T01:00:05Z", 3000, 1400, 150), // repeated
            ]
            .concat(),
        );
        let sinces = [at("2026-10-12T00:00:00Z"), at("2026-10-12T01:30:00Z")];
        let mut cache = LogCache::default();
        let out = codex(&mut cache, &logs.0, &sinces);
        assert_eq!((out[0].input, out[0].cache_read, out[0].output), (1000, 1000, 100));
        assert_eq!(out[1].input, 0);

        logs.append("rollout.jsonl", &total("2026-10-12T02:00:00Z", 5000, 2400, 250));
        let out = codex(&mut cache, &logs.0, &sinces);
        let t = &out[0];
        assert_eq!((t.input, t.cache_read, t.output), (2000, 2000, 200));
        // From 01:30: 1600→2600 input, 1400→2400 cached, 150→250 output.
        let t = &out[1];
        assert_eq!((t.input, t.cache_read, t.output), (1000, 1000, 100));

        // A session goes to the folder it began in, which it says once, at the top.
        let meta = r#"{"type":"session_meta","payload":{"cwd":"/home/me/site"}}"#.to_string() + "\n";
        logs.write("other.jsonl", &[meta, total("2026-10-12T03:00:00Z", 9000, 0, 0)].concat());
        let out = codex_projects(&mut cache, &logs.0, sinces[0]);
        let got: Vec<_> = out.iter().map(|p| (p.folder.as_str(), p.tokens.total())).collect();
        assert_eq!(got, [("/home/me/site", 9000), ("", 4200)]);
    }
}
