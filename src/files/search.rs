//! Parallel filesystem walking for search and size (same caps/timeouts as v1,
//! but the walk itself runs on the blocking pool, several directories at a time).

use super::{FResult, FileError, MAX_WALK_ENTRIES, SEARCH_TIMEOUT};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct WalkBudget {
    entries: AtomicU64, // entries seen
    deadline: Instant,
    truncated: AtomicBool,
}

impl WalkBudget {
    fn new(timeout: f64) -> Self {
        WalkBudget {
            entries: AtomicU64::new(0),
            deadline: Instant::now() + Duration::from_secs_f64(timeout.max(0.1)),
            truncated: AtomicBool::new(false),
        }
    }
    fn spent(&self) -> bool {
        self.truncated.load(Ordering::Relaxed)
            || self.entries.load(Ordering::Relaxed) >= MAX_WALK_ENTRIES as u64
            || Instant::now() > self.deadline
    }
}

type VisitFn = Arc<dyn Fn(&WalkedEntry, &WalkBudget) + Send + Sync>;

struct WalkedEntry {
    path: PathBuf,
    size: u64,
    mtime: i64,
    is_dir: bool,
}

type ScanItem = (PathBuf, Option<ScanMeta>);
type ScanMeta = (u64, i64, bool);

fn scan_dir(dir: &Path) -> Vec<ScanItem> {
    // (child_path, metadata) with is_dir; metadata None for symlinks (skipped)
    let mut out = Vec::new();
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(_) => return out,
    };
    for de in rd.flatten() {
        let Ok(md) = de.metadata() else { continue };
        if md.file_type().is_symlink() {
            continue; // never follow symlinks, same as v1
        }
        let is_dir = md.is_dir();
        let mtime = md
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        out.push((de.path(), Some((md.len(), mtime, is_dir))));
    }
    out
}

/// Breadth-first parallel walk. `visit` runs on blocking threads for every
/// regular file and directory.
async fn walk(start: PathBuf, timeout: f64, visit: VisitFn) -> bool {
    let budget = Arc::new(WalkBudget::new(timeout));
    let mut frontier: Vec<PathBuf> = vec![start];
    while !frontier.is_empty() && !budget.spent() {
        let mut handles = Vec::with_capacity(frontier.len());
        for dir in frontier.drain(..) {
            let budget = budget.clone();
            let visit = visit.clone();
            handles.push(tokio::task::spawn_blocking(move || {
                let mut next: Vec<PathBuf> = Vec::new();
                let entries = scan_dir(&dir);
                for (path, meta) in entries {
                    let Some((size, mtime, is_dir)) = meta else {
                        continue;
                    };
                    let count = budget.entries.fetch_add(1, Ordering::Relaxed) + 1;
                    if count > MAX_WALK_ENTRIES as u64 {
                        budget.truncated.store(true, Ordering::Relaxed);
                        break;
                    }
                    if budget.truncated.load(Ordering::Relaxed) {
                        // another worker hit a cap (result limit) — stop early
                        break;
                    }
                    if is_dir {
                        next.push(path.clone());
                    }
                    if Instant::now() > budget.deadline {
                        budget.truncated.store(true, Ordering::Relaxed);
                        break;
                    }
                    visit(
                        &WalkedEntry {
                            path,
                            size,
                            mtime,
                            is_dir,
                        },
                        &budget,
                    );
                }
                next
            }));
        }
        for h in handles {
            if let Ok(mut next) = h.await {
                frontier.append(&mut next);
            }
        }
    }
    budget.truncated.load(Ordering::Relaxed)
}

// ---- folder size -----------------------------------------------------------

pub async fn dir_size(root: &Path, rel: &str, timeout: f64, cap: u64) -> FResult<Value> {
    let path = super::resolve(root, Some(rel), true)?;
    if !path.is_dir() {
        return Err(FileError("Not a directory".into()));
    }
    let bytes = Arc::new(AtomicU64::new(0));
    let files = Arc::new(AtomicU64::new(0));
    let dirs = Arc::new(AtomicU64::new(0));
    let b2 = bytes.clone();
    let f2 = files.clone();
    let d2 = dirs.clone();
    let truncated = walk(
        path,
        timeout,
        Arc::new(move |e, _budget| {
            if e.is_dir {
                d2.fetch_add(1, Ordering::Relaxed);
            } else {
                f2.fetch_add(1, Ordering::Relaxed);
                b2.fetch_add(e.size, Ordering::Relaxed);
            }
        }),
    )
    .await;
    let _ = cap; // entries cap enforced by the shared budget (MAX_WALK_ENTRIES)
    Ok(json!({
        "path": super::rel_name(root, &std::path::PathBuf::from(&rel)),
        "bytes": bytes.load(Ordering::Relaxed),
        "files": files.load(Ordering::Relaxed),
        "dirs": dirs.load(Ordering::Relaxed),
        "truncated": truncated,
    }))
}

// ---- name search -------------------------------------------------------------

/// Python fnmatch.translate equivalent (case handled by the caller).
pub fn fnmatch_to_regex(pat: &str) -> String {
    // anchored like Python's fnmatch.translate + re.match combination
    let mut out = String::from("(?s:^");
    let mut chars = pat.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' => out.push_str(".*"),
            '?' => out.push('.'),
            '[' => {
                let mut class = String::from("[");
                let mut neg = false;
                if let Some('!') = chars.peek() {
                    chars.next();
                    neg = true;
                }
                if let Some(']') = chars.peek() {
                    chars.next();
                    class.push('\\');
                    class.push(']');
                }
                let mut closed = false;
                for cc in chars.by_ref() {
                    if cc == ']' {
                        closed = true;
                        break;
                    }
                    if cc == '\\' || cc == '^' || cc == '-' {
                        class.push('\\');
                    }
                    class.push(cc);
                }
                if !closed {
                    out.push_str("\\[");
                    continue;
                }
                class.insert(1, if neg { '^' } else { '\0' });
                if !neg {
                    class.remove(1);
                }
                class.push(']');
                out.push_str(&class);
            }
            _ => {
                // escape ASCII punctuation only; non-ASCII letters stay as-is
                if c.is_ascii() && !c.is_ascii_alphanumeric() {
                    out.push('\\');
                }
                out.push(c);
            }
        }
    }
    out.push_str(")\\z");
    out
}

pub async fn search_name(
    root: &Path,
    rel: &str,
    query: &str,
    glob_mode: bool,
    max_results: usize,
) -> FResult<Value> {
    if query.is_empty() {
        return Err(FileError("Empty search query".into()));
    }
    let start = super::resolve(root, Some(rel), true)?;
    let needle = query.to_lowercase();
    let rx = if glob_mode {
        Some(Arc::new(
            regex::Regex::new(&fnmatch_to_regex(&needle))
                .map_err(|e| FileError(format!("Invalid regular expression: {e}")))?,
        ))
    } else {
        None
    };
    let results: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let root2 = root.to_path_buf();
    let r2 = results.clone();
    let truncated = walk(
        start,
        SEARCH_TIMEOUT,
        Arc::new(move |e, budget| {
            let name = e
                .path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let name_l = name.to_lowercase();
            let hit = match &rx {
                Some(rx) => rx.is_match(&name_l),
                None => name_l.contains(&needle),
            };
            if hit {
                let mut results = r2.lock().unwrap();
                if results.len() >= max_results {
                    // v1 stops the whole walk once the cap is hit
                    budget.truncated.store(true, Ordering::Relaxed);
                    return;
                }
                let path_rel = super::rel_name(&root2, &e.path);
                results.push(json!({
                    "path": path_rel,
                    "name": name,
                    "dir": e.is_dir,
                    "size": if e.is_dir { Value::Null } else { json!(e.size) },
                    "mtime": e.mtime,
                }));
            }
        }),
    )
    .await;
    let results = results.lock().unwrap();
    let truncated = truncated || results.len() >= max_results;
    Ok(json!({
        "query": query,
        "glob": glob_mode,
        "results": results.clone(),
        "truncated": truncated,
        "count": results.len(),
    }))
}

// ---- content search ------------------------------------------------------------

fn decode_for_search(data: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(data) {
        return s.to_string();
    }
    let (cow, _enc, had_errors) = encoding_rs::WINDOWS_1256.decode(data);
    if !had_errors {
        return cow.into_owned();
    }
    data.iter().map(|&b| b as char).collect() // latin-1, never fails
}

fn ext_matches_include(name: &str, includes: &[regex::Regex]) -> bool {
    let name_l = name.to_lowercase();
    includes.iter().any(|rx| rx.is_match(&name_l))
}

#[allow(clippy::too_many_arguments)]
pub async fn search_content(
    root: &Path,
    rel: &str,
    query: &str,
    regex_mode: bool,
    case_sensitive: bool,
    include: &str,
    max_results: usize,
    max_file_size: u64,
) -> FResult<Value> {
    if query.is_empty() {
        return Err(FileError("Empty search query".into()));
    }
    let start = super::resolve(root, Some(rel), true)?;
    let pattern = if regex_mode {
        query.to_string()
    } else {
        regex::escape(query)
    };
    let mut rx_builder = regex::RegexBuilder::new(&pattern);
    rx_builder.case_insensitive(!case_sensitive);
    let rx = Arc::new(
        rx_builder
            .build()
            .map_err(|e| FileError(format!("Invalid regular expression: {e}")))?,
    );
    let includes: Vec<regex::Regex> = include
        .split(',')
        .filter_map(|pat| {
            let pat = pat.trim();
            if pat.is_empty() {
                return None;
            }
            let mut b = regex::RegexBuilder::new(&fnmatch_to_regex(&pat.to_lowercase()));
            b.case_insensitive(true);
            b.build().ok()
        })
        .collect();

    let results: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let stats_files = Arc::new(AtomicU64::new(0));
    let stats_bytes = Arc::new(AtomicU64::new(0));
    let root2 = root.to_path_buf();
    let r2 = results.clone();
    let sf2 = stats_files.clone();
    let sb2 = stats_bytes.clone();

    let truncated = walk(
        start,
        SEARCH_TIMEOUT,
        Arc::new(move |e, budget| {
            if e.is_dir {
                return;
            }
            let name = e
                .path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let ext = name.rfind('.').map(|i| name[i + 1..].to_lowercase());
            if let Some(ext) = ext {
                if crate::files::is_text_skip_ext(&ext) {
                    return;
                }
            }
            if !includes.is_empty() && !ext_matches_include(&name, &includes) {
                return;
            }
            if e.size > max_file_size {
                return;
            }
            let Ok(data) = std::fs::read(&e.path) else {
                return;
            };
            if data[..data.len().min(8192)].contains(&0) {
                return; // binary
            }
            sf2.fetch_add(1, Ordering::Relaxed);
            sb2.fetch_add(data.len() as u64, Ordering::Relaxed);
            let base = super::rel_name(&root2, &e.path);
            let text = decode_for_search(&data);
            let mut results = r2.lock().unwrap();
            if results.len() >= max_results {
                // v1 stops the whole walk once the cap is hit
                budget.truncated.store(true, Ordering::Relaxed);
                return;
            }
            for (idx, line) in text.split('\n').enumerate() {
                if rx.is_match(line) {
                    let text_snip: String = line.trim().chars().take(400).collect();
                    results.push(json!({
                        "path": base,
                        "name": name,
                        "line": idx + 1,
                        "text": text_snip,
                    }));
                    if results.len() >= max_results {
                        budget.truncated.store(true, Ordering::Relaxed);
                        break;
                    }
                }
            }
        }),
    )
    .await;

    let results = results.lock().unwrap();
    let truncated = truncated || results.len() >= max_results;
    Ok(json!({
        "query": query,
        "regex": regex_mode,
        "results": results.clone(),
        "truncated": truncated,
        "count": results.len(),
        "scanned_files": stats_files.load(Ordering::Relaxed),
        "scanned_bytes": stats_bytes.load(Ordering::Relaxed),
    }))
}
