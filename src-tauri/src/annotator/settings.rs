//! `{app_data_dir}/annotator/settings.json`。画面側の設定は localStorage にあり
//! Rust から読めないため、ブラウザー連携の設定はこのファイルに保存する。

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "settings.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AnnotatorSettings {
    pub enabled: bool,
    /// メモの保存先（登録済みのルートフォルダーの内側の絶対パス）
    pub folder: Option<String>,
}

impl AnnotatorSettings {
    /// 読み込めない場合は、連携が無効の既定値に戻す
    pub fn load(directory: &Path) -> Self {
        std::fs::read(directory.join(FILE_NAME))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, directory: &Path) -> io::Result<()> {
        write_atomically(directory, FILE_NAME, &serde_json::to_vec_pretty(self)?)
    }

    pub fn folder_available(&self) -> bool {
        self.folder.as_deref().is_some_and(|f| Path::new(f).is_dir())
    }
}

pub fn write_atomically(directory: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    std::fs::create_dir_all(directory)?;
    let temporary = directory.join(format!(".{name}.tmp"));
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(temporary, directory.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_defaults_to_disabled() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("annotator");
        assert_eq!(AnnotatorSettings::load(&path), AnnotatorSettings::default());
        let settings = AnnotatorSettings {
            enabled: true,
            folder: Some(directory.path().to_string_lossy().into_owned()),
        };
        settings.save(&path).unwrap();
        assert_eq!(AnnotatorSettings::load(&path), settings);
        assert!(settings.folder_available());

        std::fs::write(path.join(FILE_NAME), b"{ broken").unwrap();
        assert!(!AnnotatorSettings::load(&path).enabled);
    }
}
