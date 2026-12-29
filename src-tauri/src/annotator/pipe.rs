//! 中継と本体をつなぐ名前付きパイプ。
//!
//! - 現在のユーザーだけが開ける。ネットワーク経由の接続は拒否する
//! - 両端で、相手が同じ実行ファイルのプロセスかを確認する
//! - 1接続で1要求だけを扱う

use std::future::Future;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout, Instant};
use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;
use windows_sys::Win32::System::Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId};

use super::protocol::{
    check_length, encode_frame, ErrorCode, PipeRequest, MAX_PIPE_REQUEST, MAX_RESPONSE,
};
use super::win::{current_user_sid, verify_peer, UserOnly};

const MAX_CONNECTIONS: usize = 8;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// 順番を待つ時間。混んでいるのは Notyra が起動している証拠なので、長めに待つ。
/// ブラウザーの再起動では、多くのタブが同時に問い合わせる
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);
const BUSY_INTERVAL: Duration = Duration::from_millis(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// 本体の処理の上限。開いているエディターとの同期（最大 15 秒 × 2）より長くする
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(40);

/// パイプの名前空間は PC 全体で共有されるため、ユーザーごとに名前を分ける
pub fn pipe_name() -> io::Result<String> {
    Ok(format!(
        r"\\.\pipe\net.y-shin.notyra.annotator.{}",
        current_user_sid()?
    ))
}

async fn read_frame(reader: &mut (impl AsyncRead + Unpin), max: usize) -> io::Result<Vec<u8>> {
    let mut length = [0u8; 4];
    reader.read_exact(&mut length).await?;
    let mut body = vec![0u8; check_length(length, max)?];
    reader.read_exact(&mut body).await?;
    Ok(body)
}

pub struct Listener {
    name: String,
    security: UserOnly,
    waiting: NamedPipeServer,
}

impl Listener {
    /// 同じ名前のパイプが既にあれば失敗する（別のアプリによる先取りを使わない）
    pub fn bind(name: &str) -> io::Result<Self> {
        let security = UserOnly::new()?;
        let waiting = create_instance(name, &security, true)?;
        Ok(Self { name: name.into(), security, waiting })
    }

    /// [`Listener::bind`] と同じ。直前に中止した受け付けが閉じ終わるまで少しだけ待つ。
    pub async fn bind_after_stop(name: &str) -> io::Result<Self> {
        let deadline = Instant::now() + CONNECT_TIMEOUT;
        loop {
            match Self::bind(name) {
                Err(_) if Instant::now() < deadline => sleep(Duration::from_millis(50)).await,
                result => return result,
            }
        }
    }

    /// 接続を待ち、`handler` の結果を返す。呼び出し側がタスクを中止するまで続ける。
    pub async fn serve<H, F>(mut self, handler: H) -> io::Result<()>
    where
        H: Fn(PipeRequest) -> F + Clone + Send + 'static,
        F: Future<Output = Vec<u8>> + Send + 'static,
    {
        let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        // 受け付けを中止すると、接続もまとめて閉じる。受け取った要求の処理は最後まで行う
        let mut tasks = JoinSet::new();
        loop {
            while tasks.try_join_next().is_some() {}
            let permit = connections
                .clone()
                .acquire_owned()
                .await
                .map_err(io::Error::other)?;
            let connected = self.waiting.connect().await.is_ok();
            // 待機中のパイプが途切れないよう、処理を始める前に次を用意する
            let next = create_instance(&self.name, &self.security, false)?;
            let pipe = std::mem::replace(&mut self.waiting, next);
            if !connected {
                continue;
            }
            let handler = handler.clone();
            tasks.spawn(async move {
                // 応答できなかった接続は閉じるだけでよい（中継側がエラーとして扱う）
                let _ = respond(pipe, handler).await;
                drop(permit);
            });
        }
    }
}

fn create_instance(name: &str, security: &UserOnly, first: bool) -> io::Result<NamedPipeServer> {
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

async fn respond<H, F>(mut pipe: NamedPipeServer, handler: H) -> io::Result<()>
where
    H: Fn(PipeRequest) -> F,
    F: Future<Output = Vec<u8>> + Send + 'static,
{
    if !verify_peer(pipe.as_raw_handle(), GetNamedPipeClientProcessId) {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    let body = timeout(REQUEST_TIMEOUT, read_frame(&mut pipe, MAX_PIPE_REQUEST)).await??;
    let request: PipeRequest = serde_json::from_slice(&body)?;
    // 途中で止めると、書き込みの終わりを待つエディターが保存できないままになる。
    // 接続が中止されても続くように、別のタスクで行う
    let response = tokio::spawn(handler(request)).await?;
    pipe.write_all(&encode_frame(&response, MAX_RESPONSE)?).await?;
    // 相手が読み終えて閉じるまで待つ。先に閉じると応答が失われることがある
    let _ = timeout(CONNECT_TIMEOUT, pipe.read_u8()).await;
    Ok(())
}

/// 起動中の Notyra に要求を1件送り、応答の本文を返す。
pub async fn exchange(name: &str, origin: &str, message: &Value) -> Result<Vec<u8>, ErrorCode> {
    let deadline = Instant::now() + BUSY_TIMEOUT;
    let mut pipe = loop {
        match ClientOptions::new().open(name) {
            Ok(pipe) => break pipe,
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                if Instant::now() >= deadline {
                    return Err(ErrorCode::Timeout);
                }
                sleep(BUSY_INTERVAL).await;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(ErrorCode::NotRunning),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                return Err(ErrorCode::UntrustedPeer)
            }
            Err(_) => return Err(ErrorCode::Internal),
        }
    };
    // メモを送る前に、相手が本物の Notyra かを確認する
    if !verify_peer(pipe.as_raw_handle(), GetNamedPipeServerProcessId) {
        return Err(ErrorCode::UntrustedPeer);
    }
    let request = PipeRequest { origin: origin.into(), message: message.clone() };
    let exchange = async {
        let body = serde_json::to_vec(&request)?;
        pipe.write_all(&encode_frame(&body, MAX_PIPE_REQUEST)?).await?;
        read_frame(&mut pipe, MAX_RESPONSE).await
    };
    match timeout(RESPONSE_TIMEOUT, exchange).await {
        Ok(Ok(response)) => Ok(response),
        Ok(Err(_)) => Err(ErrorCode::Internal),
        Err(_) => Err(ErrorCode::Timeout),
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::process::CommandExt;
    use std::sync::atomic::{AtomicU32, Ordering};

    use serde_json::json;

    use super::*;
    use crate::annotator::protocol::{self, allowed_origins, error_response, ok_response, parse};
    use crate::annotator::relay;

    fn test_name() -> String {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        format!(
            r"\\.\pipe\notyra-annotator-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )
    }

    async fn answer(request: PipeRequest) -> Vec<u8> {
        let response = match parse(&request.origin, &request.message) {
            Ok((id, _)) => ok_response(id, &json!({ "appVersion": "9.9.9", "ready": false })),
            Err(code) => error_response(&request.message, code),
        };
        serde_json::to_vec(&response).unwrap()
    }

    /// 標準入出力の形式からパイプを通り、本体の応答が戻るまでの往復
    #[tokio::test(flavor = "multi_thread")]
    async fn relays_messages_between_stdio_and_the_app() {
        let name = test_name();
        let server = tokio::spawn(Listener::bind(&name).unwrap().serve(answer));
        let output = tokio::task::spawn_blocking(move || {
            let mut input = Vec::new();
            for id in 1..=20 {
                let message = json!({ "v": 1, "id": id, "op": "status" });
                protocol::write_frame(&mut input, message.to_string().as_bytes(), 1024).unwrap();
            }
            let mut output = Vec::new();
            relay::run(&allowed_origins()[0], &name, &mut input.as_slice(), &mut output).unwrap();
            output
        })
        .await
        .unwrap();
        let mut reader = output.as_slice();
        for id in 1..=20 {
            let frame = protocol::read_frame(&mut reader, 1024).unwrap().unwrap();
            let response: Value = serde_json::from_slice(&frame).unwrap();
            assert_eq!(
                response,
                json!({ "v": 1, "id": id, "ok": true, "result": { "appVersion": "9.9.9", "ready": false } })
            );
        }
        assert!(protocol::read_frame(&mut reader, 1024).unwrap().is_none());
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn serves_more_clients_than_the_connection_limit() {
        let name = test_name();
        let server = tokio::spawn(Listener::bind(&name).unwrap().serve(answer));
        let clients: Vec<_> = (0..40)
            .map(|id| {
                let name = name.clone();
                tokio::spawn(async move {
                    let message = json!({ "v": 1, "id": id, "op": "status" });
                    let body = exchange(&name, &allowed_origins()[0], &message).await.unwrap();
                    let response: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(response["id"], id);
                })
            })
            .collect();
        for client in clients {
            client.await.unwrap();
        }
        server.abort();
    }

    #[tokio::test]
    async fn reports_that_notyra_is_not_running() {
        let message = json!({ "v": 1, "id": 1, "op": "status" });
        assert_eq!(
            exchange(&test_name(), &allowed_origins()[0], &message).await,
            Err(ErrorCode::NotRunning)
        );
    }

    #[tokio::test]
    async fn refuses_a_name_that_is_already_taken() {
        let name = test_name();
        let _first = Listener::bind(&name).unwrap();
        assert!(Listener::bind(&name).is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn can_restart_while_a_connection_is_still_open() {
        let name = test_name();
        let server = tokio::spawn(Listener::bind(&name).unwrap().serve(answer));
        let idle = ClientOptions::new().open(&name).unwrap();
        sleep(Duration::from_millis(50)).await;
        server.abort();
        let server = tokio::spawn(Listener::bind_after_stop(&name).await.unwrap().serve(answer));
        let message = json!({ "v": 1, "id": 1, "op": "status" });
        assert!(exchange(&name, &allowed_origins()[0], &message).await.is_ok());
        drop(idle);
        server.abort();
    }

    /// 書き込みの途中で連携を無効にしても、エディターとの同期を最後まで行う
    #[tokio::test(flavor = "multi_thread")]
    async fn finishes_accepted_requests_after_stopping() {
        let name = test_name();
        let (started, mut is_started) = tokio::sync::mpsc::unbounded_channel();
        let (finished, mut is_finished) = tokio::sync::mpsc::unbounded_channel();
        let release = Arc::new(tokio::sync::Notify::new());
        let handler = {
            let release = release.clone();
            move |request| {
                let (started, finished, release) = (started.clone(), finished.clone(), release.clone());
                async move {
                    started.send(()).unwrap();
                    release.notified().await;
                    finished.send(()).unwrap();
                    answer(request).await
                }
            }
        };
        let server = tokio::spawn(Listener::bind(&name).unwrap().serve(handler));
        let message = json!({ "v": 1, "id": 1, "op": "status" });
        let origin = allowed_origins().remove(0);
        let client = tokio::spawn({
            let (name, origin, message) = (name.clone(), origin.clone(), message.clone());
            async move { exchange(&name, &origin, &message).await }
        });
        is_started.recv().await.unwrap();
        server.abort();
        // 接続はすぐに閉じるので、処理の終わりを待たずに再開できる
        assert_eq!(client.await.unwrap(), Err(ErrorCode::Internal));
        let server = tokio::spawn(Listener::bind_after_stop(&name).await.unwrap().serve(answer));
        assert!(exchange(&name, &origin, &message).await.is_ok());

        release.notify_one();
        let done = timeout(Duration::from_secs(5), is_finished.recv()).await;
        assert_eq!(done.ok().flatten(), Some(()));
        server.abort();
    }

    /// 同じユーザーの別の実行ファイルからの接続には応答しない
    #[tokio::test(flavor = "multi_thread")]
    async fn ignores_other_executables() {
        let name = test_name();
        let server = tokio::spawn(Listener::bind(&name).unwrap().serve(answer));
        let short_name = name.trim_start_matches(r"\\.\pipe\").to_string();
        let script = format!(
            "$ErrorActionPreference='Stop';\
             $p=New-Object IO.Pipes.NamedPipeClientStream('.','{short_name}','InOut');\
             $p.Connect(3000);\
             $b=[Text.Encoding]::UTF8.GetBytes('{{}}');\
             try{{$p.Write([BitConverter]::GetBytes([int]$b.Length),0,4);$p.Write($b,0,$b.Length);\
             $n=$p.ReadByte()}}catch{{$n=-1}};\
             [Console]::Out.Write(\"read:$n\")"
        );
        let output = tokio::task::spawn_blocking(move || {
            std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
                .output()
                .unwrap()
        })
        .await
        .unwrap();
        // 接続はできるが、1バイトも返さずに閉じる
        assert_eq!(String::from_utf8_lossy(&output.stdout), "read:-1");
        server.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn drops_oversized_and_malformed_frames_without_stopping() {
        let name = test_name();
        let server = tokio::spawn(Listener::bind(&name).unwrap().serve(answer));
        for bytes in [&u32::MAX.to_le_bytes()[..], b"\x02\0\0\0xx", b"\x04\0\0\0null"] {
            let mut pipe = ClientOptions::new().open(&name).unwrap();
            pipe.write_all(bytes).await.unwrap();
            assert!(pipe.read_u8().await.is_err());
            sleep(Duration::from_millis(20)).await;
        }
        let message = json!({ "v": 1, "id": 1, "op": "status" });
        assert!(exchange(&name, &allowed_origins()[0], &message).await.is_ok());
        server.abort();
    }
}
