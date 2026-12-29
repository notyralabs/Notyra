// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // ブラウザーから起動された場合は、ウィンドウを開かずに中継だけを行う
    if let Some(code) = notyra_lib::run_annotator_relay() {
        std::process::exit(code);
    }
    notyra_lib::run()
}
