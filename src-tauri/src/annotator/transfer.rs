//! メモのファイルを他の人に渡す（エクスポート）、受け取る（インポート）。
//!
//! 受け取ったファイルは信頼しない。メモのブロックだけを取り出し、検証してから
//! 自分の形式で書き直す。ブロックの外の文章は取り込まない。
//! メモの中の Markdown は、プレビューと同じ解析器を使う画面側で無害化する
//! （`src/renderer/lib/importedNote.ts`）。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::format::{self, Annotation, Source};
use super::protocol::{is_id, is_valid_target, within, ErrorCode, MAX_STORED_NOTE, MAX_TITLE};
use super::service::{edit, failed, with_link, PageWriter, Service};
use super::store::{file_name, recorded_source};
use crate::commands::markdown::{
    chrono_now, create_note_file, parse_note_front_matter, write_note_file,
};
use crate::plugins::PluginError;

pub const MAX_FILES: usize = 100;
const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;

/// 書き出せるファイル
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageSummary {
    pub path: String,
    pub title: String,
    pub url: Option<String>,
    pub count: usize,
}

/// 受け取ったファイルを使えない理由
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ImportProblem {
    TooLarge,
    Unreadable,
    /// Notyra Annotator のファイルではない
    NotAnnotations,
}

/// 受け取ったファイル1件の、検証の済んだ内容
#[derive(Debug, Clone)]
pub struct ImportPage {
    source: Source,
    title: String,
    annotations: Vec<Annotation>,
}

/// 確認画面に出す内容
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreview {
    /// 選んだファイルの名前（フォルダーは含まない）
    pub file: String,
    pub title: String,
    pub url: Option<String>,
    pub notes: Vec<String>,
    /// 形式が正しくないため、取り込めないメモの数
    pub unreadable: usize,
    /// メモの外に、取り込まない文章がある
    pub extra_text: bool,
}

/// 画面側で無害化したメモ
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CleanedNote {
    /// 無害化できなかったメモは `None`。ただの文字として取り込む
    pub text: Option<String>,
    /// 内容の違う同じ ID のメモがあるときに使う ID
    pub new_id: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub added: usize,
    /// 既に同じ内容のメモがある
    pub skipped: usize,
    /// `added` のうち、内容の違う同じ ID のメモがあり、両方を残したもの
    pub kept_both: usize,
}

fn display(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn recorded_title(raw: &str) -> String {
    parse_note_front_matter(raw)
        .ok()
        .and_then(|(_, front_matter)| Some(front_matter.get("title")?.as_str()?.to_string()))
        .unwrap_or_default()
}

/// Notyra が書いた時刻の形式。YAML にも書くので、他の文字を含むものは使わない
fn is_timestamp(text: &str) -> bool {
    let shape = b"0000-00-00T00:00:00.000Z";
    text.len() == shape.len()
        && text.bytes().zip(shape).all(|(byte, expected)| match expected {
            b'0' => byte.is_ascii_digit(),
            _ => byte == *expected,
        })
}

/// 題名とリンク以外の文章が、メモの外にあるか
fn has_extra_text(raw: &str) -> bool {
    let mut outside = String::new();
    let mut start = 0;
    for (_, span) in format::parse(raw) {
        outside.push_str(&raw[start..span.start]);
        start = span.end;
    }
    outside.push_str(&raw[start..]);
    let Ok((body, _)) = parse_note_front_matter(&outside) else { return true };
    body.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .enumerate()
        .any(|(index, line)| match index {
            0 => !line.starts_with("# "),
            1 => !(line.starts_with("<http") && line.ends_with('>')),
            _ => true,
        })
}

pub fn read_page(file: String, raw: &str) -> Result<(ImportPage, ImportPreview), ImportProblem> {
    // メールなどを経由して BOM が付いたファイル
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let source = recorded_source(raw).ok_or(ImportProblem::NotAnnotations)?;
    let title: String =
        format::page_title(&recorded_title(raw), &source).chars().take(MAX_TITLE).collect();
    let now = chrono_now();
    let mut annotations = Vec::new();
    for (mut annotation, _) in format::parse(raw) {
        if !is_valid_target(&source, &annotation.id, &annotation.selector)
            || !within(&annotation.note, MAX_STORED_NOTE)
        {
            continue;
        }
        for time in [&mut annotation.created_at, &mut annotation.updated_at] {
            if !is_timestamp(time) {
                time.clone_from(&now);
            }
        }
        annotations.push(annotation);
    }
    let preview = ImportPreview {
        file,
        title: title.clone(),
        url: source.url.clone(),
        notes: annotations.iter().map(|annotation| annotation.note.clone()).collect(),
        unreadable: format::count_blocks(raw).saturating_sub(annotations.len()),
        extra_text: has_extra_text(raw),
    };
    Ok((ImportPage { source, title, annotations }, preview))
}

pub async fn read_file(path: &Path) -> Result<(ImportPage, ImportPreview), ImportProblem> {
    use tokio::io::AsyncReadExt;

    let name = path.file_name().map(|name| name.to_string_lossy().into_owned());
    let file = tokio::fs::File::open(path).await.map_err(|_| ImportProblem::Unreadable)?;
    let mut raw = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut raw)
        .await
        .map_err(|_| ImportProblem::Unreadable)?;
    if raw.len() as u64 > MAX_FILE_BYTES {
        return Err(ImportProblem::TooLarge);
    }
    let raw = String::from_utf8(raw).map_err(|_| ImportProblem::Unreadable)?;
    read_page(name.unwrap_or_default(), &raw)
}

/// 保存するメモの本文。閉じていないコードブロックが残ると、後に続くメモの解釈が変わり、
/// 無害化が効かなくなる。そのようなメモと、長くなりすぎるメモは、ただの文字にする。
fn imported_note(original: &str, cleaned: Option<&str>) -> String {
    cleaned
        .filter(|text| format::open_fence(text).is_none())
        .map(format::clean_note)
        .filter(|note| within(note, MAX_STORED_NOTE))
        .unwrap_or_else(|| format::plain_note(original))
}

impl ImportPage {
    /// 画面側で無害化したメモと組み合わせる。数や形式が違えば `None`
    fn with_notes(self, notes: Vec<CleanedNote>) -> Option<PreparedPage> {
        let valid = notes.len() == self.annotations.len()
            && notes.iter().all(|note| is_id(&note.new_id));
        valid.then(|| PreparedPage {
            source: self.source,
            title: self.title,
            entries: self.annotations.into_iter().zip(notes).collect(),
        })
    }
}

struct PreparedPage {
    source: Source,
    title: String,
    entries: Vec<(Annotation, CleanedNote)>,
}

impl Service {
    /// 保存先にあるメモのファイル
    pub async fn pages(&self, folder: &Path) -> Result<Vec<PageSummary>, ErrorCode> {
        let mut pages = Vec::new();
        for path in self.all(folder).await? {
            let Ok(raw) = tokio::fs::read_to_string(&path).await else { continue };
            let Some(source) = recorded_source(&raw) else { continue };
            let count = format::parse(&raw).len();
            if count > 0 {
                pages.push(PageSummary {
                    path: display(&path),
                    title: format::page_title(&recorded_title(&raw), &source),
                    url: source.url,
                    count,
                });
            }
        }
        Ok(pages)
    }

    /// 選んだファイルを、そのまま `destination` に書き出す。1件ならファイル、
    /// 複数ならフォルダーを指定する。フォルダーでは、既にあるファイルを上書きしない。
    pub async fn export(
        &self,
        folder: &Path,
        writer: &impl PageWriter,
        chosen: &[String],
        destination: &Path,
    ) -> Result<(), PluginError> {
        let files = self
            .all(folder)
            .await
            .map_err(|code| failed(format!("{code:?}")))?
            .into_iter()
            .filter(|path| chosen.contains(&display(path)))
            .collect::<Vec<_>>();
        // 保存先の外のファイルは、書き出しの対象にしない
        if files.is_empty() || files.len() != chosen.len() {
            return Err(PluginError::NotFound { path: chosen.join("\n") });
        }
        // 編集中の内容を先に保存させる
        writer
            .write(&files, async {
                for path in &files {
                    let raw = tokio::fs::read_to_string(path).await?;
                    if destination.is_dir() {
                        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                        create_note_file(destination, &stem, &raw).await.map_err(failed)?;
                    } else {
                        write_note_file(destination, &raw, None).await.map_err(failed)?;
                    }
                }
                Ok(None)
            })
            .await
    }

    /// 確認の済んだファイルを取り込む。途中で失敗しても、もう一度行えば続きから取り込める。
    pub async fn import(
        &self,
        folder: &Path,
        writer: &impl PageWriter,
        pages: Vec<ImportPage>,
        notes: Vec<Vec<CleanedNote>>,
    ) -> Result<ImportResult, ErrorCode> {
        if pages.len() != notes.len() {
            return Err(ErrorCode::InvalidRequest);
        }
        let pages = pages
            .into_iter()
            .zip(notes)
            .map(|(page, notes)| page.with_notes(notes))
            .collect::<Option<Vec<_>>>()
            .ok_or(ErrorCode::InvalidRequest)?;
        let mut result = ImportResult::default();
        for page in pages {
            let _guard = self.operations.lock().await;
            self.import_page(folder, writer, page, &mut result).await?;
        }
        Ok(result)
    }

    async fn import_page(
        &self,
        folder: &Path,
        writer: &impl PageWriter,
        page: PreparedPage,
        result: &mut ImportResult,
    ) -> Result<(), ErrorCode> {
        let files = self.find(folder, &page.source).await?;
        let mut known = Vec::new();
        for path in &files {
            known.extend(self.read(path).await.unwrap_or_default());
        }
        let existing = known.len();
        let mut kept_both = 0;
        for (mut annotation, cleaned) in page.entries.iter().cloned() {
            let note = imported_note(&annotation.note, cleaned.text.as_deref());
            let original = std::mem::replace(&mut annotation.note, note);
            // 自分で書き出したファイルを戻した場合は、無害化する前の内容と一致する
            let same = known.iter().any(|other| {
                (other.id == annotation.id || other.selector == annotation.selector)
                    && (other.note == annotation.note || other.note == original)
            });
            if same {
                continue;
            }
            if known.iter().any(|other| other.id == annotation.id) {
                annotation.id = cleaned.new_id;
                kept_both += 1;
            }
            known.push(annotation);
        }
        let added = known.split_off(existing);
        if !added.is_empty() {
            self.write_page(folder, writer, &page, files.first(), &added).await?;
        }
        result.added += added.len();
        result.kept_both += kept_both;
        result.skipped += page.entries.len() - added.len();
        Ok(())
    }

    async fn write_page(
        &self,
        folder: &Path,
        writer: &impl PageWriter,
        page: &PreparedPage,
        file: Option<&PathBuf>,
        added: &[Annotation],
    ) -> Result<(), ErrorCode> {
        let append = |text: String, source: &Source, annotations: &[Annotation]| {
            let text = annotations
                .iter()
                .fold(text, |text, annotation| format::append(&text, source, annotation));
            format::touch(&text, &chrono_now())
        };
        if let Some(path) = file {
            return edit(writer, path, |raw| {
                Ok(append(raw.into(), &with_link(raw, &page.source), added))
            })
            .await;
        }
        let Some((first, rest)) = added.split_first() else { return Ok(()) };
        let text = append(format::new_page(&page.title, &page.source, first), &page.source, rest);
        writer
            .write(&[], async {
                create_note_file(folder, &file_name(&page.title), &text)
                    .await
                    .map(Some)
                    .map_err(failed)
            })
            .await
            .map_err(|_| ErrorCode::SaveFailed)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::annotator::protocol::{self, allowed_origins};
    use crate::annotator::service::tests::Direct;

    const URL: &str = "https://e.example/a";

    fn id(n: u32) -> String {
        format!("00000000-0000-4000-8000-{n:012}")
    }

    struct Desk {
        _directory: tempfile::TempDir,
        folder: PathBuf,
        service: Service,
    }

    impl Desk {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let folder = std::fs::canonicalize(directory.path()).unwrap();
            Self { _directory: directory, folder, service: Service::default() }
        }

        async fn send(&self, op: &str, params: serde_json::Value) -> serde_json::Value {
            let message = json!({ "v": 1, "id": 1, "op": op, "params": params });
            let (_, request) = protocol::parse(&allowed_origins()[0], &message).unwrap();
            self.service.run(&self.folder, &Direct, request).await.unwrap()
        }

        async fn add(&self, n: u32, url: &str, note: &str) {
            let selector = json!({ "quote": format!("q{n}"), "prefix": "", "suffix": "", "start": n, "end": n + 2 });
            self.send("create", json!({
                "id": id(n), "source": { "url": url }, "title": "題名", "selector": selector, "color": "blue", "note": note,
            }))
            .await;
        }

        fn files(&self) -> Vec<PathBuf> {
            let mut files: Vec<_> =
                std::fs::read_dir(&self.folder).unwrap().map(|entry| entry.unwrap().path()).collect();
            files.sort();
            files
        }

        fn only_file(&self) -> String {
            let files = self.files();
            assert_eq!(files.len(), 1, "{files:?}");
            std::fs::read_to_string(&files[0]).unwrap()
        }

        async fn import(&self, raw: &str, new_id: u32) -> ImportResult {
            let (page, preview) = read_page("a.md".into(), raw).unwrap();
            let notes = preview
                .notes
                .into_iter()
                .enumerate()
                .map(|(index, text)| CleanedNote {
                    text: Some(text.replace('<', "&lt;")),
                    new_id: id(new_id + index as u32),
                })
                .collect();
            self.service.import(&self.folder, &Direct, vec![page], vec![notes]).await.unwrap()
        }
    }

    #[tokio::test]
    async fn hands_notes_over_and_merges_them_without_duplicates() {
        let (sender, receiver) = (Desk::new(), Desk::new());
        sender.add(1, URL, "一つ目").await;
        sender.add(2, URL, "<b>二つ目</b>").await;
        let shared = sender.only_file();

        let result = receiver.import(&shared, 100).await;
        assert_eq!(result, ImportResult { added: 2, skipped: 0, kept_both: 0 });
        let list = receiver.send("list", json!({ "source": { "url": URL } })).await;
        assert_eq!(list["items"][0]["note"], "一つ目");
        assert_eq!(list["items"][0]["color"], "blue");
        assert_eq!(list["items"][1]["note"], "&lt;b>二つ目&lt;/b>");
        // もう一度取り込んでも、自分のファイルを戻しても増えない
        let again = ImportResult { added: 0, skipped: 2, kept_both: 0 };
        assert_eq!(receiver.import(&shared, 200).await, again);
        assert_eq!(sender.import(&shared, 300).await, again);
        assert_eq!(sender.only_file(), shared);

        // 受け取った側にもメモがあり、同じ ID のメモが別々に編集されている
        receiver.add(3, URL, "自分のメモ").await;
        let edited = shared.replace("一つ目", "送り主が直した");
        assert_eq!(
            receiver.import(&edited, 400).await,
            ImportResult { added: 1, skipped: 1, kept_both: 1 }
        );
        assert_eq!(receiver.import(&edited, 500).await, again);
        let text = receiver.only_file();
        for note in ["一つ目", "送り主が直した", "自分のメモ"] {
            assert!(text.contains(note), "{note}");
        }
        assert!(text.contains(&id(400)));
    }

    /// 無害化すると長くなるメモも、次の人へ渡せて、色を変えられる
    #[tokio::test]
    async fn passes_on_notes_that_grew_when_imported() {
        let (first, second, third) = (Desk::new(), Desk::new(), Desk::new());
        first.add(1, URL, &"<b>".repeat(4_000)).await;
        // 無害化した結果が長すぎるので、ただの文字にする
        first.add(2, URL, &"<".repeat(protocol::MAX_NOTE)).await;
        let added = ImportResult { added: 2, skipped: 0, kept_both: 0 };
        assert_eq!(second.import(&first.only_file(), 100).await, added);
        assert_eq!(third.import(&second.only_file(), 200).await, added);

        let list = third.send("list", json!({ "source": { "url": URL } })).await;
        assert_eq!(list["items"][0]["note"], "&lt;b>".repeat(4_000));
        let note = &list["items"][0]["note"];
        let changed = third.send("update", json!({
            "source": { "url": URL }, "id": id(1), "baseNote": note, "note": note, "color": "pink",
        }))
        .await;
        assert_eq!(changed["color"], "pink");
    }

    #[test]
    fn takes_only_valid_notes_from_a_file() {
        let raw = |header: &str| {
            format!(
                "\u{feff}---\ntitle: \"t\\nx\"\nannotationTarget: \"{URL}?utm_source=x\"\nplugin: evil\n---\n# t\n\n<{URL}>\n\n<!-- notyra-annotation:begin {header} -->\n> q\n\nメモ\n\n<!-- notyra-annotation:end -->\n"
            )
        };
        let header = json!({
            "v": 1, "id": id(1), "createdAt": "x\"\nevil: 1", "updatedAt": "2026-12-28T00:00:00.000Z",
            "color": "url(x)", "quote": "q", "prefix": "", "suffix": "", "start": 0, "end": 1,
        });
        let (page, preview) = read_page("a.md".into(), &raw(&header.to_string())).unwrap();
        assert_eq!((preview.unreadable, preview.extra_text), (0, false));
        assert_eq!(preview.title, "t x");
        assert_eq!(preview.url.as_deref(), Some(URL));
        assert!(is_timestamp(&page.annotations[0].created_at));
        assert_eq!(page.annotations[0].updated_at, "2026-12-28T00:00:00.000Z");
        assert_eq!(page.annotations[0].color, format::Color::Yellow);

        for (key, value) in [
            ("id", json!("../../x")),
            ("quote", json!("")),
            ("quote", json!("a".repeat(protocol::MAX_QUOTE + 1))),
            ("end", json!(0)),
            // Web ページのメモに、PDF のページ番号がある
            ("page", json!(1)),
        ] {
            let mut header = header.clone();
            header[key] = value;
            let (page, preview) = read_page("a.md".into(), &raw(&header.to_string())).unwrap();
            assert_eq!((page.annotations.len(), preview.unreadable), (0, 1), "{key}");
        }

        for other in ["", "# ただのノート", "---\ntitle: a\n---\n", "---\nannotationTarget: \"file:///C:/x\"\n---\n"] {
            assert_eq!(read_page("a.md".into(), other).unwrap_err(), ImportProblem::NotAnnotations);
        }
        let extra = raw(&header.to_string()) + "\n自分で書いた文章\n";
        assert!(read_page("a.md".into(), &extra).unwrap().1.extra_text);
    }

    #[test]
    fn keeps_unsafe_notes_as_plain_text() {
        assert_eq!(imported_note("a", Some("**b**")), "**b**");
        assert_eq!(imported_note("<b>", None), "\\<b\\>");
        // 閉じるための行を足すと、続くメモの解釈が変わる
        assert_eq!(imported_note("```\na", Some("```\na")), "\\`\\`\\`\na");
    }

    #[tokio::test]
    async fn rejects_large_and_binary_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("a.md");
        std::fs::write(&path, vec![b'a'; MAX_FILE_BYTES as usize + 1]).unwrap();
        assert_eq!(read_file(&path).await.unwrap_err(), ImportProblem::TooLarge);
        std::fs::write(&path, [0xff, 0xfe, 0]).unwrap();
        assert_eq!(read_file(&path).await.unwrap_err(), ImportProblem::Unreadable);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read_file(&path).await.unwrap_err(), ImportProblem::Unreadable);
    }

    #[tokio::test]
    async fn rejects_notes_that_do_not_match_the_file() {
        let desk = Desk::new();
        desk.add(1, URL, "a").await;
        let (page, _) = read_page("a.md".into(), &desk.only_file()).unwrap();
        let note = |text: &str, new_id: &str| CleanedNote { text: Some(text.into()), new_id: new_id.into() };
        for notes in [
            vec![],
            vec![vec![]],
            vec![vec![note("a", "x")]],
        ] {
            let receiver = Desk::new();
            let result =
                receiver.service.import(&receiver.folder, &Direct, vec![page.clone()], notes).await;
            assert_eq!(result.unwrap_err(), ErrorCode::InvalidRequest);
            assert!(receiver.files().is_empty());
        }
    }

    #[tokio::test]
    async fn exports_only_annotation_files_in_the_folder() {
        let desk = Desk::new();
        desk.add(1, URL, "1").await;
        desk.add(2, "https://e.example/b?token=x", "2").await;
        std::fs::write(desk.folder.join("secret.md"), "# 秘密").unwrap();
        let pages = desk.service.pages(&desk.folder).await.unwrap();
        assert_eq!(pages.len(), 2);
        let mut urls: Vec<_> = pages.iter().map(|page| page.url.as_deref().unwrap()).collect();
        urls.sort_unstable();
        assert_eq!(urls, [URL, "https://e.example/b?token=x"]);

        let out = tempfile::tempdir().unwrap();
        let export = |paths: Vec<String>, to: PathBuf| {
            let desk = &desk;
            async move { desk.service.export(&desk.folder, &Direct, &paths, &to).await }
        };
        let paths: Vec<String> = pages.iter().map(|page| page.path.clone()).collect();
        for _ in 0..2 {
            export(paths.clone(), out.path().into()).await.unwrap();
        }
        // 既にあるファイルは上書きしない
        assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 4);
        let single = out.path().join("一つ.md");
        export(vec![paths[0].clone()], single.clone()).await.unwrap();
        assert_eq!(std::fs::read(&single).unwrap(), std::fs::read(&paths[0]).unwrap());

        for bad in [
            vec![],
            vec![display(&desk.folder.join("secret.md"))],
            vec![paths[0].clone(), "C:/Windows/win.ini".into()],
        ] {
            assert!(export(bad, out.path().into()).await.is_err());
        }
    }
}
