//! File manager backend tests: path safety, sorting, encodings, mutations,
//! search, uploads and the streaming zip writer.

mod common;

use moob::files;
use serde_json::json;
use std::io::Read;

#[tokio::test]
async fn resolve_rejects_escapes() {
    let root = common::tmp_root("resolve");
    let cases = [
        ("..", true),
        ("../", true),
        ("sub/../../x", true),
        ("/etc/passwd", true),
        ("a/../../..", true),
        ("", false),
        ("a.txt", false),
        ("a/../b.txt", false),
        ("sub/./x", false),
        ("./", false),
    ];
    for (path, should_err) in cases {
        let res = files::resolve(&root, Some(path), false);
        assert_eq!(res.is_err(), should_err, "path {path:?} -> {res:?}");
    }
    // NUL byte rejected
    assert!(files::resolve(&root, Some("a\0b"), false).is_err());
    // must_exist
    assert!(files::resolve(&root, Some("no-such-file"), true).is_err());
}

#[cfg(unix)]
#[test]
fn resolve_canonicalizes_existing_prefix() {
    use std::os::unix::fs::symlink;

    let fixture = common::tmp_root("resolve-links");
    let shared = fixture.join("shared");
    let outside = fixture.join("outside");
    let alias = fixture.join("alias");
    std::fs::create_dir(&shared).unwrap();
    std::fs::create_dir(&outside).unwrap();
    symlink(&shared, &alias).unwrap();
    symlink(&outside, shared.join("outside")).unwrap();

    assert_eq!(
        files::resolve(&alias, Some("new.txt"), false).unwrap(),
        shared.canonicalize().unwrap().join("new.txt")
    );
    assert!(files::resolve(&alias, Some("outside"), true).is_err());
    assert!(files::resolve(&alias, Some("outside/new.txt"), false).is_err());
}

#[tokio::test]
async fn list_dir_sorts_dirs_first_with_pagination_shape() {
    let root = common::tmp_root("list");
    for name in ["b.txt", "a.txt", "C.txt", "z.txt"] {
        std::fs::write(root.join(name), name).unwrap();
    }
    std::fs::create_dir(root.join("Mdir")).unwrap();
    std::fs::create_dir(root.join("adir")).unwrap();

    let out = files::list_dir(&root, "", "name", "asc").await.unwrap();
    let names: Vec<&str> = out["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec!["adir", "Mdir", "a.txt", "b.txt", "C.txt", "z.txt"]
    );
    assert_eq!(out["dirs"], 2);
    assert_eq!(out["files"], 4);
    assert_eq!(out["bytes"], json!(20));

    // reverse keeps dirs first
    let out = files::list_dir(&root, "", "name", "desc").await.unwrap();
    let names: Vec<&str> = out["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec!["Mdir", "adir", "z.txt", "C.txt", "b.txt", "a.txt"]
    );
}

#[tokio::test]
async fn read_text_encoding_chain_and_binary_sniff() {
    let root = common::tmp_root("read");
    std::fs::write(root.join("utf8.txt"), "سلام").unwrap();
    std::fs::write(root.join("cp1256.txt"), "سلام".encode_windows_1256()).unwrap();
    std::fs::write(root.join("bin.dat"), b"ab\x00cd").unwrap();

    let out = files::read_text(&root, "utf8.txt", files::MAX_TEXT_BYTES, None)
        .await
        .unwrap();
    assert_eq!(out["encoding"], "utf-8");
    assert_eq!(out["content"], "سلام");

    let out = files::read_text(&root, "cp1256.txt", files::MAX_TEXT_BYTES, None)
        .await
        .unwrap();
    assert_eq!(out["encoding"], "cp1256");
    assert_eq!(out["content"], "سلام");

    let out = files::read_text(&root, "bin.dat", files::MAX_TEXT_BYTES, None)
        .await
        .unwrap();
    assert_eq!(out["binary"], true);
    assert!(out["content"].is_null());

    // explicit bad encoding surfaces an error
    let res = files::read_text(&root, "cp1256.txt", files::MAX_TEXT_BYTES, Some("utf-8")).await;
    assert!(res.is_err());
}

trait Encode1256 {
    fn encode_windows_1256(&self) -> Vec<u8>;
}
impl Encode1256 for &str {
    fn encode_windows_1256(&self) -> Vec<u8> {
        let (bytes, _, had_errors) = encoding_rs::WINDOWS_1256.encode(self);
        assert!(!had_errors);
        bytes.into_owned()
    }
}

#[tokio::test]
async fn write_text_atomic_roundtrip() {
    let root = common::tmp_root("write");
    let n = files::write_text(&root, "d/f.txt", "سلام", "utf-8", true)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(root.join("d/f.txt")).unwrap(),
        "سلام".as_bytes()
    );
    assert_eq!(n, 8); // four Persian letters, two UTF-8 bytes each
                      // cp1256 save keeps legacy compatibility
    files::write_text(&root, "d/old.txt", "سلام", "cp1256", true)
        .await
        .unwrap();
    let (bytes, _, _) = encoding_rs::WINDOWS_1256.encode("سلام");
    assert_eq!(
        std::fs::read(root.join("d/old.txt")).unwrap(),
        bytes.as_ref()
    );
    // no stray temp files left
    let leftovers: Vec<_> = std::fs::read_dir(root.join("d"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains("moob-"))
        .collect();
    assert!(leftovers.is_empty());
}

#[tokio::test]
async fn mutations_and_copy_dedup() {
    let root = common::tmp_root("mut");
    assert!(files::make_dirs(&root, "a/b/c").await.is_ok());
    assert!(
        files::make_dirs(&root, "a/b/c").await.is_err(),
        "already exists"
    );
    files::create_file(&root, "a/f.txt", "x", "utf-8", false)
        .await
        .unwrap();
    assert!(files::create_file(&root, "a/f.txt", "x", "utf-8", false)
        .await
        .is_err());
    files::rename(&root, "a/f.txt", "a/g.txt").await.unwrap();
    // copy twice -> "g (1).txt"
    files::copy(&root, "a/g.txt", "").await.unwrap();
    files::copy(&root, "a/g.txt", "").await.unwrap();
    assert!(root.join("g.txt").exists());
    assert!(root.join("g (1).txt").exists());
    // move into subdir
    files::rename(&root, "g.txt", "a/b/moved.txt")
        .await
        .unwrap();
    assert!(root.join("a/b/moved.txt").exists());
    // delete
    let out = files::delete(&root, &["g (1).txt".to_string(), "nope".to_string()])
        .await
        .unwrap();
    assert_eq!(out["deleted"].as_array().unwrap().len(), 1);
    assert_eq!(out["failed"].as_array().unwrap().len(), 1);
    assert!(!root.join("g (1).txt").exists());
}

#[tokio::test]
async fn safe_upload_name_rules() {
    assert_eq!(
        files::safe_upload_name("dir/file.txt").unwrap(),
        "dir/file.txt"
    );
    assert!(files::safe_upload_name("../evil").is_err());
    assert!(files::safe_upload_name("a/../b").is_err());
    assert!(files::safe_upload_name("").is_err());
    assert!(files::safe_upload_name("a\\..\\b").is_err());
    assert!(files::safe_upload_name(&"x".repeat(600)).is_err());
    assert_eq!(files::safe_upload_name("./a//b").unwrap(), "a/b");
}

#[tokio::test]
async fn search_name_glob_and_substring() {
    let root = common::tmp_root("searchn");
    files::make_dirs(&root, "docs").await.unwrap();
    std::fs::write(root.join("report-2024.pdf"), b"x").unwrap();
    std::fs::write(root.join("docs/report-2025.pdf"), b"x").unwrap();
    std::fs::write(root.join("photo.jpg"), b"x").unwrap();

    let out = files::search::search_name(&root, "", "REPORT", false, 500)
        .await
        .unwrap();
    assert_eq!(out["count"], 2, "case-insensitive across dirs");

    let out = files::search::search_name(&root, "", "*.jpg", true, 500)
        .await
        .unwrap();
    assert_eq!(out["count"], 1);

    let out = files::search::search_name(&root, "docs", "*.pdf", true, 500)
        .await
        .unwrap();
    assert_eq!(out["count"], 1);

    assert!(files::search::search_name(&root, "", "", false, 500)
        .await
        .is_err());
}

#[tokio::test]
async fn search_content_regex_and_filters() {
    let root = common::tmp_root("searchc");
    files::make_dirs(&root, "src").await.unwrap();
    std::fs::write(root.join("one.txt"), "alpha\nneedle found\nomega\n").unwrap();
    std::fs::write(
        root.join("src/two.py"),
        "def f():\n    return 'NEEDLE here'\n",
    )
    .unwrap();
    std::fs::write(root.join("src/three.py"), "no match here\n").unwrap();
    std::fs::write(root.join("bin.dat"), b"ne\x00edle").unwrap();
    std::fs::write(root.join("skip.mp3"), b"needle-in-binary-no-nul").unwrap();

    // literal, case-insensitive, all text files
    let out = files::search::search_content(&root, "", "needle", false, false, "", 300, 2_000_000)
        .await
        .unwrap();
    assert_eq!(out["count"], 2, "one.txt + two.py");
    let results = out["results"].as_array().unwrap();
    assert_eq!(results[0]["line"], 2);

    // include filter restricts extensions
    let out =
        files::search::search_content(&root, "", "needle", false, false, "*.py", 300, 2_000_000)
            .await
            .unwrap();
    assert_eq!(out["count"], 1);
    assert_eq!(out["results"][0]["path"], "src/two.py");

    // regex
    let out =
        files::search::search_content(&root, "", r"ne[dle]+", true, false, "", 300, 2_000_000)
            .await
            .unwrap();
    assert_eq!(out["count"], 2);

    // case-sensitive regex misses the uppercase one
    let out = files::search::search_content(&root, "", r"NEEDLE", true, true, "", 300, 2_000_000)
        .await
        .unwrap();
    assert_eq!(out["count"], 1);
    assert_eq!(out["results"][0]["path"], "src/two.py");

    // invalid regex surfaces an error
    assert!(
        files::search::search_content(&root, "", "(unclosed", true, false, "", 300, 2_000_000)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn dir_size_walks_parallel() {
    let root = common::tmp_root("size");
    files::make_dirs(&root, "a/b").await.unwrap();
    std::fs::write(root.join("a/f1"), vec![0u8; 100]).unwrap();
    std::fs::write(root.join("a/b/f2"), vec![0u8; 50]).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("f1", root.join("a/link")).unwrap();

    let out = files::search::dir_size(&root, "", files::SEARCH_TIMEOUT, 0)
        .await
        .unwrap();
    assert_eq!(out["bytes"], 150);
    assert_eq!(out["files"], 2);
    assert_eq!(out["dirs"], 2);
    assert_eq!(out["truncated"], false);
}

#[tokio::test]
async fn zip_stream_validates_and_respects_store() {
    let root = common::tmp_root("zip");
    files::make_dirs(&root, "zsrc/inner").await.unwrap();
    std::fs::write(root.join("zsrc/outer.bin"), vec![7u8; 100_000]).unwrap();
    std::fs::write(root.join("zsrc/inner/movie.mp4"), vec![9u8; 50_000]).unwrap();
    std::fs::write(root.join("zsrc/inner/سلام.txt"), "unicode name").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("outer.bin", root.join("zsrc/leak")).unwrap();

    let spec = files::zipstream::ZipSpec {
        root: root.clone(),
        rels: None,
        rel: Some("zsrc".into()),
    };
    let (mut rx, name) = files::zipstream::zip_stream(spec).unwrap();
    assert_eq!(name, "zsrc.zip");
    let mut zip_bytes = Vec::new();
    while let Some(chunk) = rx.recv().await {
        zip_bytes.extend(chunk.unwrap());
    }

    let cursor = std::io::Cursor::new(&zip_bytes);
    let mut zip = zip::ZipArchive::new(cursor).unwrap();
    let mut names: Vec<String> = zip.file_names().map(|n| n.to_string()).collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            "zsrc/inner/movie.mp4",
            "zsrc/inner/سلام.txt",
            "zsrc/outer.bin"
        ]
    );
    // movie.mp4 must be stored (not deflated) like v1
    let movie = zip.by_name("zsrc/inner/movie.mp4").unwrap();
    assert_eq!(movie.compression(), zip::CompressionMethod::Stored);
    assert_eq!(movie.size(), 50_000);
    drop(movie);
    let outer = zip.by_name("zsrc/outer.bin").unwrap();
    assert_ne!(outer.compression(), zip::CompressionMethod::Stored);
    drop(outer);
    // integrity
    let mut content = Vec::new();
    zip.by_name("zsrc/outer.bin")
        .unwrap()
        .read_to_end(&mut content)
        .unwrap();
    assert_eq!(content, vec![7u8; 100_000]);
    let mut content = Vec::new();
    zip.by_name("zsrc/inner/سلام.txt")
        .unwrap()
        .read_to_end(&mut content)
        .unwrap();
    assert_eq!(content, b"unicode name");
}

#[tokio::test]
async fn zip_multiple_members_dedup_names() {
    let root = common::tmp_root("zipmulti");
    std::fs::write(root.join("a.txt"), "A").unwrap();
    std::fs::write(root.join("a (1).txt"), "A2").unwrap();
    let spec = files::zipstream::ZipSpec {
        root: root.clone(),
        rels: Some(vec!["a.txt".into(), "a.txt".into()]),
        rel: None,
    };
    let (mut rx, name) = files::zipstream::zip_stream(spec).unwrap();
    assert_eq!(name, "moob.zip");
    let mut zip_bytes = Vec::new();
    while let Some(chunk) = rx.recv().await {
        zip_bytes.extend(chunk.unwrap());
    }
    let zip = zip::ZipArchive::new(std::io::Cursor::new(&zip_bytes)).unwrap();
    let mut names: Vec<String> = zip.file_names().map(|n| n.to_string()).collect();
    names.sort();
    assert_eq!(names, vec!["a (1).txt", "a.txt"]);
}

#[tokio::test]
async fn file_chunks_respects_range() {
    let root = common::tmp_root("chunks");
    std::fs::write(root.join("f"), vec![0u8; 300_000]).unwrap();
    let start = 10u64;
    let end = 100_000u64;
    let chunks = files::file_chunks(&root.join("f"), start, end).unwrap();
    let mut total = Vec::new();
    for c in chunks {
        total.extend(c.unwrap());
    }
    assert_eq!(total.len() as u64, end - start + 1);
    assert_eq!(total[..10].to_vec(), vec![0u8; 10]);
}
