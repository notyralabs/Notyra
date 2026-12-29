//! ブラウザー連携の状態と、有効・無効の切り替え。

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use serde::Serialize;
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Manager};
use tokio::sync::Mutex;

use super::protocol::ErrorCode;
use super::service::{PageWriter, Service};
use super::settings::AnnotatorSettings;
use super::transfer::{self, CleanedNote, ImportPage, ImportPreview, ImportProblem, ImportResult, PageSummary};
use crate::plugins::PluginError;

#[derive(Default)]
struct Inner {
    settings: AnnotatorSettings,
    server: Option<JoinHandle<()>>,
}

pub struct AnnotatorState {
    directory: PathBuf,
    inner: Mutex<Inner>,
    service: Service,
    /// 確認を待っているファイル。画面からは番号だけを受け取り、確認した内容だけを取り込む
    pending: Mutex<Option<(u32, Vec<ImportPage>)>>,
}

/// 設定画面に渡す状態
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotatorView {
    pub supported: bool,
    pub enabled: bool,
    /// 拡張機能からの接続を受け付けている
    pub running: bool,
    pub folder: Option<String>,
    pub folder_available: bool,
}

/// インポートの確認画面に渡す内容
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    pub token: u32,
    pub pages: Vec<ImportPreview>,
    pub problems: Vec<ImportFailure>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportFailure {
    pub file: String,
    pub problem: ImportProblem,
}

fn code_error(code: ErrorCode) -> PluginError {
    PluginError::Io { message: format!("{code:?}") }
}

fn io_error(error: std::io::Error) -> PluginError {
    PluginError::Io { message: error.to_string() }
}

impl Inner {
    fn view(&self) -> AnnotatorView {
        AnnotatorView {
            supported: cfg!(windows),
            enabled: self.settings.enabled,
            running: self.server.as_ref().is_some_and(|s| !s.inner().is_finished()),
            folder: self.settings.folder.clone(),
            folder_available: self.settings.folder_available(),
        }
    }

    fn stop(&mut self) {
        if let Some(server) = self.server.take() {
            server.abort();
        }
    }
}

impl AnnotatorState {
    pub fn load(directory: PathBuf) -> Self {
        let settings = AnnotatorSettings::load(&directory);
        Self {
            directory,
            inner: Mutex::new(Inner { settings, server: None }),
            service: Service::default(),
            pending: Mutex::default(),
        }
    }

    pub async fn view(&self) -> AnnotatorView {
        self.inner.lock().await.view()
    }

    /// 連携が有効なら、起動時に登録を最新にして受け付けを始める
    pub async fn resume(&self, app: &AppHandle) -> Result<(), PluginError> {
        let mut inner = self.inner.lock().await;
        if inner.settings.enabled {
            self.start(&mut inner, app).await?;
        }
        Ok(())
    }

    pub async fn set_enabled(
        &self,
        app: &AppHandle,
        enabled: bool,
    ) -> Result<AnnotatorView, PluginError> {
        let mut inner = self.inner.lock().await;
        if enabled {
            self.start(&mut inner, app).await?;
        } else {
            inner.stop();
            self.unregister()?;
        }
        let settings = AnnotatorSettings { enabled, ..inner.settings.clone() };
        settings.save(&self.directory).map_err(io_error)?;
        inner.settings = settings;
        Ok(inner.view())
    }

    /// `folder` は登録済みのルートフォルダーの内側であることを確認済みのパス
    pub async fn set_folder(&self, folder: String) -> Result<AnnotatorView, PluginError> {
        let mut inner = self.inner.lock().await;
        let settings = AnnotatorSettings { folder: Some(folder), ..inner.settings.clone() };
        settings.save(&self.directory).map_err(io_error)?;
        inner.settings = settings;
        Ok(inner.view())
    }

    /// 保存先。設定されていないか、見つからなければエラー
    async fn folder(&self) -> Result<PathBuf, PluginError> {
        let view = self.view().await;
        let folder = view.folder.unwrap_or_default();
        if view.folder_available { Ok(folder.into()) } else { Err(PluginError::NotFound { path: folder }) }
    }

    pub async fn pages(&self) -> Result<Vec<PageSummary>, PluginError> {
        self.service.pages(&self.folder().await?).await.map_err(code_error)
    }

    pub async fn export(
        &self,
        app: &AppHandle,
        paths: &[String],
        destination: &Path,
    ) -> Result<(), PluginError> {
        let folder = self.folder().await?;
        self.service.export(&folder, &EditorSync(app), paths, destination).await
    }

    /// 選んだファイルを読み、確認画面に出す内容を返す
    pub async fn prepare_import(&self, files: &[PathBuf]) -> ImportRequest {
        let mut request = ImportRequest::default();
        let mut pages = Vec::new();
        for path in files {
            match transfer::read_file(path).await {
                Ok((page, preview)) => {
                    pages.push(page);
                    request.pages.push(preview);
                }
                Err(problem) => request.problems.push(ImportFailure {
                    file: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                    problem,
                }),
            }
        }
        let mut pending = self.pending.lock().await;
        static NEXT: AtomicU32 = AtomicU32::new(1);
        request.token = NEXT.fetch_add(1, Ordering::Relaxed);
        *pending = Some((request.token, pages));
        request
    }

    pub async fn import(
        &self,
        app: &AppHandle,
        token: u32,
        notes: Vec<Vec<CleanedNote>>,
    ) -> Result<ImportResult, PluginError> {
        let folder = self.folder().await?;
        let (_, pages) = self
            .pending
            .lock()
            .await
            .take_if(|(pending, _)| *pending == token)
            .ok_or_else(|| code_error(ErrorCode::InvalidRequest))?;
        self.service.import(&folder, &EditorSync(app), pages, notes).await.map_err(code_error)
    }

    #[cfg(windows)]
    async fn start(&self, inner: &mut Inner, app: &AppHandle) -> Result<(), PluginError> {
        use super::{pipe, registration};

        if !inner.view().running {
            // 受け付けを始められない場合は、ブラウザーに登録しない
            let name = pipe::pipe_name().map_err(io_error)?;
            let listener = pipe::Listener::bind_after_stop(&name)
                .await
                .map_err(io_error)?;
            let app = app.clone();
            inner.server = Some(tauri::async_runtime::spawn(async move {
                let handler = move |request| {
                    let app = app.clone();
                    async move { respond(&app, request).await }
                };
                if let Err(error) = listener.serve(handler).await {
                    eprintln!("[notyra] annotator connection stopped: {error}");
                }
            }));
        }
        registration::install(&self.directory).map_err(|error| {
            inner.stop();
            io_error(error)
        })
    }

    #[cfg(not(windows))]
    async fn start(&self, _inner: &mut Inner, _app: &AppHandle) -> Result<(), PluginError> {
        Err(PluginError::Io { message: "unsupported platform".into() })
    }

    #[cfg(windows)]
    fn unregister(&self) -> Result<(), PluginError> {
        super::registration::uninstall(&self.directory).map_err(io_error)
    }

    #[cfg(not(windows))]
    fn unregister(&self) -> Result<(), PluginError> {
        Ok(())
    }
}

#[cfg(windows)]
async fn respond(app: &AppHandle, request: super::protocol::PipeRequest) -> Vec<u8> {
    use super::protocol::{error_response, ok_response, parse, Request};

    let state = app.state::<AnnotatorState>();
    let answer = async {
        let (id, request) = parse(&request.origin, &request.message)?;
        let view = state.view().await;
        let folder = view.folder.filter(|_| view.folder_available);
        let result = match (request, folder) {
            (Request::Status, folder) => serde_json::json!({
                "appVersion": app.package_info().version.to_string(),
                "ready": folder.is_some(),
            }),
            (_, None) => return Err(ErrorCode::NoFolder),
            (request, Some(folder)) => {
                let writer = EditorSync(app);
                state.service.run(Path::new(&folder), &writer, request).await?
            }
        };
        Ok(ok_response(id, &result))
    };
    answer
        .await
        .unwrap_or_else(|code| error_response(&request.message, code))
        .to_string()
        .into_bytes()
}

/// 開いているエディターの未保存の変更を先に書き込ませ、変更後に読み直させる
struct EditorSync<'a>(&'a AppHandle);

impl PageWriter for EditorSync<'_> {
    async fn write<F>(&self, paths: &[PathBuf], operation: F) -> Result<(), PluginError>
    where
        F: Future<Output = Result<Option<PathBuf>, PluginError>>,
    {
        let text = |path: &Path| path.to_string_lossy().replace('\\', "/");
        let state = self.0.state::<crate::AppState>();
        let mut names: Vec<String> = paths.iter().map(|path| text(path)).collect();
        // エディターが別の表記で開いている同じファイルにも知らせる
        let open: Vec<String> = state.watchers.lock().keys().cloned().collect();
        for name in open {
            let same = paths.iter().any(|path| {
                crate::commands::markdown::is_same_note_file(Path::new(&name), path)
            });
            if same && !names.contains(&name) {
                names.push(name);
            }
        }
        let kind = if paths.is_empty() { "create" } else { "update" };
        state
            .note_sync
            .mutate(self.0, kind, names, async {
                let created = operation.await?;
                Ok(((), created.map(|path| text(&path))))
            })
            .await
    }
}

pub fn setup(app: &AppHandle) -> Result<(), tauri::Error> {
    app.manage(AnnotatorState::load(app.path().app_data_dir()?.join("annotator")));
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = app.state::<AnnotatorState>().resume(&app).await {
            eprintln!("[notyra] could not start annotator connection: {error}");
        }
    });
    Ok(())
}
