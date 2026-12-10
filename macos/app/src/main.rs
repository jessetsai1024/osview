//! OSView（Mac 版）進入點：依命令列決定要開主視窗，還是跑診斷模式後直接結束。參數同 Windows 版：
//!   --dump [資料夾] [秒數] [倍率] [寬] [高]：取樣幾秒後把每一頁畫成 PNG（預設 dump、8 秒、1 倍、1280 × 760 DIP）。

mod dump;
mod settings;
mod titlebar;
mod window;

use std::path::Path;

use osview_core::Sampler;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str);
    let result = match arg(0) {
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
        eprintln!("OSView：{e}");
        std::process::exit(1);
    }
}
