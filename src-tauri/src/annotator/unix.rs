//! macOS と Linux の通信路: 現在のユーザーだけが入れるフォルダーに置く Unix ドメインソケット。

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::net::{UnixListener, UnixStream};
use tokio::time::sleep;

pub type ServerStream = UnixStream;
pub type ClientStream = UnixStream;

/// `tauri.conf.json` の `identifier`。中継モードでは Tauri を起動しないので、ここにも書く
const IDENTIFIER: &str = "net.y-shin.notyra";
const ACCEPT_RETRY: Duration = Duration::from_millis(50);

/// ソケットを置く場所。
///
/// ソケットのパスは macOS で 103 バイト、Linux で 107 バイトまで。ホームフォルダーの
/// 場所によっては超えるので、macOS では長さの変わらない場所に置き、Linux では
/// [`short_path`] を使う。
pub fn endpoint() -> io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    let base = darwin_user_directory()?;
    #[cfg(not(target_os = "macos"))]
    let base = dirs::data_dir().ok_or(io::ErrorKind::NotFound)?;
    Ok(base.join(IDENTIFIER).join("annotator").join("notyra.sock"))
}

/// macOS がユーザーごとに用意する `/var/folders/…/0/`。環境変数や起動方法では変わらない
#[cfg(target_os = "macos")]
fn darwin_user_directory() -> io::Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt;

    let mut buffer = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: 書き込み先のバッファーと、その長さを渡す
    let length = unsafe {
        libc::confstr(libc::_CS_DARWIN_USER_DIR, buffer.as_mut_ptr().cast(), buffer.len())
    };
    // 長さは末尾の NUL を含む。0 は失敗を表す
    if length < 2 || length > buffer.len() {
        return Err(io::Error::last_os_error());
    }
    buffer.truncate(length - 1);
    Ok(std::ffi::OsString::from_vec(buffer).into())
}

/// 開いたフォルダーを経由する、同じソケットを指す短いパス。
/// 使い終わるまで、フォルダーを開いたままにする。
#[cfg(not(target_os = "macos"))]
fn short_path(path: &Path) -> io::Result<(PathBuf, File)> {
    use std::os::fd::AsRawFd;

    let (Some(directory), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let directory = File::open(directory)?;
    let path = Path::new("/proc/self/fd").join(directory.as_raw_fd().to_string()).join(name);
    Ok((path, directory))
}

#[cfg(target_os = "macos")]
fn short_path(path: &Path) -> io::Result<(PathBuf, ())> {
    Ok((path.into(), ()))
}

fn current_user() -> u32 {
    // SAFETY: 引数のない、常に成功する API
    unsafe { libc::geteuid() }
}

/// フォルダーを作る。新しく作るものは、現在のユーザーだけが入れるようにする
pub fn create_directory(directory: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(directory)
}

fn make_private(directory: &Path) -> io::Result<()> {
    create_directory(directory)?;
    if fs::metadata(directory)?.uid() != current_user() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    fs::set_permissions(directory, Permissions::from_mode(0o700))
}

pub struct Incoming {
    path: PathBuf,
    listener: UnixListener,
    /// 受け付けている間はロックしておく。終了すれば、異常終了でも OS が解除する
    _lock: File,
}

impl Incoming {
    /// 他の Notyra が受け付けていれば失敗する
    pub fn bind(path: &Path) -> io::Result<Self> {
        make_private(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(path.with_extension("lock"))?;
        lock.try_lock()?;
        // ソケットのファイルは終了後も残る。ロックを取れたので、使われていないと分かる
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let (short, _directory) = short_path(path)?;
        let listener = UnixListener::bind(short)?;
        fs::set_permissions(path, Permissions::from_mode(0o600))?;
        Ok(Self { path: path.into(), listener, _lock: lock })
    }

    /// 次の接続を待つ。確立できなかった場合は `None`
    pub async fn accept(&mut self) -> io::Result<Option<ServerStream>> {
        match self.listener.accept().await {
            Ok((stream, _)) => Ok(Some(stream)),
            Err(_) => {
                // 開けるファイルの数の上限など。すぐに繰り返すと CPU を使い続ける
                sleep(ACCEPT_RETRY).await;
                Ok(None)
            }
        }
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub async fn connect(path: &Path) -> io::Result<ClientStream> {
    let (short, _directory) = short_path(path)?;
    UnixStream::connect(short).await
}

pub fn is_busy(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::WouldBlock
}

pub async fn verify_client(stream: &ServerStream) -> bool {
    verify_peer(stream).await
}

pub async fn verify_server(stream: &ClientStream) -> bool {
    verify_peer(stream).await
}

/// 相手が、同じユーザーが動かしている同じ実行ファイルかを調べる
async fn verify_peer(stream: &UnixStream) -> bool {
    let Ok(peer) = stream.peer_cred() else { return false };
    let Some(process_id) = peer.pid().filter(|id| *id > 0) else { return false };
    peer.uid() == current_user()
        && tokio::task::spawn_blocking(move || is_same_executable(process_id))
            .await
            .unwrap_or(false)
}

#[cfg(target_os = "macos")]
fn is_same_executable(process_id: i32) -> bool {
    fn path(process_id: i32) -> Option<Vec<u8>> {
        let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: 書き込み先のバッファーと、その長さを渡す
        let length = unsafe {
            libc::proc_pidpath(process_id, buffer.as_mut_ptr().cast(), buffer.len() as u32)
        };
        buffer.truncate(usize::try_from(length).ok().filter(|length| *length > 0)?);
        Some(buffer)
    }
    path(process_id).is_some_and(|peer| Some(peer) == path(std::process::id() as i32))
}

#[cfg(not(target_os = "macos"))]
fn is_same_executable(process_id: i32) -> bool {
    let peer = PathBuf::from(format!("/proc/{process_id}/exe"));
    is_same_program(&peer, Path::new("/proc/self/exe")).unwrap_or(false)
}

/// AppImage は起動するたびに別の場所にマウントされるので、別のファイルなら内容を比べる
#[cfg(not(target_os = "macos"))]
fn is_same_program(left: &Path, right: &Path) -> io::Result<bool> {
    use std::io::Read;

    let (mut left, mut right) = (File::open(left)?, File::open(right)?);
    let (a, b) = (left.metadata()?, right.metadata()?);
    if (a.dev(), a.ino()) == (b.dev(), b.ino()) {
        return Ok(true);
    }
    if a.len() != b.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (vec![0u8; 1 << 17], vec![0u8; 1 << 17]);
    loop {
        let length = left.read(&mut a)?;
        if length == 0 {
            return Ok(right.read(&mut b)? == 0);
        }
        right.read_exact(&mut b[..length])?;
        if a[..length] != b[..length] {
            return Ok(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn uses_the_same_folder_as_the_app() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        assert_eq!(config["identifier"], IDENTIFIER);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_socket_path_does_not_depend_on_the_home_folder() {
        use std::os::unix::ffi::OsStrExt;

        let path = endpoint().unwrap();
        assert!(path.starts_with("/var/folders"), "{path:?}");
        assert!(path.as_os_str().as_bytes().len() <= 103, "{path:?}");
        assert_eq!(fs::metadata(darwin_user_directory().unwrap()).unwrap().uid(), current_user());
    }

    /// ホームフォルダーの場所が長くても使える
    #[cfg(not(target_os = "macos"))]
    #[tokio::test]
    async fn accepts_folders_longer_than_the_socket_limit() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("a".repeat(200)).join("s.sock");
        assert_eq!(connect(&path).await.unwrap_err().kind(), io::ErrorKind::NotFound);
        let incoming = Incoming::bind(&path).unwrap();
        assert!(connect(&path).await.is_ok());
        assert_eq!(mode(&path), 0o600);
        drop(incoming);
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn only_the_current_user_can_reach_the_socket() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("annotator");
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, Permissions::from_mode(0o755)).unwrap();
        let path = directory.join("s.sock");
        let incoming = Incoming::bind(&path).unwrap();
        assert_eq!((mode(&directory), mode(&path)), (0o700, 0o600));
        drop(incoming);
        assert!(!path.exists());
    }

    /// 異常終了で残ったソケットは、起動していないものとして扱い、次の起動で置き換える
    #[tokio::test]
    async fn replaces_a_socket_left_by_a_crash() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("s.sock");
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        assert_eq!(
            connect(&path).await.unwrap_err().kind(),
            io::ErrorKind::ConnectionRefused
        );
        let _incoming = Incoming::bind(&path).unwrap();
        assert!(connect(&path).await.is_ok());
    }

    #[test]
    fn distinguishes_other_executables() {
        assert!(is_same_executable(std::process::id() as i32));
        let mut other = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        assert!(!is_same_executable(other.id() as i32));
        other.kill().unwrap();
        other.wait().unwrap();
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn compares_the_contents_of_different_files() {
        let root = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let path = root.path().join(name);
            fs::write(&path, bytes).unwrap();
            path
        };
        let mut bytes = vec![7u8; 300_000];
        let original = write("original", &bytes);
        assert!(is_same_program(&original, &write("copy", &bytes)).unwrap());
        assert!(!is_same_program(&original, &write("short", &bytes[1..])).unwrap());
        bytes[299_999] = 8;
        assert!(!is_same_program(&original, &write("changed", &bytes)).unwrap());
    }
}
