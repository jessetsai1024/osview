//! 診斷傾印：呼叫 osview_core::probe 寫出與 C# 版 --probe 對應的文字檔。
//! 用法（要看 CPU 溫度請在「以系統管理員身分執行」的終端機）：
//!   cargo run -p osview-core --example probe -- [輸出路徑]
//! 沒給路徑時寫到目前目錄的 probe-rust.txt。

fn main() {
    let path = std::env::args().nth(1).unwrap_or_else(|| "probe-rust.txt".to_string());
    match osview_core::probe(std::path::Path::new(&path)) {
        Ok(()) => println!("已寫出 {path}"),
        Err(e) => {
            eprintln!("寫檔失敗：{e}");
            std::process::exit(1);
        }
    }
}
