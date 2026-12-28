//! Notyra Annotator: ブラウザー拡張機能から届いたメモを保存する本体機能。
//!
//! 拡張機能 ⇔（標準入出力）⇔ 中継モードの notyra ⇔（名前付きパイプ）⇔ Notyra 本体
//!
//! ネットワークのポートは開かない。設計は `docs/annotator-design.md`。
//! 現在の対応 OS は Windows のみ。
//!
//! 拡張機能は別のリポジトリ（<https://github.com/notyralabs/notyra-annotator>）にある。
//! 取り決めの `contract.json` は同じものが両方にあり、それぞれのテストで照合する。
//! 変えるときは、拡張機能の `tests/contract.json` にも同じ変更を入れる。

#[cfg_attr(not(windows), allow(dead_code))]
pub mod format;
#[cfg_attr(not(windows), allow(dead_code))]
pub mod protocol;
#[cfg_attr(not(windows), allow(dead_code))]
pub mod registration;
pub mod relay;
#[cfg_attr(not(windows), allow(dead_code))]
pub mod service;
#[cfg_attr(not(windows), allow(dead_code))]
pub mod settings;
pub mod state;
#[cfg_attr(not(windows), allow(dead_code))]
pub mod store;
pub mod transfer;

#[cfg(windows)]
pub mod pipe;
#[cfg(windows)]
mod win;
