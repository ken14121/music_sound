fn main() {
    // ほかのOSでは、画面のない空のプログラムになる
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        tauri_build::build();
    }
}
