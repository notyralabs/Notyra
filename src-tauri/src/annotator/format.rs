//! メモの保存形式（Markdown）の読み書き。
//!
//! 1ページにつき1ファイル。メモは次のブロックで表し、ブロックの外は変更しない。
//!
//! ```text
//! <!-- notyra-annotation:begin {JSON} -->
//! > 引用文 [↗](元の場所へのリンク)
//!
//! メモ
//!
//! <!-- notyra-annotation:end -->
//! ```
//!
//! PDF では、リンクの前にページ番号を付ける（`[p. 3 ↗]`）。PC 内の PDF にはリンクがない。
//!
//! 位置を復元するための正確な引用文は JSON にあり、`>` の行は表示用。
//! ページから届いた文字列（題名・引用文）は、必ずエスケープしてから書き込む。

use std::ops::Range;

use serde::{Deserialize, Serialize};
use url::Url;

const BEGIN: &str = "<!-- notyra-annotation:begin ";
const END: &str = "<!-- notyra-annotation:end -->";
const CLOSE: &str = " -->";
const FORMAT_VERSION: u32 = 1;

/// メモを付ける対象。どちらか一方は必ずある。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// 正規化した URL。PC 内の PDF にはない
    pub url: Option<String>,
    /// PDF の識別子（`is_fingerprint`）。Web ページにはない
    pub pdf: Option<String>,
}

impl Source {
    /// `other` と同じページか。場所を移した PDF は識別子で、更新された PDF は URL で判定する。
    pub fn matches(&self, other: &Source) -> bool {
        (self.url.is_some() && self.url == other.url) || (self.pdf.is_some() && self.pdf == other.pdf)
    }
}

/// PDF.js が返す 16 バイトの識別子（小文字の 16 進数）
pub fn is_fingerprint(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// ページ内の位置。文字数は JavaScript と同じ UTF-16 単位で数える。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selector {
    pub quote: String,
    pub prefix: String,
    pub suffix: String,
    pub start: u32,
    pub end: u32,
    /// PDF のページ番号（1 から）。`start` と `end` はこのページの中で数える
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
}

/// ハイライトの色。拡張機能と同じ（`contract.json`）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Color {
    #[default]
    Yellow,
    Green,
    Blue,
    Pink,
    Purple,
}

/// 色の記録がないメモや、知らない色のメモも読めるようにする
fn color_or_default<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Color, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(Color::deserialize(value).unwrap_or_default())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Annotation {
    pub id: String,
    pub color: Color,
    pub created_at: String,
    pub updated_at: String,
    pub selector: Selector,
    pub note: String,
}

/// ブロックの先頭のコメントに入れる JSON
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Header {
    v: u32,
    id: String,
    created_at: String,
    updated_at: String,
    #[serde(default, deserialize_with = "color_or_default")]
    color: Color,
    quote: String,
    prefix: String,
    suffix: String,
    start: u32,
    end: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    page: Option<u32>,
}

// ---------------------------------------------------------------------------
// ページの URL
// ---------------------------------------------------------------------------

fn is_tracking_parameter(pair: &str) -> bool {
    let name = pair.split('=').next().unwrap_or_default().to_ascii_lowercase();
    name.starts_with("utm_") || matches!(name.as_str(), "fbclid" | "gclid")
}

/// 同じページを同じ文字列にする。http / https 以外は `None`。
/// フラグメント、認証情報、既知の追跡用パラメーターを取り除く。
pub fn page_url(input: &str) -> Option<String> {
    let mut url = Url::parse(input).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }
    url.set_fragment(None);
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    if let Some(query) = url.query() {
        let kept: Vec<&str> = query.split('&').filter(|p| !is_tracking_parameter(p)).collect();
        let kept = kept.join("&");
        url.set_query((!kept.is_empty()).then_some(&kept));
    }
    Some(url.into())
}

/// 引用文の場所を開くリンク（Text Fragment）。拡張機能がないブラウザーでも移動できる。
/// 長い引用文と改行を含む引用文は一致しにくいため、ページへのリンクだけにする。
fn passage_url(page: &str, quote: &str) -> String {
    const MAX_FRAGMENT_CHARS: usize = 200;
    if quote.chars().count() > MAX_FRAGMENT_CHARS || quote.contains(['\n', '\r']) {
        return page.into();
    }
    // `-` と `,` は Text Fragment の区切り文字なので、常に符号化する
    let text: String = quote
        .bytes()
        .map(|byte| match byte {
            b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => char::from(byte).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect();
    format!("{page}#:~:text={text}")
}

// ---------------------------------------------------------------------------
// 書き込み
// ---------------------------------------------------------------------------

/// ページから届いた文字列を1行のただの文字として表示されるようにする。
fn escape_text(text: &str) -> String {
    let line = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut escaped = String::with_capacity(line.len() + 8);
    let leading_digits = line.bytes().take_while(u8::is_ascii_digit).count();
    for (index, c) in line.char_indices() {
        let special = matches!(
            c,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '&' | '~' | '|' | '$' | '@'
        ) || (index == 0 && matches!(c, '#' | '-' | '+' | '='))
            // 行頭の `1.` と `1)` は番号付きリストになる
            || (index > 0 && index == leading_digits && matches!(c, '.' | ')'))
            // URL とみなされて自動でリンクになるのを防ぐ
            || (c == ':' && line[index..].starts_with("://"))
            || (c == '.' && line[..index].to_ascii_lowercase().ends_with("www"));
        if special {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// 利用者の Markdown はそのまま残し、ブロックの区切りを壊すものだけを直す。
pub fn clean_note(note: &str) -> String {
    let note = note.replace("\r\n", "\n").replace('\r', "\n");
    let mut note = note
        .trim_matches('\n')
        .trim_end()
        .replace("<!-- notyra-annotation:", "&lt;!-- notyra-annotation:");
    // 閉じていないコードブロックは、後に続くメモまで巻き込むので閉じる
    if let Some(fence) = open_fence(&note) {
        note.push('\n');
        note.push_str(&fence);
    }
    note
}

/// ただの文字として表示されるメモにする
pub fn plain_note(note: &str) -> String {
    let note = note.replace("\r\n", "\n").replace('\r', "\n");
    note.trim().split('\n').map(escape_text).collect::<Vec<_>>().join("\n")
}

/// リストの項目の先頭（`- ` や `1. `）の長さ。リストでなければ 0
fn list_marker(line: &str) -> usize {
    let content = line.trim_start_matches(' ');
    let digits = content.bytes().take_while(u8::is_ascii_digit).count();
    let mark = content[digits..].chars().next();
    let is_marker = match digits {
        0 => matches!(mark, Some('-' | '*' | '+')),
        _ => matches!(mark, Some('.' | ')')),
    };
    if !is_marker {
        return 0;
    }
    let rest = &content[digits + 1..];
    let text = rest.trim_start_matches(' ');
    if text.len() == rest.len() { 0 } else { line.len() - text.len() }
}

/// 閉じていないコードブロックがあれば、閉じるための行を返す
pub fn open_fence(text: &str) -> Option<String> {
    let mut open: Option<(char, usize)> = None;
    // リストの項目の先頭で始まったコードブロックの字下げ。項目が終われば、自動で閉じる
    let mut item = 0;
    for line in text.lines() {
        let indent = line.len() - line.trim_start_matches(' ').len();
        if item > 0 && indent < item && !line.trim().is_empty() {
            (open, item) = (None, 0);
        }
        let marker = if open.is_none() { list_marker(line) } else { 0 };
        let trimmed = line[marker..].trim_start_matches(' ');
        if marker == 0 && item == 0 && indent > 3 {
            continue;
        }
        let Some(mark) = trimmed.chars().next().filter(|c| matches!(c, '`' | '~')) else {
            continue;
        };
        let length = trimmed.chars().take_while(|&c| c == mark).count();
        let rest = &trimmed[length..];
        match open {
            None if length >= 3 && !(mark == '`' && rest.contains('`')) => {
                (open, item) = (Some((mark, length)), marker);
            }
            Some((m, l)) if m == mark && length >= l && rest.trim().is_empty() => {
                (open, item) = (None, 0);
            }
            _ => {}
        }
    }
    open.filter(|_| item == 0).map(|(mark, length)| mark.to_string().repeat(length))
}

/// 引用文の後に付ける、元の場所の案内
fn place(source: &Source, selector: &Selector) -> String {
    match (&source.url, selector.page) {
        (Some(url), Some(page)) => format!(" [p. {page} ↗](<{url}#page={page}>)"),
        (Some(url), None) => format!(" [↗](<{}>)", passage_url(url, &selector.quote)),
        (None, Some(page)) => format!(" (p. {page})"),
        (None, None) => String::new(),
    }
}

fn render(annotation: &Annotation, source: &Source) -> String {
    let Selector { quote, prefix, suffix, start, end, page } = annotation.selector.clone();
    let header = Header {
        v: FORMAT_VERSION,
        id: annotation.id.clone(),
        created_at: annotation.created_at.clone(),
        updated_at: annotation.updated_at.clone(),
        color: annotation.color,
        quote,
        prefix,
        suffix,
        start,
        end,
        page,
    };
    // `>` を含まなければ、コメントを途中で閉じられない
    let header = serde_json::to_string(&header)
        .expect("header serialization cannot fail")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    let quote = escape_text(&annotation.selector.quote);
    let place = place(source, &annotation.selector);
    let note = clean_note(&annotation.note);
    let note = if note.is_empty() { String::new() } else { format!("{note}\n\n") };
    format!("{BEGIN}{header}{CLOSE}\n> {quote}{place}\n\n{note}{END}\n")
}

/// 新しいページのファイルの内容
pub fn new_page(title: &str, source: &Source, annotation: &Annotation) -> String {
    let title = page_title(title, source);
    let now = &annotation.created_at;
    // JSON の文字列は YAML の二重引用符付き文字列として有効
    let quoted = |text: &str| serde_json::Value::from(text).to_string();
    // PC 内の PDF は、ファイル名だけを記録する
    let target = source.url.as_deref().unwrap_or(&title);
    let kind = match &source.pdf {
        Some(pdf) => format!("\"pdf\"\nannotationFingerprint: {}", quoted(pdf)),
        None => "\"web\"".into(),
    };
    let link = source.url.as_ref().map(|url| format!("<{url}>\n\n")).unwrap_or_default();
    format!(
        "---\ntitle: {}\ncreatedAt: {}\nupdatedAt: {}\ntags: []\nannotationTarget: {}\nannotationType: {kind}\n---\n# {}\n\n{link}{}",
        quoted(&title),
        quoted(now),
        quoted(now),
        quoted(target),
        escape_text(&title),
        render(annotation, source),
    )
}

/// 空の題名はホスト名で補い、空白と制御文字を整える。
/// PC 内の PDF では、フォルダーの名前（利用者の名前を含むことが多い）を残さない。
pub fn page_title(title: &str, source: &Source) -> String {
    let title = match source.url {
        Some(_) => title,
        None => title.rsplit(['/', '\\']).next().unwrap_or_default(),
    };
    let title = title
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if !title.is_empty() {
        return title;
    }
    source
        .url
        .as_deref()
        .and_then(|url| Url::parse(url).ok()?.host_str().map(str::to_string))
        .unwrap_or_else(|| "PDF".into())
}

/// Front Matter の `updatedAt` だけを書き換える。項目がなければ何もしない。
pub fn touch(raw: &str, now: &str) -> String {
    let mut in_front_matter = false;
    let mut done = false;
    raw.split_inclusive('\n')
        .enumerate()
        .map(|(index, line)| {
            let content = line.trim_end_matches(['\r', '\n']);
            if index == 0 {
                in_front_matter = content == "---";
            } else if in_front_matter && content == "---" {
                in_front_matter = false;
            } else if in_front_matter && !done && content.starts_with("updatedAt:") {
                done = true;
                return format!("updatedAt: \"{now}\"{}", &line[content.len()..]);
            }
            line.to_string()
        })
        .collect()
}

pub fn append(raw: &str, source: &Source, annotation: &Annotation) -> String {
    let mut text = touch(raw, &annotation.updated_at);
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if !text.is_empty() && !text.ends_with("\n\n") {
        text.push('\n');
    }
    text.push_str(&render(annotation, source));
    text
}

/// メモを書き換える。該当する ID がなければ `None`。
pub fn replace(raw: &str, source: &Source, annotation: &Annotation) -> Option<String> {
    let (_, span) = parse(raw).into_iter().find(|(a, _)| a.id == annotation.id)?;
    let text = format!("{}{}{}", &raw[..span.start], render(annotation, source), &raw[span.end..]);
    Some(touch(&text, &annotation.updated_at))
}

pub fn remove(raw: &str, id: &str, now: &str) -> Option<String> {
    let (_, span) = parse(raw).into_iter().find(|(a, _)| a.id == id)?;
    let before = &raw[..span.start];
    let mut after = &raw[span.end..];
    // 前後の空行が重ならないようにする
    if before.ends_with("\n\n") {
        after = after.strip_prefix("\r\n").or(after.strip_prefix('\n')).unwrap_or(after);
    }
    Some(touch(&format!("{before}{after}"), now))
}

// ---------------------------------------------------------------------------
// 読み込み
// ---------------------------------------------------------------------------

/// ファイル内のメモと、その範囲を返す。
/// 壊れたブロックや、新しい形式のブロックは読み飛ばす（書き換えの対象にもしない）。
pub fn parse(raw: &str) -> Vec<(Annotation, Range<usize>)> {
    let mut found = Vec::new();
    let mut open: Option<(Header, usize, usize)> = None;
    let mut offset = 0;
    for line in raw.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let content = line.trim_end();
        if let Some(rest) = content.strip_prefix(BEGIN) {
            // 閉じる前に次が始まったブロックは捨てる
            open = rest
                .strip_suffix(CLOSE)
                .and_then(|json| serde_json::from_str::<Header>(json).ok())
                .filter(|header| header.v == FORMAT_VERSION)
                .map(|header| (header, start, offset));
        } else if content == END {
            if let Some((header, begin, body)) = open.take() {
                found.push((annotation(header, &raw[body..start]), begin..offset));
            }
        }
    }
    found
}

/// 読めないものも含めた、ブロックの数
pub fn count_blocks(raw: &str) -> usize {
    raw.lines().filter(|line| line.starts_with(BEGIN)).count()
}

fn annotation(header: Header, body: &str) -> Annotation {
    let note = body
        .lines()
        .skip_while(|line| line.starts_with('>'))
        .collect::<Vec<_>>()
        .join("\n");
    Annotation {
        id: header.id,
        created_at: header.created_at,
        updated_at: header.updated_at,
        color: header.color,
        selector: Selector {
            quote: header.quote,
            prefix: header.prefix,
            suffix: header.suffix,
            start: header.start,
            end: header.end,
            page: header.page,
        },
        note: note.trim_matches('\n').trim_end().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const PAGE: &str = "https://example.com/a?b=1";
    const FINGERPRINT: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn closes_only_code_blocks_that_stay_open() {
        for (note, closing) in [
            ("```js\na", Some("```")),
            ("~~~~\na\n~~~", Some("~~~~")),
            ("```\na\n```", None),
            ("- ```js\n  a\n  ```", None),
            ("1.  ```js\n    a\n    ```\n2. b", None),
            // 項目が終わると、コードブロックも終わる
            ("- ```js\n  a", None),
            ("- ```js\n  a\n\nb\n```", Some("```")),
            ("-```", None),
            ("**a** ```b```", None),
        ] {
            assert_eq!(open_fence(note).as_deref(), closing, "{note}");
        }
    }

    #[test]
    fn plain_note_has_no_markup() {
        assert_eq!(
            plain_note("```\r\n<b> ![a](b)\n    1. x\n- y"),
            "\\`\\`\\`\n\\<b\\> !\\[a\\](b)\n1\\. x\n\\- y"
        );
    }

    fn web() -> Source {
        Source { url: Some(PAGE.into()), pdf: None }
    }

    fn pdf(url: Option<&str>) -> Source {
        Source { url: url.map(Into::into), pdf: Some(FINGERPRINT.into()) }
    }

    fn sample(id: &str, quote: &str, note: &str) -> Annotation {
        Annotation {
            id: id.into(),
            created_at: "2026-12-28T00:00:00.000Z".into(),
            updated_at: "2026-12-28T00:00:00.000Z".into(),
            color: Color::Green,
            selector: Selector {
                quote: quote.into(),
                prefix: "前 ".into(),
                suffix: " --> 後".into(),
                start: 3,
                end: 9,
                page: None,
            },
            note: note.into(),
        }
    }

    fn annotations(raw: &str) -> Vec<Annotation> {
        parse(raw).into_iter().map(|(a, _)| a).collect()
    }

    #[test]
    fn normalizes_page_urls() {
        for (input, expected) in [
            ("https://Example.com:443/a#x", Some("https://example.com/a")),
            ("https://u:p@example.com/", Some("https://example.com/")),
            (
                "https://example.com/?utm_source=x&id=%E3%81%82&fbclid=1&UTM_Medium=y",
                Some("https://example.com/?id=%E3%81%82"),
            ),
            ("https://example.com/?gclid=1", Some("https://example.com/")),
            ("http://localhost:3000/x?q=a+b", Some("http://localhost:3000/x?q=a+b")),
            ("file:///C:/Users/name/a.html", None),
            ("javascript:alert(1)", None),
            ("chrome://settings", None),
            ("not a url", None),
        ] {
            assert_eq!(page_url(input).as_deref(), expected, "{input}");
        }
    }

    #[test]
    fn writes_the_documented_format() {
        let text = new_page("A: \"B\" #1", &web(), &sample("id-1", "引用文", "ここに **メモ**"));
        assert_eq!(
            text,
            concat!(
                "---\ntitle: \"A: \\\"B\\\" #1\"\ncreatedAt: \"2026-12-28T00:00:00.000Z\"\n",
                "updatedAt: \"2026-12-28T00:00:00.000Z\"\ntags: []\n",
                "annotationTarget: \"https://example.com/a?b=1\"\nannotationType: \"web\"\n---\n",
                "# A: \"B\" #1\n\n<https://example.com/a?b=1>\n\n",
                "<!-- notyra-annotation:begin {\"v\":1,\"id\":\"id-1\",",
                "\"createdAt\":\"2026-12-28T00:00:00.000Z\",\"updatedAt\":\"2026-12-28T00:00:00.000Z\",\"color\":\"green\",",
                "\"quote\":\"引用文\",\"prefix\":\"前 \",\"suffix\":\" --\\u003e 後\",\"start\":3,\"end\":9} -->\n",
                "> 引用文 [↗](<https://example.com/a?b=1#:~:text=%E5%BC%95%E7%94%A8%E6%96%87>)\n\n",
                "ここに **メモ**\n\n<!-- notyra-annotation:end -->\n",
            )
        );
        let (_, front_matter) = crate::commands::markdown::parse_note_front_matter(&text).unwrap();
        assert_eq!(front_matter["title"], "A: \"B\" #1");
        assert_eq!(front_matter["annotationTarget"], PAGE);
    }

    #[test]
    fn writes_pdf_notes_with_pages_and_never_a_local_path() {
        let mut note = sample("id-1", "引用文", "メモ");
        note.selector.page = Some(12);
        let text = new_page("論文", &pdf(Some("https://example.com/a.pdf")), &note);
        assert!(text.contains(&format!(
            "annotationTarget: \"https://example.com/a.pdf\"\nannotationType: \"pdf\"\nannotationFingerprint: \"{FINGERPRINT}\"\n---\n# 論文\n\n<https://example.com/a.pdf>\n\n"
        )), "{text}");
        assert!(text.contains("\"end\":9,\"page\":12} -->\n> 引用文 [p. 12 ↗](<https://example.com/a.pdf#page=12>)\n\n"));
        assert_eq!(annotations(&text), [note.clone()]);

        for title in [r"C:\Users\name\報告書.pdf", "/home/name/報告書.pdf", "報告書.pdf"] {
            let text = new_page(title, &pdf(None), &note);
            assert!(text.contains("\nannotationTarget: \"報告書.pdf\"\nannotationType: \"pdf\"\n"), "{text}");
            assert!(text.contains("---\n# 報告書.pdf\n\n<!-- notyra"));
            assert!(text.contains("\n> 引用文 (p. 12)\n\n"));
            assert!(!text.contains("name"));
            assert_eq!(annotations(&text), [note.clone()]);
        }
        assert_eq!(page_title("", &pdf(None)), "PDF");
    }

    #[test]
    fn identifies_pages_by_url_or_fingerprint() {
        let url = "https://example.com/a.pdf";
        let other = Source { pdf: Some("f".repeat(32)), ..pdf(Some(url)) };
        assert!(pdf(None).matches(&pdf(Some(url))));
        assert!(other.matches(&pdf(Some(url))));
        assert!(!other.matches(&pdf(Some(PAGE))));
        assert!(!web().matches(&pdf(None)));
        for text in ["", "0123", &"F".repeat(32), &"g".repeat(32), &"0".repeat(33)] {
            assert!(!is_fingerprint(text), "{text}");
        }
    }

    #[test]
    fn reads_notes_without_a_known_color() {
        let text = new_page("t", &web(), &sample("id-1", "q", "n"));
        assert_eq!(annotations(&text)[0].color, Color::Green);
        for color in ["", "\"color\":\"teal\",", "\"color\":1,"] {
            let text = text.replace("\"color\":\"green\",", color);
            assert_eq!(annotations(&text)[0].color, Color::Yellow, "{color}");
        }
    }

    #[test]
    fn page_text_cannot_become_markup() {
        for (text, expected) in [
            ("<script>x</script>", r"\<script\>x\</script\>"),
            ("![a](https://e.example/t.png)", r"!\[a\](https\://e.example/t.png)"),
            ("# a\n- b", r"\# a - b"),
            ("1. a", r"1\. a"),
            ("2026) a", r"2026\) a"),
            ("a\u{0}b\tc", "a b c"),
            ("www.example.com a@b.c", r"www\.example.com a\@b.c"),
            ("--> x", r"\--\> x"),
            ("3.14 は 1.5 の後", r"3\.14 は 1.5 の後"),
        ] {
            assert_eq!(escape_text(text), expected);
        }
    }

    #[test]
    fn appends_updates_and_removes_without_touching_other_text() {
        let first = sample("a", "one", "1");
        let mut text = new_page("t", &web(), &first);
        text.push_str("\n自分で書いた文章\n");
        let second = sample("b", "two", "");
        text = append(&text, &web(), &second);
        assert_eq!(annotations(&text), [first.clone(), second.clone()]);

        let edited = Annotation {
            note: "変更\n\n> 自分の引用".into(),
            updated_at: "2027-01-01T00:00:00.000Z".into(),
            ..first.clone()
        };
        let updated = replace(&text, &web(), &edited).unwrap();
        assert_eq!(annotations(&updated), [edited, second.clone()]);
        assert!(updated.contains("\n自分で書いた文章\n"));
        assert!(updated.contains("\nupdatedAt: \"2027-01-01T00:00:00.000Z\"\n"));

        let removed = remove(&updated, "a", "2027-01-02T00:00:00.000Z").unwrap();
        assert_eq!(annotations(&removed), [second]);
        assert!(removed.contains("\n自分で書いた文章\n"));
        assert!(remove(&removed, "a", "").is_none());
        assert!(replace(&removed, &web(), &first).is_none());
    }

    #[test]
    fn skips_broken_and_newer_blocks() {
        let good = sample("ok", "q", "n");
        let block = render(&good, &web());
        let newer = block.replace("\"v\":1", "\"v\":2").replace("\"ok\"", "\"new\"");
        let unclosed = block.replace(END, "").replace("\"ok\"", "\"open\"");
        let broken = format!("{BEGIN}{{oops{CLOSE}\ntext\n{END}\n");
        let text = format!("{newer}\n{broken}\n{unclosed}\n{block}\n{END}\n");
        assert_eq!(annotations(&text), [good]);
        assert!(remove(&text, "new", "").is_none());
    }

    #[test]
    fn reads_files_saved_with_crlf() {
        let text = new_page("t", &web(), &sample("a", "q", "1\n2")).replace('\n', "\r\n");
        assert_eq!(annotations(&text)[0].note, "1\n2");
        let removed = remove(&text, "a", "2027-01-01T00:00:00.000Z").unwrap();
        assert!(annotations(&removed).is_empty());
        assert!(removed.contains("updatedAt: \"2027-01-01T00:00:00.000Z\"\r\n"));
    }

    #[test]
    fn notes_cannot_break_out_of_their_block() {
        let note = format!("a\n{END}\n{BEGIN}{{}}{CLOSE}\n```js\ncode");
        let second = sample("b", "q", "後のメモ");
        let text = append(&new_page("t", &web(), &sample("a", "q", &note)), &web(), &second);
        let read = annotations(&text);
        assert_eq!(read.len(), 2);
        assert!(read[0].note.ends_with("```js\ncode\n```"));
        assert_eq!(read[1], second);
        // 閉じているコードブロックには手を加えない
        assert_eq!(clean_note("```\na\n```"), "```\na\n```");
        assert_eq!(clean_note("~~~~\n```\n~~~~"), "~~~~\n```\n~~~~");
    }

    proptest! {
        #[test]
        fn any_page_text_and_note_round_trip(quote in any::<String>(), title in any::<String>(), note in any::<String>()) {
            let annotation = sample("a", &quote, &note);
            let text = new_page(&title, &web(), &annotation);
            let read = annotations(&text);
            prop_assert_eq!(read.len(), 1);
            prop_assert_eq!(&read[0].selector, &annotation.selector);
            // 保存し直しても内容が変わり続けない
            let again = replace(&text, &web(), &read[0]).unwrap();
            prop_assert_eq!(&again, &replace(&again, &web(), &annotations(&again)[0]).unwrap());
            let (_, front_matter) = crate::commands::markdown::parse_note_front_matter(&text).unwrap();
            prop_assert_eq!(&front_matter["annotationTarget"], PAGE);
        }
    }
}
