//! ブラウザーへの Native Messaging ホストの登録（現在のユーザーのみ）。

use std::io;
use std::path::Path;

use serde_json::json;

use super::protocol::allowed_origins;

pub const HOST_NAME: &str = "net.y_shin.notyra.annotator";

/// NSIS のアンインストーラー（`nsis/installer.nsi`）でも同じキーを削除する
const BROWSER_KEYS: [&str; 2] = [
    r"Software\Google\Chrome\NativeMessagingHosts",
    r"Software\Microsoft\Edge\NativeMessagingHosts",
];

fn manifest_file_name() -> String {
    format!("{HOST_NAME}.json")
}

fn host_keys() -> impl Iterator<Item = String> {
    BROWSER_KEYS.iter().map(|key| format!(r"{key}\{HOST_NAME}"))
}

fn manifest(executable: &Path) -> serde_json::Value {
    json!({
        "name": HOST_NAME,
        "description": "Notyra Annotator",
        "path": executable,
        "type": "stdio",
        "allowed_origins": allowed_origins(),
    })
}

fn write_manifest(directory: &Path, executable: &Path) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(&manifest(executable))?;
    super::settings::write_atomically(directory, &manifest_file_name(), &bytes)
}

/// 登録する。実行ファイルが移動していれば、現在の場所に更新する。
#[cfg(windows)]
pub fn install(directory: &Path) -> io::Result<()> {
    write_manifest(directory, &std::env::current_exe()?)?;
    let manifest = directory.join(manifest_file_name());
    let manifest = manifest.to_str().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "manifest path is not valid Unicode")
    })?;
    for key in host_keys() {
        windows_registry::CURRENT_USER
            .create(&key)
            .and_then(|key| key.set_string("", manifest))
            .map_err(io::Error::from)?;
    }
    Ok(())
}

/// 登録を取り消す。登録されていなくても成功とする。
#[cfg(windows)]
pub fn uninstall(directory: &Path) -> io::Result<()> {
    for key in host_keys() {
        if windows_registry::CURRENT_USER.open(&key).is_ok() {
            windows_registry::CURRENT_USER
                .remove_tree(&key)
                .map_err(io::Error::from)?;
        }
    }
    match std::fs::remove_file(directory.join(manifest_file_name())) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_allows_only_the_known_extensions() {
        let directory = tempfile::tempdir().unwrap();
        let executable = Path::new(r"C:\Program Files\Notyra\notyra.exe");
        write_manifest(directory.path(), executable).unwrap();
        let bytes = std::fs::read(directory.path().join(manifest_file_name())).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["name"], HOST_NAME);
        assert_eq!(value["type"], "stdio");
        assert_eq!(value["path"], r"C:\Program Files\Notyra\notyra.exe");
        let origins = value["allowed_origins"].as_array().unwrap();
        assert!(!origins.is_empty());
        for origin in origins {
            let id = origin
                .as_str()
                .and_then(|o| o.strip_prefix("chrome-extension://")?.strip_suffix('/'))
                .unwrap();
            assert_eq!(id.len(), 32);
            assert!(id.bytes().all(|b| (b'a'..=b'p').contains(&b)));
        }
    }

    #[test]
    fn uninstaller_removes_every_registered_key() {
        let script = include_str!("../../nsis/installer.nsi");
        for key in host_keys() {
            assert!(script.contains(&format!("DeleteRegKey HKCU \"{key}\"")), "{key}");
        }
    }
}
