//! 拡張機能からの要求の処理。

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};

use super::format::{self, Annotation, Source};
use super::protocol::{Change, Creation, ErrorCode, Page, Request, Target, MAX_RESPONSE};
use super::store::{file_name, recorded_source, Store};
use crate::commands::markdown::{chrono_now, create_note_file, write_note_file};
use crate::plugins::PluginError;

/// 開いているエディターと同期しながら書き込む。`paths` は変更するファイル、
/// `operation` は新しく作ったファイルのパスを返す。
pub trait PageWriter {
    async fn write<F>(&self, paths: &[PathBuf], operation: F) -> Result<(), PluginError>
    where
        F: Future<Output = Result<Option<PathBuf>, PluginError>>;
}

pub struct Service {
    pub store: Arc<Store>,
    /// 読み込みから書き込みまでを1件ずつ行う
    pub operations: tokio::sync::Mutex<()>,
}

impl Default for Service {
    fn default() -> Self {
        Self { store: Arc::default(), operations: tokio::sync::Mutex::new(()) }
    }
}

pub(super) fn failed(message: String) -> PluginError {
    PluginError::Io { message }
}

impl Service {
    pub async fn run(
        &self,
        folder: &Path,
        writer: &impl PageWriter,
        request: Request,
    ) -> Result<Value, ErrorCode> {
        match request {
            Request::Status => Err(ErrorCode::Internal), // 保存先がなくても答えるため、呼び出し側で扱う
            Request::List(page) => self.list(folder, page).await,
            Request::Create(creation) => {
                let _guard = self.operations.lock().await;
                self.create(folder, writer, creation).await
            }
            Request::Update(change) => {
                let _guard = self.operations.lock().await;
                self.update(folder, writer, change).await
            }
            Request::Delete(target) => {
                let _guard = self.operations.lock().await;
                self.delete(folder, writer, target).await
            }
        }
    }

    pub(super) async fn all(&self, folder: &Path) -> Result<Vec<PathBuf>, ErrorCode> {
        let (store, folder) = (self.store.clone(), folder.to_path_buf());
        tokio::task::spawn_blocking(move || store.all(&folder))
            .await
            .map_err(|_| ErrorCode::Internal)
    }

    pub(super) async fn find(&self, folder: &Path, source: &Source) -> Result<Vec<PathBuf>, ErrorCode> {
        let (store, folder, source) = (self.store.clone(), folder.to_path_buf(), source.clone());
        tokio::task::spawn_blocking(move || store.find(&folder, &source))
            .await
            .map_err(|_| ErrorCode::Internal)
    }

    pub(super) async fn read(&self, path: &Path) -> Option<Vec<Annotation>> {
        let raw = tokio::fs::read_to_string(path).await.ok()?;
        Some(format::parse(&raw).into_iter().map(|(annotation, _)| annotation).collect())
    }

    /// `id` を含むファイル
    async fn locate(&self, files: &[PathBuf], id: &str) -> Option<(PathBuf, Annotation)> {
        for path in files {
            let annotations = self.read(path).await.unwrap_or_default();
            if let Some(annotation) = annotations.into_iter().find(|a| a.id == id) {
                return Some((path.clone(), annotation));
            }
        }
        None
    }

    async fn list(&self, folder: &Path, page: Page) -> Result<Value, ErrorCode> {
        // 応答の上限に収まるところで区切り、続きは `offset` で受け取る
        const BUDGET: usize = MAX_RESPONSE - 64 * 1024;
        let mut annotations = Vec::new();
        for path in self.find(folder, &page.source).await? {
            annotations.extend(self.read(&path).await.unwrap_or_default());
        }
        let total = annotations.len();
        let offset = page.offset as usize;
        let mut size = 0;
        let mut items = Vec::new();
        for annotation in annotations.into_iter().skip(offset) {
            let item = json!(annotation);
            size += item.to_string().len() + 1;
            if size > BUDGET && !items.is_empty() {
                break;
            }
            // 手で編集された巨大なメモは、1件で上限を超えることがある
            if size <= BUDGET {
                items.push(item);
            } else {
                items.push(json!({ "tooLarge": true }));
            }
        }
        let end = offset + items.len();
        Ok(json!({ "items": items, "next": (end < total).then_some(end) }))
    }

    async fn create(
        &self,
        folder: &Path,
        writer: &impl PageWriter,
        creation: Creation,
    ) -> Result<Value, ErrorCode> {
        let files = self.find(folder, &creation.source).await?;
        // 応答を受け取れずに送り直された場合は、二重に保存しない
        if let Some((_, existing)) = self.locate(&files, &creation.id).await {
            return Ok(json!(existing));
        }
        let now = chrono_now();
        let annotation = Annotation {
            id: creation.id,
            created_at: now.clone(),
            updated_at: now,
            selector: creation.selector,
            color: creation.color,
            // 次の編集の `baseNote` になるので、保存した形のまま返す
            note: format::clean_note(&creation.note),
        };
        let source = &creation.source;
        match files.first() {
            Some(path) => {
                edit(writer, path, |raw| {
                    Ok(format::append(raw, &with_link(raw, source), &annotation))
                })
                .await?;
            }
            None => {
                let title = format::page_title(&creation.title, source);
                let content = format::new_page(&title, source, &annotation);
                writer.write(&[], async {
                    create_note_file(folder, &file_name(&title), &content)
                        .await
                        .map(Some)
                        .map_err(failed)
                })
                .await
                .map_err(|_| ErrorCode::SaveFailed)?;
            }
        }
        Ok(json!(annotation))
    }

    async fn update(
        &self,
        folder: &Path,
        writer: &impl PageWriter,
        change: Change,
    ) -> Result<Value, ErrorCode> {
        let files = self.find(folder, &change.source).await?;
        let (path, _) = self.locate(&files, &change.id).await.ok_or(ErrorCode::NotFound)?;
        let mut saved = None;
        edit(writer, &path, |raw| {
            // エディターの未保存の変更が書き込まれた後の内容で判断する
            let (mut annotation, _) = format::parse(raw)
                .into_iter()
                .find(|(a, _)| a.id == change.id)
                .ok_or(ErrorCode::NotFound)?;
            let note = format::clean_note(&change.note);
            // Notyra で編集されたメモを、古い内容で上書きしない。
            // 既に同じ内容なら、応答を受け取れずに送り直されたもの
            if annotation.note != change.base_note && annotation.note != note {
                return Err(ErrorCode::Conflict);
            }
            annotation.note = note;
            annotation.color = change.color;
            annotation.updated_at = chrono_now();
            let source = with_link(raw, &change.source);
            let text = format::replace(raw, &source, &annotation).ok_or(ErrorCode::NotFound)?;
            saved = Some(annotation);
            Ok(text)
        })
        .await?;
        Ok(json!(saved))
    }

    async fn delete(
        &self,
        folder: &Path,
        writer: &impl PageWriter,
        target: Target,
    ) -> Result<Value, ErrorCode> {
        let files = self.find(folder, &target.source).await?;
        // 既に消えていれば、目的は達成されている
        if let Some((path, _)) = self.locate(&files, &target.id).await {
            edit(writer, &path, |raw| {
                format::remove(raw, &target.id, &chrono_now()).ok_or(ErrorCode::NotFound)
            })
            .await?;
        }
        Ok(json!({}))
    }
}

/// PC 内の PDF から、Web の同じ PDF のメモを変更しても、リンクを残す
pub(super) fn with_link(raw: &str, source: &Source) -> Source {
    let mut source = source.clone();
    if source.url.is_none() {
        source.url = recorded_source(raw).and_then(|recorded| recorded.url);
    }
    source
}

/// ファイルを読み、`change` の結果を書き込む。`change` が失敗したら何も書き込まない。
pub(super) async fn edit(
    writer: &impl PageWriter,
    path: &Path,
    change: impl FnOnce(&str) -> Result<String, ErrorCode>,
) -> Result<(), ErrorCode> {
    let mut rejected = None;
    let result = writer
        .write(&[path.to_path_buf()], async {
            let raw = tokio::fs::read_to_string(path).await?;
            match change(&raw) {
                Ok(text) => write_note_file(path, &text, None).await.map_err(failed)?,
                Err(code) => {
                    rejected = Some(code);
                    return Err(failed("rejected".into()));
                }
            }
            Ok(None)
        })
        .await;
    match (rejected, result) {
        (Some(code), _) => Err(code),
        (None, Ok(())) => Ok(()),
        (None, Err(_)) => Err(ErrorCode::SaveFailed),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::annotator::protocol::{self, allowed_origins};

    pub struct Direct;
    impl PageWriter for Direct {
        async fn write<F>(&self, _: &[PathBuf], operation: F) -> Result<(), PluginError>
        where
            F: Future<Output = Result<Option<PathBuf>, PluginError>>,
        {
            operation.await.map(|_| ())
        }
    }

    async fn send(service: &Service, folder: &Path, op: &str, params: Value) -> Result<Value, ErrorCode> {
        let message = json!({ "v": 1, "id": 1, "op": op, "params": params });
        let (_, request) = protocol::parse(&allowed_origins()[0], &message)?;
        service.run(folder, &Direct, request).await
    }

    const ID: &str = "00000000-0000-4000-8000-000000000001";
    const URL: &str = "https://e.example/a";

    fn creation(id: &str, url: &str, note: &str) -> Value {
        json!({
            "id": id, "source": { "url": url }, "title": "題名: 副題", "note": note, "color": "pink",
            "selector": { "quote": "q", "prefix": "p", "suffix": "s", "start": 1, "end": 2 },
        })
    }

    fn files(folder: &Path) -> usize {
        std::fs::read_dir(folder).unwrap().count()
    }

    #[tokio::test]
    async fn saves_one_file_per_page_and_manages_notes() {
        let directory = tempfile::tempdir().unwrap();
        let folder = std::fs::canonicalize(directory.path()).unwrap();
        let service = Service::default();
        let other = "00000000-0000-4000-8000-000000000002";

        let created = send(&service, &folder, "create", creation(ID, URL, "メモ")).await.unwrap();
        assert_eq!(created["note"], "メモ");
        // 同じ要求の送り直しと、同じページへの追加
        send(&service, &folder, "create", creation(ID, URL, "メモ")).await.unwrap();
        send(&service, &folder, "create", creation(other, &format!("{URL}?utm_source=x#y"), "2")).await.unwrap();
        assert_eq!(files(&folder), 1);
        assert!(folder.join("題名--副題.md").is_file());

        let list = send(&service, &folder, "list", json!({ "source": { "url": URL } })).await.unwrap();
        assert_eq!(list["items"].as_array().unwrap().len(), 2);
        assert_eq!(list["next"], Value::Null);
        assert_eq!(list["items"][0], created);

        let change = |base: &str, note: &str| json!({ "source": { "url": URL }, "id": ID, "baseNote": base, "note": note, "color": "blue" });
        assert_eq!(
            send(&service, &folder, "update", change("古い", "x")).await,
            Err(ErrorCode::Conflict)
        );
        let updated = send(&service, &folder, "update", change("メモ", "新しい")).await.unwrap();
        assert_eq!(updated["note"], "新しい");
        assert_eq!((&created["color"], &updated["color"]), (&json!("pink"), &json!("blue")));

        let target = json!({ "source": { "url": URL }, "id": ID });
        send(&service, &folder, "delete", target.clone()).await.unwrap();
        send(&service, &folder, "delete", target).await.unwrap();
        assert_eq!(
            send(&service, &folder, "update", change("新しい", "x")).await,
            Err(ErrorCode::NotFound)
        );
        let list = send(&service, &folder, "list", json!({ "source": { "url": URL } })).await.unwrap();
        assert_eq!(list["items"].as_array().unwrap().len(), 1);
        assert_eq!(list["items"][0]["id"], other);
    }

    #[tokio::test]
    async fn returned_notes_can_be_edited_and_resent() {
        let directory = tempfile::tempdir().unwrap();
        let folder = std::fs::canonicalize(directory.path()).unwrap();
        let service = Service::default();
        // 保存時に整えられる内容（末尾の改行、閉じていないコードブロック）
        let created = send(&service, &folder, "create", creation(ID, URL, "\n```js\nx\n\n")).await.unwrap();
        assert_eq!(created["note"], "```js\nx\n```");
        let change = json!({ "source": { "url": URL }, "id": ID, "baseNote": created["note"], "note": "y\n", "color": "pink" });
        let updated = send(&service, &folder, "update", change.clone()).await.unwrap();
        assert_eq!(updated["note"], "y");
        // 応答を受け取れずに送り直しても、競合とみなさない
        assert_eq!(send(&service, &folder, "update", change).await.unwrap()["note"], "y");
    }

    #[tokio::test]
    async fn finds_a_pdf_again_after_it_is_downloaded() {
        let directory = tempfile::tempdir().unwrap();
        let folder = std::fs::canonicalize(directory.path()).unwrap();
        let service = Service::default();
        let pdf = "0123456789abcdef0123456789abcdef";
        let (online, local) = (json!({ "url": "https://e.example/a.pdf", "pdf": pdf }), json!({ "pdf": pdf }));
        for (id, source) in [(ID, &online), ("00000000-0000-4000-8000-000000000002", &local)] {
            let mut note = creation(id, URL, "メモ");
            note["source"] = source.clone();
            note["selector"]["page"] = json!(3);
            send(&service, &folder, "create", note).await.unwrap();
        }
        assert_eq!(files(&folder), 1);
        let change = json!({ "source": local, "id": ID, "baseNote": "メモ", "note": "変更", "color": "blue" });
        send(&service, &folder, "update", change).await.unwrap();
        let text = std::fs::read_to_string(folder.join("題名--副題.md")).unwrap();
        assert_eq!(text.matches("[p. 3 ↗](<https://e.example/a.pdf#page=3>)").count(), 2, "{text}");
        for source in [online, local] {
            let list = send(&service, &folder, "list", json!({ "source": source })).await.unwrap();
            assert_eq!(list["items"].as_array().unwrap().len(), 2);
            assert_eq!(list["items"][1]["selector"]["page"], 3);
        }
    }

    #[tokio::test]
    async fn keeps_pages_with_the_same_title_apart() {
        let directory = tempfile::tempdir().unwrap();
        let folder = std::fs::canonicalize(directory.path()).unwrap();
        let service = Service::default();
        send(&service, &folder, "create", creation(ID, URL, "1")).await.unwrap();
        send(&service, &folder, "create", creation(ID, "https://e.example/b", "2")).await.unwrap();
        assert_eq!(files(&folder), 2);
    }

    #[tokio::test]
    async fn pages_long_lists_within_the_response_limit() {
        let directory = tempfile::tempdir().unwrap();
        let folder = std::fs::canonicalize(directory.path()).unwrap();
        let service = Service::default();
        let note = "あ".repeat(protocol::MAX_NOTE);
        for n in 0..40 {
            let id = format!("00000000-0000-4000-8000-{n:012}");
            send(&service, &folder, "create", creation(&id, URL, &note)).await.unwrap();
        }
        let (mut offset, mut ids, mut pages) = (json!(0), Vec::new(), 0);
        while !offset.is_null() {
            let list = send(&service, &folder, "list", json!({ "source": { "url": URL }, "offset": offset }))
                .await
                .unwrap();
            assert!(protocol::ok_response(1, &list).to_string().len() <= MAX_RESPONSE);
            ids.extend(list["items"].as_array().unwrap().iter().map(|a| a["id"].to_string()));
            offset = list["next"].clone();
            pages += 1;
        }
        assert!(pages > 1);
        assert_eq!(ids.len(), 40);
    }

    /// 拡張機能のテスト（`tests/native.test.ts`）と同じ取り決めに従う
    #[tokio::test]
    async fn keeps_the_contract_with_the_extension() {
        use crate::annotator::{format::Color, registration::HOST_NAME};

        let mut contract: Value = serde_json::from_str(include_str!("contract.json")).unwrap();
        let requests: Vec<Value> = serde_json::from_value(contract["requests"].take()).unwrap();
        let colors = [Color::Yellow, Color::Green, Color::Blue, Color::Pink, Color::Purple];
        assert_eq!(
            contract,
            json!({
                "extensionId": protocol::ALLOWED_EXTENSION_IDS[0],
                "hostName": HOST_NAME,
                "maxNote": protocol::MAX_NOTE,
                "maxQuote": protocol::MAX_QUOTE,
                "colors": colors,
                "requests": null,
            })
        );
        assert!(!requests.is_empty());
        let directory = tempfile::tempdir().unwrap();
        let folder = std::fs::canonicalize(directory.path()).unwrap();
        let service = Service::default();
        for message in requests {
            let (_, request) = protocol::parse(&allowed_origins()[0], &message).unwrap();
            if !matches!(request, Request::Status) {
                service.run(&folder, &Direct, request).await.unwrap_or_else(|code| panic!("{message}: {code:?}"));
            }
        }
    }
}
