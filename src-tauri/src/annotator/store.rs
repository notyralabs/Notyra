//! 保存先フォルダーから、ページに対応するファイルを探す。

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use parking_lot::Mutex;

use super::format::{is_fingerprint, page_url, Source};
use crate::commands::markdown::{
    collect_scoped_md_files, parse_note_front_matter, sanitize_filename,
};

/// Front Matter を探す範囲。一覧の表示（`read_header`）と同じ。
const HEADER_BYTES: u64 = 16 * 1024;

#[derive(PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    length: u64,
}

struct Entry {
    stamp: Stamp,
    /// Front Matter に記録された対象。メモのファイルでなければ `None`。
    source: Option<Source>,
}

/// 変更のないファイルを読み直さないための索引
#[derive(Default)]
pub struct Store {
    index: Mutex<HashMap<PathBuf, Entry>>,
}

fn read_source(path: &Path) -> Option<Source> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(HEADER_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    recorded_source(&String::from_utf8_lossy(&bytes))
}

/// Front Matter に記録された対象
pub fn recorded_source(raw: &str) -> Option<Source> {
    if !raw.contains("annotationTarget") {
        return None;
    }
    let (_, front_matter) = parse_note_front_matter(raw).ok()?;
    let text = |key: &str| front_matter.get(key)?.as_str();
    let source = Source {
        url: text("annotationTarget").and_then(page_url),
        pdf: text("annotationFingerprint").filter(|pdf| is_fingerprint(pdf)).map(Into::into),
    };
    (source.url.is_some() || source.pdf.is_some()).then_some(source)
}

impl Store {
    /// `source` のメモのファイルを、パスの順に返す。サブフォルダーも探す。
    pub fn find(&self, folder: &Path, source: &Source) -> Vec<PathBuf> {
        self.scan(folder, |found| found.matches(source))
    }

    /// メモのファイルを、パスの順にすべて返す。
    pub fn all(&self, folder: &Path) -> Vec<PathBuf> {
        self.scan(folder, |_| true)
    }

    fn scan(&self, folder: &Path, wanted: impl Fn(&Source) -> bool) -> Vec<PathBuf> {
        let mut files = Vec::new();
        collect_scoped_md_files(
            folder,
            folder,
            &[folder.to_path_buf()],
            &mut HashSet::new(),
            &mut files,
        );
        let mut index = self.index.lock();
        let mut current = HashMap::with_capacity(files.len());
        let mut found = Vec::new();
        for (visible, path) in files {
            let Ok(metadata) = std::fs::metadata(&path) else { continue };
            let stamp = Stamp { modified: metadata.modified().ok(), length: metadata.len() };
            let entry = match index.remove(&visible) {
                Some(entry) if entry.stamp == stamp => entry,
                _ => Entry { source: read_source(&path), stamp },
            };
            if entry.source.as_ref().is_some_and(&wanted) {
                found.push(visible.clone());
            }
            current.insert(visible, entry);
        }
        *index = current;
        found.sort();
        found
    }
}

/// 題名から、どの OS でも使える短いファイル名を作る（拡張子なし）
pub fn file_name(title: &str) -> String {
    const MAX_CHARS: usize = 80;
    let name: String = sanitize_filename(title)
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_CHARS)
        .collect();
    let name = name.trim_matches(['.', '-', ' ']);
    if name.is_empty() {
        return "web-page".into();
    }
    let stem = name.split('.').next().unwrap_or_default();
    let reserved = matches!(stem, "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    if reserved { format!("page-{name}") } else { name.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_pages_and_notices_changes() {
        let directory = tempfile::tempdir().unwrap();
        let folder = std::fs::canonicalize(directory.path()).unwrap();
        let note = |target: &str| format!("---\nannotationTarget: \"{target}\"\n---\nbody");
        std::fs::create_dir(folder.join("sub")).unwrap();
        std::fs::write(folder.join("a.md"), note("https://e.example/a?utm_source=x")).unwrap();
        std::fs::write(folder.join("sub/b.md"), note("https://e.example/a#x")).unwrap();
        std::fs::write(folder.join("c.md"), note("https://e.example/c")).unwrap();
        std::fs::write(folder.join("d.md"), "annotationTarget: https://e.example/a").unwrap();
        std::fs::write(folder.join("e.md"), "---\n: [broken annotationTarget\n---\n").unwrap();

        let store = Store::default();
        let find_source = |source: Source| -> Vec<String> {
            store
                .find(&folder, &source)
                .iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        let find = |page: &str| find_source(Source { url: Some(page.into()), pdf: None });
        assert_eq!(find("https://e.example/a"), ["a.md", "b.md"]);
        assert_eq!(find("https://e.example/a"), ["a.md", "b.md"]);

        // PC 内の PDF は、ファイル名ではなく識別子で探す
        let pdf = "0123456789abcdef0123456789abcdef";
        std::fs::write(
            folder.join("p.md"),
            format!("---\nannotationTarget: \"x.pdf\"\nannotationFingerprint: \"{pdf}\"\n---\n"),
        )
        .unwrap();
        let find_pdf = |url: Option<&str>, pdf: &str| {
            find_source(Source { url: url.map(Into::into), pdf: Some(pdf.into()) })
        };
        assert_eq!(find_pdf(None, pdf), ["p.md"]);
        assert_eq!(find_pdf(Some("https://e.example/c"), pdf), ["c.md", "p.md"]);
        assert!(find_pdf(None, &"0".repeat(32)).is_empty());

        std::fs::write(folder.join("a.md"), note("https://e.example/changed")).unwrap();
        std::fs::remove_file(folder.join("sub/b.md")).unwrap();
        assert!(find("https://e.example/a").is_empty());
        assert_eq!(find("https://e.example/changed"), ["a.md"]);
    }

    #[test]
    fn makes_safe_file_names() {
        for (title, expected) in [
            ("Hello World", "hello-world"),
            ("../../etc/passwd", "etc-passwd"),
            (r"C:\x", "c--x"),
            ("CON", "page-con"),
            ("com1.txt", "page-com1.txt"),
            ("console", "console"),
            ("...", "web-page"),
            ("", "web-page"),
            ("題名: 副題", "題名--副題"),
        ] {
            assert_eq!(file_name(title), expected, "{title}");
        }
        assert_eq!(file_name(&"あ".repeat(500)).chars().count(), 80);
    }
}
