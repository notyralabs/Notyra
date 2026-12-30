//! ブラウザーへの Native Messaging ホストの登録（現在のユーザーのみ）。

use std::io;
use std::path::Path;

use serde_json::json;

use super::protocol::allowed_origins;

pub use platform::{install, uninstall};

pub const HOST_NAME: &str = "net.y_shin.notyra.annotator";

fn manifest_file_name() -> String {
    format!("{HOST_NAME}.json")
}

fn unicode(path: &Path) -> io::Result<&str> {
    path.to_str().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "path is not valid Unicode")
    })
}

fn write_manifest(directory: &Path, executable: &Path) -> io::Result<()> {
    let manifest = json!({
        "name": HOST_NAME,
        "description": "Notyra Annotator",
        "path": unicode(executable)?,
        "type": "stdio",
        "allowed_origins": allowed_origins(),
    });
    let bytes = serde_json::to_vec_pretty(&manifest)?;
    super::settings::write_atomically(directory, &manifest_file_name(), &bytes)
}

fn remove_manifest(directory: &Path) -> io::Result<()> {
    match std::fs::remove_file(directory.join(manifest_file_name())) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// macOS は、ダウンロードした場所のまま開いたアプリを、読み取り専用の一時的な場所で動かす
/// （App Translocation）。終了するとなくなるので、ブラウザーには登録できない。
pub fn is_temporary_location() -> bool {
    cfg!(target_os = "macos")
        && std::env::current_exe().is_ok_and(|path| is_translocated(&path))
}

fn is_translocated(executable: &Path) -> bool {
    executable.components().any(|part| part.as_os_str() == "AppTranslocation")
}

/// レジストリに、アプリのデータフォルダーに置いた manifest の場所を書く
#[cfg(windows)]
mod platform {
    use super::*;

    /// NSIS のアンインストーラー（`nsis/installer.nsi`）でも同じキーを削除する
    const BROWSER_KEYS: [&str; 2] = [
        r"Software\Google\Chrome\NativeMessagingHosts",
        r"Software\Microsoft\Edge\NativeMessagingHosts",
    ];

    pub fn host_keys() -> impl Iterator<Item = String> {
        BROWSER_KEYS.iter().map(|key| format!(r"{key}\{HOST_NAME}"))
    }

    /// 登録する。実行ファイルが移動していれば、現在の場所に更新する。
    pub fn install(directory: &Path) -> io::Result<()> {
        write_manifest(directory, &std::env::current_exe()?)?;
        let manifest = directory.join(manifest_file_name());
        let manifest = unicode(&manifest)?;
        for key in host_keys() {
            windows_registry::CURRENT_USER
                .create(&key)
                .and_then(|key| key.set_string("", manifest))
                .map_err(io::Error::from)?;
        }
        Ok(())
    }

    /// 登録を取り消す。登録されていなくても成功とする。
    pub fn uninstall(directory: &Path) -> io::Result<()> {
        for key in host_keys() {
            if windows_registry::CURRENT_USER.open(&key).is_ok() {
                windows_registry::CURRENT_USER
                    .remove_tree(&key)
                    .map_err(io::Error::from)?;
            }
        }
        remove_manifest(directory)
    }
}

/// ブラウザーの設定フォルダーに manifest を置く
#[cfg(unix)]
mod platform {
    use std::path::PathBuf;

    use super::*;
    use crate::annotator::os::create_directory;

    #[cfg(target_os = "macos")]
    const BROWSER_DIRECTORIES: [&str; 2] = ["Google/Chrome", "Microsoft Edge"];
    #[cfg(not(target_os = "macos"))]
    const BROWSER_DIRECTORIES: [&str; 2] = ["google-chrome", "microsoft-edge"];

    pub fn host_directories(config: &Path) -> impl Iterator<Item = PathBuf> + '_ {
        BROWSER_DIRECTORIES
            .iter()
            .map(move |browser| config.join(browser).join("NativeMessagingHosts"))
    }

    /// Linux は `$XDG_CONFIG_HOME` か `~/.config`、macOS は `~/Library/Application Support`
    fn config_directory() -> io::Result<PathBuf> {
        dirs::config_dir().ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    /// AppImage の中の実行ファイルは終了するとなくなるので、AppImage 自体を登録する。
    /// 別の AppImage から引き継いだ環境変数は使わない。
    pub fn permanent_path(
        executable: PathBuf,
        image: Option<PathBuf>,
        mount: Option<PathBuf>,
    ) -> PathBuf {
        let inside = mount
            .and_then(|mount| mount.canonicalize().ok())
            .is_some_and(|mount| executable.starts_with(mount));
        match image {
            Some(image) if inside && image.is_absolute() => image,
            _ => executable,
        }
    }

    pub fn install_into(config: &Path, executable: &Path) -> io::Result<()> {
        for directory in host_directories(config) {
            // まだ起動していないブラウザーの設定フォルダーも、他のユーザーには見せない
            create_directory(&directory)?;
            write_manifest(&directory, executable)?;
        }
        Ok(())
    }

    pub fn uninstall_from(config: &Path) -> io::Result<()> {
        host_directories(config).try_for_each(|directory| remove_manifest(&directory))
    }

    /// 登録する。実行ファイルが移動していれば、現在の場所に更新する。
    pub fn install(_directory: &Path) -> io::Result<()> {
        if is_temporary_location() {
            return Err(io::Error::other("Notyra is running from a temporary location"));
        }
        let variable = |name| std::env::var_os(name).map(PathBuf::from);
        let executable = permanent_path(
            std::env::current_exe()?,
            variable("APPIMAGE"),
            variable("APPDIR"),
        );
        install_into(&config_directory()?, &executable)
    }

    /// 登録を取り消す。登録されていなくても成功とする。
    pub fn uninstall(_directory: &Path) -> io::Result<()> {
        uninstall_from(&config_directory()?)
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
    fn recognizes_translocated_apps() {
        for (path, expected) in [
            ("/private/var/folders/a/b/T/AppTranslocation/1-2/d/Notyra.app/Contents/MacOS/notyra", true),
            ("/Applications/Notyra.app/Contents/MacOS/notyra", false),
        ] {
            assert_eq!(is_translocated(Path::new(path)), expected, "{path}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn registers_and_unregisters_in_each_browser() {
        use std::os::unix::fs::PermissionsExt;

        let config = tempfile::tempdir().unwrap();
        let other = platform::host_directories(config.path()).next().unwrap().join("other.json");
        platform::uninstall_from(config.path()).unwrap();
        platform::install_into(config.path(), Path::new("/opt/notyra")).unwrap();
        std::fs::write(&other, "{}").unwrap();
        for directory in platform::host_directories(config.path()) {
            let bytes = std::fs::read(directory.join(manifest_file_name())).unwrap();
            let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(value["path"], "/opt/notyra");
            let browser = std::fs::metadata(directory.parent().unwrap()).unwrap();
            assert_eq!(browser.permissions().mode() & 0o777, 0o700);
        }
        platform::uninstall_from(config.path()).unwrap();
        for directory in platform::host_directories(config.path()) {
            assert!(!directory.join(manifest_file_name()).exists());
        }
        assert!(other.exists());
    }

    #[cfg(unix)]
    #[test]
    fn registers_the_app_image_instead_of_its_temporary_mount() {
        let mount = tempfile::tempdir().unwrap();
        let inside = mount.path().canonicalize().unwrap().join("usr/bin/notyra");
        let outside = std::path::PathBuf::from("/usr/bin/notyra");
        let image = Some(std::path::PathBuf::from("/home/a/Notyra.AppImage"));
        let directory = Some(mount.path().to_path_buf());
        let path = |executable: &std::path::PathBuf, image, mount| {
            platform::permanent_path(executable.clone(), image, mount)
        };
        assert_eq!(Some(path(&inside, image.clone(), directory.clone())), image);
        // 別の AppImage から起動された、通常の Notyra
        assert_eq!(path(&outside, image.clone(), directory), outside);
        assert_eq!(path(&outside, image, Some("".into())), outside);
        assert_eq!(path(&outside, None, None), outside);
    }

    #[cfg(windows)]
    #[test]
    fn uninstaller_removes_every_registered_key() {
        let script = include_str!("../../nsis/installer.nsi");
        for key in platform::host_keys() {
            assert!(script.contains(&format!("DeleteRegKey HKCU \"{key}\"")), "{key}");
        }
    }
}
