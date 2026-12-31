//! 中継モード。ブラウザーは Native Messaging の接続ごとに登録済みの実行ファイルを起動し、
//! 第1引数に呼び出し元の `chrome-extension://<ID>/` を渡す。その場合はウィンドウを開かず、
//! 標準入出力と起動中の Notyra をつなぐだけのプロセスとして動く。

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::Path;

use serde_json::Value;

use super::{pipe, protocol};

const ORIGIN_SCHEME: &str = "chrome-extension://";

fn origin_from_args(args: impl IntoIterator<Item = OsString>) -> Option<String> {
    let origin = args.into_iter().nth(1)?.to_string_lossy().into_owned();
    origin.starts_with(ORIGIN_SCHEME).then_some(origin)
}

/// 中継モードで起動された場合に処理を行い、終了コードを返す。通常の起動では `None`。
pub fn run_if_requested() -> Option<i32> {
    let origin = origin_from_args(std::env::args_os())?;
    Some(if run_stdio(&origin).is_ok() { 0 } else { 1 })
}

fn run_stdio(origin: &str) -> io::Result<()> {
    run(origin, &pipe::endpoint()?, &mut io::stdin().lock(), &mut io::stdout().lock())
}

/// 要求を1件ずつ中継する。本体には要求のたびに接続するので、
/// Notyra が後から起動・再起動しても、そのまま使い続けられる。
pub fn run(
    origin: &str,
    endpoint: &Path,
    input: &mut impl Read,
    output: &mut impl Write,
) -> io::Result<()> {
    if !protocol::is_allowed_origin(origin) {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    while let Some(body) = protocol::read_frame(input, protocol::MAX_REQUEST)? {
        let message: Value = serde_json::from_slice(&body)?;
        let response = match runtime.block_on(pipe::exchange(endpoint, origin, &message)) {
            Ok(response) => response,
            Err(code) => serde_json::to_vec(&protocol::error_response(&message, code))?,
        };
        protocol::write_frame(output, &response, protocol::MAX_RESPONSE)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn detects_only_a_leading_extension_origin() {
        assert_eq!(
            origin_from_args(args(&["notyra", "chrome-extension://abc/", "--parent-window=0"])),
            Some("chrome-extension://abc/".into())
        );
        assert_eq!(origin_from_args(args(&["notyra"])), None);
        assert_eq!(
            origin_from_args(args(&["notyra", "notyra://plugins/install?repo=o/r&id=p"])),
            None
        );
        assert_eq!(
            origin_from_args(args(&["notyra", "x", "chrome-extension://abc/"])),
            None
        );
    }
}
