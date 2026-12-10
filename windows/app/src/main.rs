//! OSView（Rust 版）進入點：依命令列決定要開主視窗，還是跑診斷模式後直接結束。與 C# 版用同樣的參數：
//!   --probe [檔案]：把所有資料來源的原始讀值寫成文字檔（預設 probe.txt）。
//!   --dump [資料夾] [秒數] [倍率] [寬] [高]：取樣幾秒後把每一頁畫成 PNG（預設 dump、8 秒、1 倍、1280 × 760 DIP）。
//! 主視窗與診斷模式都會先把行程優先權設為「高於標準」，CPU 滿載時畫面才不會被一般程式擠到 lag。

#![windows_subsystem = "windows"]

mod dump;
mod gl_gpu;
mod gpu;
mod settings;
mod titlebar;
mod window;

use std::path::Path;

use osview_core::Sampler;
use windows::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass, ABOVE_NORMAL_PRIORITY_CLASS};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

fn main() {
    unsafe {
        // 調不了優先權（例如被群組原則限制）也照常執行
        let _ = SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str);
    let result = match arg(0) {
        Some("--probe") => osview_core::probe(Path::new(arg(1).unwrap_or("probe.txt"))).map_err(|e| e.to_string()),
        Some("--dump") => dump::run(
            Path::new(arg(1).unwrap_or("dump")),
            arg(2).and_then(|s| s.parse().ok()).unwrap_or(8),
            arg(4).and_then(|s| s.parse().ok()).unwrap_or(1280.0),
            arg(5).and_then(|s| s.parse().ok()).unwrap_or(760.0),
            arg(3).and_then(|s| s.parse().ok()).unwrap_or(1.0),
        ),
        _ => {
            let settings = settings::Settings::load();
            let sampler = Sampler::new(settings.samples_per_second);
            sampler.start();
            let r = window::run(sampler.clone(), settings);
            sampler.stop();
            r
        }
    };
    if let Err(e) = result {
        // 視窗程式沒有主控台，錯誤寫到檔案，同 C# 版
        let _ = std::fs::write("osview-error.txt", e);
        std::process::exit(1);
    }
}
