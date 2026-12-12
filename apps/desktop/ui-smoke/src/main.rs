//! 只在独立的测试程序中启动内嵌 WebDriver，使用测试进程指定的临时存档。
fn main() {
    stock_market_game_lib::run_ui_smoke(
        tauri::Builder::default().plugin(tauri_plugin_wdio_webdriver::init()),
        std::env::args_os().nth(1).expect("缺少测试存档路径").into(),
    );
}
