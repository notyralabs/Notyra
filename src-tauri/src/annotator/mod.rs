//! Notyra Annotator: ブラウザー拡張機能から届いたメモを保存する本体機能。
//!
//! 拡張機能 ⇔（標準入出力）⇔ 中継モードの notyra ⇔（名前付きパイプ / Unix ソケット）⇔ Notyra 本体
//!
//! ネットワークのポートは開かない。設計は `docs/annotator-design.md`。
//!
//! 拡張機能は別のリポジトリ（<https://github.com/notyralabs/notyra-annotator>）にある。
//! 取り決めの `contract.json` は同じものが両方にあり、それぞれのテストで照合する。
//! 変えるときは、拡張機能の `tests/contract.json` にも同じ変更を入れる。

pub mod format;
pub mod pipe;
pub mod protocol;
pub mod registration;
pub mod relay;
pub mod service;
pub mod settings;
pub mod state;
pub mod store;
pub mod transfer;

/// 通信路のうち、OS によって違う部分
#[cfg_attr(windows, path = "win.rs")]
#[cfg_attr(unix, path = "unix.rs")]
mod os;
