//! ブラウザー連携（Notyra Annotator）の設定コマンド。

use std::path::{Path, PathBuf};

use tauri::{command, AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::annotator::state::{AnnotatorState, AnnotatorView, ImportRequest};
use crate::annotator::transfer::{CleanedNote, ImportResult, PageSummary, MAX_FILES};
use crate::plugins::notes_scope::resolve_within_roots;
use crate::plugins::PluginError;

#[command]
pub async fn annotator_get_state(
    state: State<'_, AnnotatorState>,
) -> Result<AnnotatorView, PluginError> {
    Ok(state.view().await)
}

#[command]
pub async fn annotator_set_enabled(
    app: AppHandle,
    state: State<'_, AnnotatorState>,
    enabled: bool,
) -> Result<AnnotatorView, PluginError> {
    state.set_enabled(&app, enabled).await
}

/// 保存先を変更する。ルートフォルダーの外は一覧に表示されないため拒否する。
#[command]
pub async fn annotator_set_folder(
    state: State<'_, AnnotatorState>,
    roots: Vec<String>,
    folder: String,
) -> Result<AnnotatorView, PluginError> {
    let folder = validate_folder(&roots, &folder)?;
    state.set_folder(folder).await
}

/// 書き出せるメモのファイル
#[command]
pub async fn annotator_list_pages(
    state: State<'_, AnnotatorState>,
) -> Result<Vec<PageSummary>, PluginError> {
    state.pages().await
}

/// 書き出す場所を尋ねてから、選んだファイルを書き出す。取り消したら `None`
#[command]
pub async fn annotator_export(
    app: AppHandle,
    state: State<'_, AnnotatorState>,
    paths: Vec<String>,
) -> Result<Option<String>, PluginError> {
    let dialog = app.dialog().file();
    let destination = match paths.as_slice() {
        [path] => {
            let name = Path::new(path).file_name().unwrap_or_default().to_string_lossy();
            dialog.set_file_name(name).add_filter("Markdown", &["md"]).blocking_save_file()
        }
        _ => dialog.blocking_pick_folder(),
    };
    let Some(destination) = destination.and_then(|path| path.into_path().ok()) else {
        return Ok(None);
    };
    state.export(&app, &paths, &destination).await?;
    Ok(Some(destination.to_string_lossy().replace('\\', "/")))
}

/// 受け取ったファイルを選んで読む。まだ何も保存しない。取り消したら `None`
#[command]
pub async fn annotator_open_import(
    app: AppHandle,
    state: State<'_, AnnotatorState>,
) -> Result<Option<ImportRequest>, PluginError> {
    let files = app.dialog().file().add_filter("Markdown", &["md"]).blocking_pick_files();
    let Some(files) = files else { return Ok(None) };
    if files.len() > MAX_FILES {
        return Err(PluginError::Io { message: format!("too many files (max {MAX_FILES})") });
    }
    let files: Vec<PathBuf> = files.into_iter().filter_map(|file| file.into_path().ok()).collect();
    Ok(Some(state.prepare_import(&files).await))
}

/// 確認の済んだファイルを保存先に取り込む
#[command]
pub async fn annotator_import(
    app: AppHandle,
    state: State<'_, AnnotatorState>,
    token: u32,
    notes: Vec<Vec<CleanedNote>>,
) -> Result<ImportResult, PluginError> {
    state.import(&app, token, notes).await
}

fn validate_folder(roots: &[String], folder: &str) -> Result<String, PluginError> {
    let roots: Vec<PathBuf> = roots.iter().map(PathBuf::from).collect();
    let resolved = resolve_within_roots(Path::new(folder), &roots)?;
    if !resolved.is_dir() {
        return Err(PluginError::NotFound { path: folder.into() });
    }
    Ok(resolved.to_string_lossy().replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_existing_folders_inside_the_roots() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("notes");
        std::fs::create_dir_all(root.join("web")).unwrap();
        std::fs::create_dir_all(directory.path().join("other")).unwrap();
        std::fs::write(root.join("a.md"), "").unwrap();
        let path = |p: PathBuf| p.to_string_lossy().into_owned();
        let roots = [path(root.clone())];

        assert!(validate_folder(&roots, &path(root.clone())).is_ok());
        assert!(validate_folder(&roots, &path(root.join("web"))).unwrap().ends_with("notes/web"));
        assert!(matches!(
            validate_folder(&roots, &path(root.join("../other"))),
            Err(PluginError::OutOfScope { .. })
        ));
        assert!(matches!(
            validate_folder(&roots, &path(root.join("a.md"))),
            Err(PluginError::NotFound { .. })
        ));
        assert!(matches!(
            validate_folder(&roots, &path(root.join("missing"))),
            Err(PluginError::NotFound { .. })
        ));
        assert!(validate_folder(&[], &path(root)).is_err());
    }
}
