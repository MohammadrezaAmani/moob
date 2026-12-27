//! File manager backend: browsing, editing, mutations, size, uploads.
#![allow(dead_code)]
//! Path safety identical to v1: every user path resolves against the root and
//! any escape attempt (`..`, symlink tricks, absolute escapes) is rejected.

pub mod search;
pub mod zipstream;

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const MAX_TEXT_BYTES: usize = 2_000_000; // editor hard limit
pub const MAX_WALK_ENTRIES: usize = 100_000; // per size/search walk
pub const SEARCH_TIMEOUT: f64 = 8.0; // seconds of work
pub const CHUNK: usize = 1 << 18; // 256 KiB streamed chunks

/// Extensions already compressed: store them in ZIPs without deflate.
pub const STORE_EXTS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "webm", "flv", "wmv", "m4v", "mp3", "m4a", "flac", "ogg", "opus",
    "wav", "aac", "wma", "jpg", "jpeg", "png", "gif", "webp", "bmp", "heic", "avif", "zip", "gz",
    "bz2", "xz", "zst", "7z", "rar", "jar", "woff", "woff2", "ttf", "otf",
];

/// Extensions never opened by the content search (binary media):
/// the already-compressed set plus classic binary formats (v1 semantics).
pub const TEXT_SKIP_EXTS_EXTRA: &[&str] = &[
    "exe", "dll", "so", "dylib", "bin", "iso", "deb", "rpm", "o", "a", "pyc", "class", "db",
    "sqlite", "sqlite3", "mo", "eot", "ico", "psd", "ai", "epub",
];

pub fn is_text_skip_ext(ext: &str) -> bool {
    STORE_EXTS.contains(&ext) || TEXT_SKIP_EXTS_EXTRA.contains(&ext)
}

const TEXT_HINT_EXTS: &[&str] = &[
    "", "txt", "md", "log", "ini", "cfg", "conf", "toml", "yaml", "yml", "json", "csv", "tsv",
    "py", "js", "ts", "html", "css", "xml", "sh", "bash", "zsh", "env",
];

/// User-facing file manager error (message goes to the phone as-is).
#[derive(Debug)]
pub struct FileError(pub String);

impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub type FResult<T> = Result<T, FileError>;

fn ferr<T>(msg: impl Into<String>) -> FResult<T> {
    Err(FileError(msg.into()))
}

// ---- path safety --------------------------------------------------------

/// `os.path.realpath` for possibly-nonexistent tails: canonicalize the longest
/// existing prefix, then append the remaining components.
fn realpath_partial(path: &Path) -> PathBuf {
    if let Ok(full) = path.canonicalize() {
        return full;
    }
    let mut best = PathBuf::new();
    let mut best_exists = true;
    let mut remaining: Vec<std::ffi::OsString> = Vec::new();
    let comps: Vec<_> = path
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_os_string()),
            other => {
                best.push(other.as_os_str());
                None
            }
        })
        .collect();
    for comp in comps {
        if best_exists {
            best.push(&comp);
            if best.symlink_metadata().is_err() {
                best.pop();
                best_exists = false;
                remaining.push(comp);
            }
        } else {
            remaining.push(comp);
        }
    }
    let mut best = best.canonicalize().unwrap_or(best);
    for comp in remaining {
        best.push(comp);
    }
    best
}

/// Resolve *user_path* inside *root*; error on any escape.
pub fn resolve(root: &Path, user_path: Option<&str>, must_exist: bool) -> FResult<PathBuf> {
    let raw = (user_path.unwrap_or("")).trim();
    let raw = if raw.is_empty() { "." } else { raw };
    if raw.contains('\0') {
        return ferr("Path contains a NUL byte");
    }
    let candidate = Path::new(raw);
    // normpath-style join (no symlink resolution here)
    let target = if candidate.is_absolute() {
        normpath(candidate)
    } else {
        normpath(&root.join(candidate))
    };
    let real_root = root.canonicalize().map_err(|e| FileError(format!("{e}")))?;
    let real_target = realpath_partial(&target);
    if real_target != real_root && real_target.strip_prefix(&real_root).is_err() {
        return ferr("Path escapes the shared root");
    }
    if must_exist && !real_target.exists() {
        return ferr("No such file or directory");
    }
    Ok(real_target)
}

fn normpath(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

pub fn rel_name(root: &Path, path: &Path) -> String {
    let real_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    match path.strip_prefix(&real_root) {
        Ok(rel) => {
            let s = rel.to_string_lossy().replace('\\', "/");
            if s == "." {
                String::new()
            } else {
                s
            }
        }
        Err(_) => path.to_string_lossy().to_string(),
    }
}

pub fn rel_dirname(rel: &str) -> String {
    match rel.rfind('/') {
        Some(0) => String::new(),
        Some(i) => rel[..i].to_string(),
        None => String::new(),
    }
}

pub fn is_text_file(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let ext = if name.contains('.') { ext.as_str() } else { "" };
    if TEXT_HINT_EXTS.contains(&ext) {
        return true;
    }
    !is_text_skip_ext(ext)
}

// ---- listing --------------------------------------------------------------

fn ext_of(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 || name.len() > 1 => name[i + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

pub async fn list_dir(root: &Path, rel: &str, sort: &str, direction: &str) -> FResult<Value> {
    let path = resolve(root, Some(rel), true)?;
    if !path.is_dir() {
        return ferr("Not a directory");
    }
    let root = root.to_path_buf();
    let path_clone = path.clone();
    let entries: Vec<Value> =
        tokio::task::spawn_blocking(move || -> std::io::Result<Vec<Value>> {
            let mut out = Vec::new();
            for de in std::fs::read_dir(&path_clone)? {
                let de = de?;
                let name = de.file_name().to_string_lossy().to_string();
                let md = match de.metadata() {
                    Ok(md) => md,
                    Err(_) => continue,
                };
                let is_dir = md.is_dir();
                let is_link = md.file_type().is_symlink();
                let size = md.len();
                let mtime = md
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                out.push(json!({
                    "name": name,
                    "dir": is_dir,
                    "size": if is_dir { Value::Null } else { json!(size) },
                    "mtime": mtime,
                    "link": is_link,
                    "text": is_text_file(&name) && !is_dir,
                }));
            }
            Ok(out)
        })
        .await
        .map_err(|e| FileError(e.to_string()))?
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                FileError("Permission denied".into())
            } else {
                FileError(e.to_string())
            }
        })?;

    let order = match sort {
        "size" => 1,
        "mtime" => 2,
        _ => 0,
    };
    let reverse = direction.starts_with('d') || direction.starts_with('D');
    let sort_key = |e: &Value| -> (Vec<u8>, i64, i64, String) {
        let name = e["name"].as_str().unwrap_or("");
        let fold = unicode_normalization::UnicodeNormalization::nfkd(name)
            .collect::<String>()
            .to_lowercase();
        let size = e["size"].as_i64().unwrap_or(0);
        let mtime = e["mtime"].as_i64().unwrap_or(0);
        (fold.into_bytes(), size, mtime, name.to_string())
    };
    let mut dirs_l: Vec<Value> = Vec::new();
    let mut files_l: Vec<Value> = Vec::new();
    for e in entries {
        if e["dir"].as_bool() == Some(true) {
            dirs_l.push(e);
        } else {
            files_l.push(e);
        }
    }
    let cmp = |a: &Value, b: &Value| -> std::cmp::Ordering {
        let (ka, kb) = (sort_key(a), sort_key(b));
        let ord = match order {
            1 => ka.1.cmp(&kb.1),
            2 => ka.2.cmp(&kb.2),
            _ => ka.0.cmp(&kb.0),
        };
        ord.then_with(|| ka.0.cmp(&kb.0))
    };
    dirs_l.sort_by(cmp);
    files_l.sort_by(cmp);
    if reverse {
        dirs_l.reverse();
        files_l.reverse();
    }
    let bytes: u64 = files_l.iter().filter_map(|e| e["size"].as_u64()).sum();
    let path_rel = rel_name(&root, &path);
    let parent = rel_dirname(&path_rel);
    let dirs = dirs_l.len();
    let files = files_l.len();
    let mut ordered = dirs_l;
    ordered.extend(files_l);
    Ok(json!({
        "path": path_rel,
        "parent": parent,
        "entries": ordered,
        "dirs": dirs,
        "files": files,
        "bytes": bytes,
    }))
}

// ---- text read / write ------------------------------------------------------

const ENCODINGS: &[(&str, &str)] = &[
    ("utf-8", "utf-8"),
    ("cp1256", "cp1256"),
    ("cp1252", "cp1252"),
    ("latin-1", "latin-1"),
];

fn decode_with(data: &[u8], encoding: &str) -> Option<String> {
    match encoding {
        "utf-8" => std::str::from_utf8(data).ok().map(|s| s.to_string()),
        "cp1256" => {
            let (cow, _enc, had_errors) = encoding_rs::WINDOWS_1256.decode(data);
            if had_errors {
                None
            } else {
                Some(cow.into_owned())
            }
        }
        "cp1252" => {
            let (cow, _enc, had_errors) = encoding_rs::WINDOWS_1252.decode(data);
            if had_errors {
                None
            } else {
                Some(cow.into_owned())
            }
        }
        "latin-1" => Some(data.iter().map(|&b| b as char).collect()),
        _ => None,
    }
}

fn encode_with(text: &str, encoding: &str) -> Option<Vec<u8>> {
    match encoding {
        "utf-8" => Some(text.as_bytes().to_vec()),
        "cp1256" => {
            let (bytes, _, had_errors) = encoding_rs::WINDOWS_1256.encode(text);
            if had_errors {
                None
            } else {
                Some(bytes.into_owned())
            }
        }
        "cp1252" => {
            let (bytes, _, had_errors) = encoding_rs::WINDOWS_1252.encode(text);
            if had_errors {
                None
            } else {
                Some(bytes.into_owned())
            }
        }
        "latin-1" => {
            let mut out = Vec::with_capacity(text.len());
            for c in text.chars() {
                let cp = c as u32;
                if cp > 0xFF {
                    return None;
                }
                out.push(cp as u8);
            }
            Some(out)
        }
        _ => None,
    }
}

pub async fn read_text(
    root: &Path,
    rel: &str,
    max_bytes: usize,
    encoding: Option<&str>,
) -> FResult<Value> {
    let path = resolve(root, Some(rel), true)?;
    if !path.is_file() {
        return ferr("Not a regular file");
    }
    let size = tokio::fs::metadata(&path)
        .await
        .map_err(|e| FileError(e.to_string()))?
        .len();
    if size > 16 * max_bytes as u64 {
        return ferr(format!("File too large for the editor ({size} bytes"));
    }
    let path_for_task = path.clone();
    let data = tokio::task::spawn_blocking(move || std::fs::read(&path_for_task))
        .await
        .map_err(|e| FileError(e.to_string()))?
        .map_err(|e| FileError(e.to_string()))?;
    let path_rel = rel_name(root, &path);
    if data[..data.len().min(8192)].contains(&0) {
        return Ok(json!({
            "path": path_rel, "binary": true, "size": size, "truncated": false,
            "encoding": Value::Null, "content": Value::Null, "note": "",
        }));
    }
    let truncated = data.len() > max_bytes;
    let mut data = data;
    if truncated {
        data.truncate(max_bytes);
    }
    let mut text: Option<String> = None;
    let mut used_encoding = "latin-1".to_string();
    if let Some(enc) = encoding {
        text = decode_with(&data, enc);
        if text.is_none() {
            return ferr(format!("Decoding with {enc} failed"));
        }
        used_encoding = enc.to_string();
    } else {
        for enc in ["utf-8", "cp1256", "cp1252", "latin-1"] {
            if let Some(t) = decode_with(&data, enc) {
                text = Some(t);
                used_encoding = enc.to_string();
                break;
            }
        }
    }
    let mut text = text.unwrap_or_else(|| data.iter().map(|&b| b as char).collect());
    if truncated && !text.is_empty() {
        text.pop(); // drop the possibly broken last character
    }
    Ok(json!({
        "path": path_rel, "content": text, "encoding": used_encoding, "size": size,
        "truncated": truncated, "binary": false,
        "note": if truncated { "opened truncated" } else { "" },
    }))
}

fn atomic_write(path: &Path, data: &[u8], tmp_suffix: &str) -> FResult<()> {
    let tmp = path.with_file_name(format!(
        "{}{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        tmp_suffix
    ));
    let res = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut fh = std::fs::File::create(&tmp)?;
        fh.write_all(data)?;
        drop(fh);
        std::fs::rename(&tmp, path)
    })();
    res.map_err(|e| FileError(e.to_string()))?;
    if tmp.exists() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(())
}

pub async fn write_text(
    root: &Path,
    rel: &str,
    content: &str,
    encoding: &str,
    create_dirs: bool,
) -> FResult<usize> {
    let path = resolve(root, Some(rel), false)?;
    let data = encode_with(content, encoding)
        .ok_or_else(|| FileError(format!("Cannot encode with {encoding}")))?;
    if create_dirs {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| FileError(e.to_string()))?;
        }
    }
    let len = data.len();
    let p = path.clone();
    tokio::task::spawn_blocking(move || atomic_write(&p, &data, ".moob-save"))
        .await
        .map_err(|e| FileError(e.to_string()))??;
    Ok(len)
}

// ---- mutations ----------------------------------------------------------------

pub async fn make_dirs(root: &Path, rel: &str) -> FResult<String> {
    let path = resolve(root, Some(rel), false)?;
    if path.exists() {
        return ferr("Already exists");
    }
    tokio::fs::create_dir_all(&path)
        .await
        .map_err(|e| FileError(e.to_string()))?;
    Ok(rel_name(root, &path))
}

pub async fn create_file(
    root: &Path,
    rel: &str,
    content: &str,
    encoding: &str,
    overwrite: bool,
) -> FResult<String> {
    let path = resolve(root, Some(rel), false)?;
    if path.exists() && !overwrite {
        return ferr("File already exists");
    }
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| FileError(e.to_string()))?;
    }
    let data = encode_with(content, encoding)
        .ok_or_else(|| FileError(format!("Cannot encode with {encoding}")))?;
    let p = path.clone();
    let wrote = tokio::task::spawn_blocking(move || atomic_write(&p, &data, ".moob-new"))
        .await
        .map_err(|e| FileError(e.to_string()))?;
    wrote?;
    Ok(rel_name(root, &path))
}

pub async fn rename(root: &Path, rel: &str, new_rel: &str) -> FResult<String> {
    let src = resolve(root, Some(rel), true)?;
    let dst = resolve(root, Some(new_rel), false)?;
    if src == dst {
        return Ok(rel_name(root, &src));
    }
    if dst.exists() {
        return ferr("Destination already exists");
    }
    if let Some(parent) = dst.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| FileError(e.to_string()))?;
    }
    tokio::fs::rename(&src, &dst)
        .await
        .map_err(|e| FileError(e.to_string()))?;
    Ok(rel_name(root, &dst))
}

fn unique_name(dst_dir: &Path, src_name: &str) -> PathBuf {
    let mut dst = dst_dir.join(src_name);
    if !dst.exists() {
        return dst;
    }
    let (stem, ext) = match src_name.rfind('.') {
        Some(i) if i > 0 => (&src_name[..i], &src_name[i..]),
        _ => (src_name, ""),
    };
    for i in 1..1000u32 {
        dst = dst_dir.join(format!("{stem} ({i}){ext}"));
        if !dst.exists() {
            return dst;
        }
    }
    dst
}

fn copy_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    if src.is_dir() {
        std::fs::create_dir_all(dst)?;
        let mut names: Vec<_> = std::fs::read_dir(src)?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name())
            .collect();
        names.sort();
        for name in names {
            copy_recursive(&src.join(&name), &dst.join(name))?;
        }
        Ok(())
    } else {
        let dst_dir = dst.parent().unwrap_or(dst);
        let _ = std::fs::create_dir_all(dst_dir);
        std::fs::copy(src, dst).map(|_| ()).or_else(|e| {
            if src.is_symlink() {
                std::fs::copy(std::fs::read_link(src)?.as_path(), dst).map(|_| ())
            } else {
                Err(e)
            }
        })
    }
}

pub async fn copy(root: &Path, rel: &str, dest_rel: &str) -> FResult<String> {
    let src = resolve(root, Some(rel), true)?;
    let dst_dir = resolve(root, Some(dest_rel), true)?;
    if !dst_dir.is_dir() {
        return ferr("Destination is not a directory");
    }
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    let src_name = name.clone();
    let dst = unique_name(&dst_dir, &src_name);
    let dst_rel = dst.clone();
    tokio::task::spawn_blocking(move || copy_recursive(&src, &dst))
        .await
        .map_err(|e| FileError(e.to_string()))?
        .map_err(|e| FileError(e.to_string()))?;
    Ok(rel_name(root, &dst_rel))
}

pub async fn delete(root: &Path, rels: &[String]) -> FResult<Value> {
    let mut deleted = Vec::new();
    let mut failed = Vec::new();
    for rel in rels {
        let p = resolve(root, Some(rel), true);
        match p {
            Ok(path) => {
                let res = if path.is_dir() {
                    tokio::fs::remove_dir_all(&path).await
                } else {
                    tokio::fs::remove_file(&path).await
                };
                match res {
                    Ok(()) => deleted.push(rel.clone()),
                    Err(e) => failed.push(json!({"path": rel, "error": e.to_string()})),
                }
            }
            Err(e) => failed.push(json!({"path": rel, "error": e.0})),
        }
    }
    Ok(json!({"deleted": deleted, "failed": failed}))
}

// ---- uploads -----------------------------------------------------------------

/// Sanitize a client-provided (possibly relative) upload path.
pub fn safe_upload_name(name: &str) -> FResult<String> {
    if name.is_empty() || name.contains('\0') {
        return ferr("Invalid file name");
    }
    let parts: Vec<&str> = name
        .split(['/', '\\'])
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect();
    if parts.is_empty() || parts.contains(&"..") {
        return ferr("Invalid upload path");
    }
    let joined = parts.join("/");
    if joined.len() > 512 {
        return ferr("File name too long");
    }
    Ok(joined)
}

/// Stream slices of *path* for a download (256 KiB chunks).
pub fn file_chunks(
    path: &Path,
    start: u64,
    end: u64,
) -> std::io::Result<impl Iterator<Item = std::io::Result<Vec<u8>>>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut fh = std::fs::File::open(path)?;
    if start > 0 {
        fh.seek(SeekFrom::Start(start))?;
    }
    let mut remaining = end.saturating_sub(start) + 1;
    Ok(std::iter::from_fn(move || {
        if remaining == 0 {
            return None;
        }
        let want = remaining.min(CHUNK as u64) as usize;
        let mut buf = vec![0u8; want];
        loop {
            match fh.read(&mut buf) {
                Ok(0) => return None,
                Ok(n) => {
                    buf.truncate(n);
                    remaining -= n as u64;
                    return Some(Ok(buf));
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    remaining = 0;
                    return Some(Err(e));
                }
            }
        }
    }))
}
