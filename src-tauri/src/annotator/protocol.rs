//! 拡張機能とのメッセージ。拡張機能からの入力は信頼せず、未知の項目は拒否する。

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::format::{is_fingerprint, page_url, Color, Selector, Source};

pub const VERSION: u32 = 1;
/// 拡張機能からの1メッセージの上限
pub const MAX_REQUEST: usize = 256 * 1024;
/// ブラウザーが受け付ける1メッセージの上限（Native Messaging の仕様）
pub const MAX_RESPONSE: usize = 1024 * 1024;
/// パイプ上の1フレームの上限（要求に送信元を加えたもの）
pub const MAX_PIPE_REQUEST: usize = MAX_REQUEST + 1024;

/// 接続を許可する拡張機能
pub const ALLOWED_EXTENSION_IDS: &[&str] = &[
    // Chrome ウェブストア版。手動インストール版も、拡張機能の `manifest.json` の `key` で同じ ID
    "giefmemidngfoliglekdfaimacebdjii",
    // Edge アドオン版
    "bcmdeeflhonooodhlcamfldinokahhej",
];

pub fn allowed_origins() -> Vec<String> {
    ALLOWED_EXTENSION_IDS
        .iter()
        .map(|id| format!("chrome-extension://{id}/"))
        .collect()
}

pub fn is_allowed_origin(origin: &str) -> bool {
    allowed_origins().iter().any(|allowed| allowed == origin)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    /// Notyra が起動していないか、ブラウザー連携が無効
    NotRunning,
    /// 接続先または接続元が、この Notyra ではない
    UntrustedPeer,
    Forbidden,
    Timeout,
    InvalidRequest,
    UnsupportedVersion,
    UnknownOperation,
    /// 保存先のフォルダーが未設定か、見つからない
    NoFolder,
    NotFound,
    /// メモが Notyra で編集されている
    Conflict,
    SaveFailed,
    Internal,
}

/// 中継から本体へ渡すフレーム
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipeRequest {
    pub origin: String,
    pub message: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    v: u32,
    id: u32,
    op: String,
    #[serde(default)]
    params: Option<Value>,
}

/// 1件のメモの上限（文字数）。拡張機能と同じ（`contract.json`）
pub const MAX_NOTE: usize = 20_000;
/// 保存済みのメモの上限。取り込むときの無害化で、元の上限より長くなることがある。
/// 元の上限以下のメモは、ただの文字にすれば必ず収まる（`format::plain_note`）
pub const MAX_STORED_NOTE: usize = MAX_NOTE * 2;
pub const MAX_QUOTE: usize = 8_000;
const MAX_CONTEXT: usize = 64;
pub const MAX_TITLE: usize = 1_000;
const MAX_URL: usize = 8_192;

/// 検証済みの要求。URL は正規化してある。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Status,
    List(Page),
    Create(Creation),
    Update(Change),
    Delete(Target),
}

/// PC 内の PDF には `url` がなく、Web ページには `pdf` がない
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSource {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    pdf: Option<String>,
}

impl TryFrom<RawSource> for Source {
    type Error = &'static str;

    fn try_from(RawSource { url, pdf }: RawSource) -> Result<Self, Self::Error> {
        let url = url
            .map(|url| (url.len() <= MAX_URL).then(|| page_url(&url)).flatten().ok_or("url"))
            .transpose()?;
        if !pdf.as_deref().is_none_or(is_fingerprint) || (url.is_none() && pdf.is_none()) {
            return Err("pdf");
        }
        Ok(Self { url, pdf })
    }
}

impl<'de> Deserialize<'de> for Source {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        RawSource::deserialize(deserializer)?.try_into().map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub source: Source,
    #[serde(default)]
    pub offset: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Creation {
    pub id: String,
    pub source: Source,
    pub title: String,
    pub selector: Selector,
    pub color: Color,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Change {
    pub source: Source,
    pub id: String,
    /// 編集を始めたときの内容。Notyra 側で変わっていれば書き換えない
    pub base_note: String,
    pub note: String,
    pub color: Color,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub source: Source,
    pub id: String,
}

/// 小文字の UUID だけを受け付ける
pub fn is_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => matches!(byte, b'0'..=b'9' | b'a'..=b'f'),
        })
}

pub fn within(text: &str, max: usize) -> bool {
    // UTF-8 のバイト数が上限以下なら、文字数を数えなくてよい
    text.len() <= max || text.chars().count() <= max
}

/// ID と位置が正しいか。受け取ったファイルのメモも、同じ条件で確認する
pub fn is_valid_target(source: &Source, id: &str, selector: &Selector) -> bool {
    is_id(id)
        && !selector.quote.trim().is_empty()
        && within(&selector.quote, MAX_QUOTE)
        && within(&selector.prefix, MAX_CONTEXT)
        && within(&selector.suffix, MAX_CONTEXT)
        && selector.start < selector.end
        // ページ番号は PDF だけにある
        && source.pdf.is_some() == selector.page.is_some()
        && selector.page != Some(0)
}

fn parse_operation(op: &str, params: Option<&Value>) -> Result<Request, ErrorCode> {
    fn read<T: serde::de::DeserializeOwned>(params: Option<&Value>) -> Result<T, ErrorCode> {
        params
            .and_then(|params| T::deserialize(params).ok())
            .ok_or(ErrorCode::InvalidRequest)
    }
    let valid = |condition: bool| condition.then_some(()).ok_or(ErrorCode::InvalidRequest);
    match op {
        "status" => valid(params.is_none()).map(|()| Request::Status),
        "list" => read(params).map(Request::List),
        "create" => {
            let creation: Creation = read(params)?;
            let Creation { id, source, selector, note, .. } = &creation;
            valid(
                within(&creation.title, MAX_TITLE)
                    && within(note, MAX_NOTE)
                    && is_valid_target(source, id, selector),
            )?;
            Ok(Request::Create(creation))
        }
        "update" => {
            let change: Change = read(params)?;
            // 取り込んで長くなったメモも、それ以上長くしなければ変更できる
            let stored = change.base_note.chars().count().min(MAX_STORED_NOTE);
            valid(is_id(&change.id) && within(&change.note, MAX_NOTE.max(stored)))?;
            Ok(Request::Update(change))
        }
        "delete" => {
            let target: Target = read(params)?;
            valid(is_id(&target.id))?;
            Ok(Request::Delete(target))
        }
        _ => Err(ErrorCode::UnknownOperation),
    }
}

/// 応答に付ける要求の番号。読み取れない要求では `null` になる。
fn request_id(message: &Value) -> Option<u32> {
    message.get("id")?.as_u64()?.try_into().ok()
}

pub fn error_response(message: &Value, code: ErrorCode) -> Value {
    json!({ "v": VERSION, "id": request_id(message), "ok": false, "error": code })
}

pub fn ok_response(id: u32, result: &Value) -> Value {
    json!({ "v": VERSION, "id": id, "ok": true, "result": result })
}

/// 送信元と形式を確認し、要求の番号と内容を返す。
pub fn parse(origin: &str, message: &Value) -> Result<(u32, Request), ErrorCode> {
    if !is_allowed_origin(origin) {
        return Err(ErrorCode::Forbidden);
    }
    // 将来のバージョンで項目が増えても、版の違いとして伝えられるように先に調べる
    if let Some(version) = message.get("v").and_then(Value::as_u64) {
        if version != u64::from(VERSION) {
            return Err(ErrorCode::UnsupportedVersion);
        }
    }
    let envelope = Envelope::deserialize(message).map_err(|_| ErrorCode::InvalidRequest)?;
    debug_assert_eq!(envelope.v, VERSION);
    let request = parse_operation(&envelope.op, envelope.params.as_ref())?;
    Ok((envelope.id, request))
}

// ---------------------------------------------------------------------------
// フレーム（4 バイトのリトルエンディアンの長さ + 本文）
// ---------------------------------------------------------------------------

pub fn check_length(length: [u8; 4], max: usize) -> io::Result<usize> {
    let length = u32::from_le_bytes(length) as usize;
    if length == 0 || length > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message length is out of range",
        ));
    }
    Ok(length)
}

/// 1フレームを読む。相手が接続を閉じていれば `None`。
pub fn read_frame(reader: &mut impl Read, max: usize) -> io::Result<Option<Vec<u8>>> {
    let mut length = [0u8; 4];
    // 区切りの位置で閉じられた場合だけを正常な終了として扱う
    if reader.read(&mut length[..1])? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut length[1..])?;
    let mut body = vec![0u8; check_length(length, max)?];
    reader.read_exact(&mut body)?;
    Ok(Some(body))
}

pub fn encode_frame(body: &[u8], max: usize) -> io::Result<Vec<u8>> {
    let length = u32::try_from(body.len())
        .ok()
        .filter(|_| !body.is_empty() && body.len() <= max)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "message is too large"))?;
    let mut frame = Vec::with_capacity(body.len() + 4);
    frame.extend_from_slice(&length.to_le_bytes());
    frame.extend_from_slice(body);
    Ok(frame)
}

pub fn write_frame(writer: &mut impl Write, body: &[u8], max: usize) -> io::Result<()> {
    writer.write_all(&encode_frame(body, max)?)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin() -> String {
        allowed_origins().remove(0)
    }

    fn code(message: &Value) -> ErrorCode {
        parse(&origin(), message).unwrap_err()
    }

    #[test]
    fn rejects_other_extensions_and_lookalike_origins() {
        let message = json!({ "v": 1, "id": 1, "op": "status" });
        assert_eq!(parse(&origin(), &message), Ok((1, Request::Status)));
        let id = ALLOWED_EXTENSION_IDS[0];
        for origin in [
            "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/".to_string(),
            format!("chrome-extension://{id}"),
            format!("chrome-extension://{id}/x"),
            format!("https://{id}/"),
            String::new(),
        ] {
            assert_eq!(parse(&origin, &message), Err(ErrorCode::Forbidden), "accepted {origin}");
        }
    }

    #[test]
    fn rejects_malformed_requests() {
        for (message, expected) in [
            (json!({ "v": 2, "id": 1, "op": "status", "new": 1 }), ErrorCode::UnsupportedVersion),
            (json!({ "v": 1, "id": 1, "op": "status", "path": "C:/x" }), ErrorCode::InvalidRequest),
            (json!({ "v": 1, "id": 1, "op": "status", "params": {} }), ErrorCode::InvalidRequest),
            (json!({ "v": 1, "op": "status" }), ErrorCode::InvalidRequest),
            (json!({ "id": 1, "op": "status" }), ErrorCode::InvalidRequest),
            (json!({ "v": 1, "id": -1, "op": "status" }), ErrorCode::InvalidRequest),
            (json!({ "v": 1, "id": 1, "op": "list" }), ErrorCode::InvalidRequest),
            (json!({ "v": 1, "id": 1, "op": "readFile" }), ErrorCode::UnknownOperation),
            (json!([1, 2]), ErrorCode::InvalidRequest),
            (json!("x"), ErrorCode::InvalidRequest),
        ] {
            assert_eq!(code(&message), expected, "{message}");
        }
    }

    #[test]
    fn validates_every_field_of_a_new_note() {
        let valid = json!({
            "id": "123e4567-e89b-42d3-a456-426614174000",
            "source": { "url": "https://example.com/#x" },
            "title": "t",
            "selector": { "quote": "q", "prefix": "", "suffix": "", "start": 0, "end": 1 },
            "color": "blue",
            "note": "",
        });
        let message = |params: &Value| json!({ "v": 1, "id": 1, "op": "create", "params": params });
        let (_, Request::Create(creation)) = parse(&origin(), &message(&valid)).unwrap() else {
            panic!("not a creation");
        };
        assert_eq!(creation.source, Source { url: Some("https://example.com/".into()), pdf: None });

        for (pointer, value) in [
            ("/id", json!("../../x")),
            ("/color", json!("url(x)")),
            ("/id", json!("123E4567-E89B-42D3-A456-426614174000")),
            ("/source/url", json!("file:///C:/a.html")),
            ("/source/url", json!("javascript:alert(1)")),
            ("/source/url", json!(format!("https://example.com/{}", "a".repeat(MAX_URL)))),
            ("/source", json!({})),
            ("/source", json!({ "url": "https://example.com/", "pdf": "x" })),
            ("/source", json!({ "url": "https://example.com/", "path": "C:/a.pdf" })),
            ("/source", json!({ "url": "file:///C:/a.pdf", "pdf": "0".repeat(32) })),
            // ページ番号のない PDF のメモ
            ("/source", json!({ "url": "https://example.com/", "pdf": "0".repeat(32) })),
            ("/title", json!("a".repeat(MAX_TITLE + 1))),
            ("/note", json!("あ".repeat(MAX_NOTE + 1))),
            ("/selector/quote", json!(" \n")),
            ("/selector/quote", json!("a".repeat(MAX_QUOTE + 1))),
            ("/selector/prefix", json!("a".repeat(MAX_CONTEXT + 1))),
            ("/selector/end", json!(0)),
            ("/selector/start", json!(-1)),
            ("/selector", json!({ "quote": "q" })),
        ] {
            let mut params = valid.clone();
            *params.pointer_mut(pointer).unwrap() = value;
            assert_eq!(code(&message(&params)), ErrorCode::InvalidRequest, "{pointer}");
        }
        let mut pdf = valid.clone();
        pdf["source"] = json!({ "pdf": "0".repeat(32) });
        for (page, accepted) in [(json!(1), true), (json!(0), false), (json!(null), false)] {
            pdf["selector"]["page"] = page;
            assert_eq!(parse(&origin(), &message(&pdf)).is_ok(), accepted, "{pdf}");
        }
        let mut extra = valid.clone();
        extra["folder"] = json!("C:/");
        assert_eq!(code(&message(&extra)), ErrorCode::InvalidRequest);
    }

    /// 取り込んで上限を超えたメモは、それ以上長くしない変更だけを受け付ける
    #[test]
    fn long_notes_can_be_changed_but_not_extended() {
        for (base, note, accepted) in [
            (0, MAX_NOTE, true),
            (0, MAX_NOTE + 1, false),
            (MAX_NOTE + 9, MAX_NOTE + 9, true),
            (MAX_NOTE + 9, MAX_NOTE + 10, false),
            (MAX_STORED_NOTE + 1, MAX_STORED_NOTE + 1, false),
        ] {
            let message = json!({ "v": 1, "id": 1, "op": "update", "params": {
                "source": { "url": "https://example.com/" },
                "id": "123e4567-e89b-42d3-a456-426614174000",
                "baseNote": "a".repeat(base), "note": "あ".repeat(note), "color": "blue",
            }});
            assert_eq!(parse(&origin(), &message).is_ok(), accepted, "{base} {note}");
        }
    }

    #[test]
    fn frames_round_trip_and_enforce_limits() {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, b"{}", 8).unwrap();
        write_frame(&mut bytes, b"[1]", 8).unwrap();
        let mut reader = bytes.as_slice();
        assert_eq!(read_frame(&mut reader, 8).unwrap().unwrap(), b"{}");
        assert_eq!(read_frame(&mut reader, 8).unwrap().unwrap(), b"[1]");
        assert!(read_frame(&mut reader, 8).unwrap().is_none());

        assert!(write_frame(&mut Vec::new(), &[b'x'; 9], 8).is_err());
        assert!(write_frame(&mut Vec::new(), b"", 8).is_err());
        // 長さだけ大きいフレームは、本文の領域を確保する前に拒否する
        assert!(read_frame(&mut u32::MAX.to_le_bytes().as_slice(), 8).is_err());
        assert!(read_frame(&mut 0u32.to_le_bytes().as_slice(), 8).is_err());
        // 途中で切れたフレームは正常な終了ではない
        assert!(read_frame(&mut [1u8, 0].as_slice(), 8).is_err());
        assert!(read_frame(&mut [2u8, 0, 0, 0, b'x'].as_slice(), 8).is_err());
    }
}
