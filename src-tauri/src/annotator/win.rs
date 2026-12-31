//! Windows の通信路: 現在のユーザーだけが開ける名前付きパイプ。

use std::ffi::c_void;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use windows_sys::core::PWSTR;
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, ERROR_PIPE_BUSY, HANDLE};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER,
};
use windows_sys::Win32::System::Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
    QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

use super::pipe::MAX_CONNECTIONS;

pub type ServerStream = NamedPipeServer;
pub type ClientStream = NamedPipeClient;

/// パイプの名前空間は PC 全体で共有されるため、ユーザーごとに名前を分ける
pub fn endpoint() -> io::Result<PathBuf> {
    Ok(format!(
        r"\\.\pipe\net.y-shin.notyra.annotator.{}",
        current_user_sid()?
    )
    .into())
}

pub struct Incoming {
    name: PathBuf,
    security: UserOnly,
    waiting: NamedPipeServer,
}

impl Incoming {
    pub fn bind(name: &Path) -> io::Result<Self> {
        let security = UserOnly::new()?;
        let waiting = create_instance(name, &security, true)?;
        Ok(Self { name: name.into(), security, waiting })
    }

    /// 次の接続を待つ。確立できなかった場合は `None`
    pub async fn accept(&mut self) -> io::Result<Option<ServerStream>> {
        let connected = self.waiting.connect().await.is_ok();
        // 待機中のパイプが途切れないよう、処理を始める前に次を用意する
        let next = create_instance(&self.name, &self.security, false)?;
        let pipe = std::mem::replace(&mut self.waiting, next);
        Ok(connected.then_some(pipe))
    }
}

fn create_instance(name: &Path, security: &UserOnly, first: bool) -> io::Result<NamedPipeServer> {
    security.with_attributes(|attributes| {
        // SAFETY: attributes は、この呼び出しの間有効な SECURITY_ATTRIBUTES を指す
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .max_instances(MAX_CONNECTIONS + 2)
                .create_with_security_attributes_raw(name, attributes)
        }
    })
}

pub async fn connect(name: &Path) -> io::Result<ClientStream> {
    ClientOptions::new().open(name)
}

pub fn is_busy(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
}

pub async fn verify_client(pipe: &ServerStream) -> bool {
    verify_peer(pipe.as_raw_handle(), GetNamedPipeClientProcessId)
}

pub async fn verify_server(pipe: &ClientStream) -> bool {
    verify_peer(pipe.as_raw_handle(), GetNamedPipeServerProcessId)
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: 開くことに成功したハンドルだけを保持する
        unsafe { CloseHandle(self.0) };
    }
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// 現在のユーザーの SID（`S-1-5-21-…`）
fn current_user_sid() -> io::Result<String> {
    // SAFETY: 各 API の成功を確認してから結果を使う。バッファーは TOKEN_USER の
    // アラインメントを満たす u64 の配列で、GetTokenInformation が返した長さを確保する。
    unsafe {
        let mut token: HANDLE = null_mut();
        check(OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token))?;
        let token = OwnedHandle(token);

        let mut length = 0u32;
        GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut length);
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0u64; (length as usize).div_ceil(8)];
        check(GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            length,
            &mut length,
        ))?;
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();

        let mut text: PWSTR = null_mut();
        check(ConvertSidToStringSidW(user.User.Sid, &mut text))?;
        let characters = (0..).take_while(|&i| *text.add(i) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, characters));
        LocalFree(text.cast());
        Ok(sid)
    }
}

/// 現在のユーザーだけにアクセスを許可するセキュリティ記述子
struct UserOnly(PSECURITY_DESCRIPTOR);

// SAFETY: 作成後は変更しない、所有しているメモリーへのポインター
unsafe impl Send for UserOnly {}
unsafe impl Sync for UserOnly {}

impl UserOnly {
    fn new() -> io::Result<Self> {
        // P: 継承しない。許可する対象は現在のユーザーのみ（他のユーザー・匿名は拒否される）
        let sddl: Vec<u16> = format!("D:P(A;;GA;;;{})", current_user_sid()?)
            .encode_utf16()
            .chain([0])
            .collect();
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: sddl は NUL で終わる。成功したときだけ descriptor を使う
        check(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        })?;
        Ok(Self(descriptor))
    }

    fn with_attributes<T>(&self, use_attributes: impl FnOnce(*mut c_void) -> T) -> T {
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        };
        use_attributes((&raw mut attributes).cast())
    }
}

impl Drop for UserOnly {
    fn drop(&mut self) {
        // SAFETY: ConvertStringSecurityDescriptor… が確保したメモリー
        unsafe { LocalFree(self.0) };
    }
}

fn process_image(process_id: u32) -> io::Result<String> {
    // SAFETY: 開けたハンドルだけを使い、バッファーの長さを渡す
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id);
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = OwnedHandle(process);
        let mut buffer = vec![0u16; 32768];
        let mut length = buffer.len() as u32;
        check(QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            buffer.as_mut_ptr(),
            &mut length,
        ))?;
        Ok(String::from_utf16_lossy(&buffer[..length as usize]))
    }
}

/// 相手のプロセスが、自分と同じ実行ファイルかを調べる
fn is_same_executable(process_id: u32) -> bool {
    // SAFETY: 引数のない、常に成功する API
    let own = unsafe { GetCurrentProcessId() };
    matches!(
        (process_image(process_id), process_image(own)),
        (Ok(peer), Ok(own)) if peer.eq_ignore_ascii_case(&own)
    )
}

/// パイプの相手のプロセス ID を `query` で調べ、同じ実行ファイルかを確認する
fn verify_peer(
    handle: HANDLE,
    query: unsafe extern "system" fn(HANDLE, *mut u32) -> i32,
) -> bool {
    let mut process_id = 0u32;
    // SAFETY: 呼び出し側が開いているパイプのハンドルを渡す
    let found = unsafe { query(handle, &mut process_id) } != 0;
    found && process_id != 0 && is_same_executable(process_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_user_sid_and_builds_a_descriptor() {
        assert!(current_user_sid().unwrap().starts_with("S-1-"));
        UserOnly::new().unwrap().with_attributes(|a| assert!(!a.is_null()));
    }

    #[test]
    fn distinguishes_other_executables() {
        assert!(is_same_executable(std::process::id()));
        let mut other = std::process::Command::new("cmd.exe")
            .args(["/c", "pause"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert!(!is_same_executable(other.id()));
        other.kill().unwrap();
        other.wait().unwrap();
    }
}
