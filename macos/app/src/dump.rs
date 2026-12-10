//! --dump：用真實資料把每一頁畫成 PNG，給不開視窗的檢查用。從 Windows Rust 版移植。

use std::path::Path;
use std::time::Duration;

use osview_core::Sampler;
use osview_model::DEFAULT_RATE;
use osview_render::{dashboard, Dashboard};
use skia_safe::{surfaces, EncodedImageFormat, Size};

/// 【行為】先取樣 seconds 秒（讓曲線有內容），再把側欄上的每一頁各畫一張 width × height（DIP）、scale 倍率的 PNG
///   到 directory（不存在會建立），檔名依頁面種類與識別字（例如 Cpu.png、Disk0.png、Networken0.png），同名檔案會覆寫。
///   取樣頻率用預設值，曲線速度用 Dashboard 的預設值；用 CPU 繪圖，不需要顯示卡。
/// 【會失敗】建資料夾、編碼或寫檔失敗時回傳 Err。
pub fn run(directory: &Path, seconds: u32, width: f32, height: f32, scale: f32) -> Result<(), String> {
    std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let sampler = Sampler::new(DEFAULT_RATE);
    sampler.load_everything_now();
    let mut snap = sampler.sample_once();
    let rate = snap.samples_per_second.max(1);
    for _ in 1..seconds * rate {
        std::thread::sleep(Duration::from_millis(1000 / rate as u64));
        snap = sampler.sample_once();
    }

    let mut dash = Dashboard::new();
    for page in dashboard::page_list(&snap) {
        let mut surface = surfaces::raster_n32_premul(((width * scale) as i32, (height * scale) as i32)).ok_or("建不出點陣繪圖面")?;
        let canvas = surface.canvas();
        canvas.scale((scale, scale));
        dash.selected = page.clone();
        dash.draw(canvas, Size::new(width, height), Some(&snap), snap.time);
        let data = surface.image_snapshot().encode(None, EncodedImageFormat::PNG, 100).ok_or("PNG 編碼失敗")?;
        let name = format!("{:?}{}.png", page.kind, page.id);
        std::fs::write(directory.join(name), data.as_bytes()).map_err(|e| e.to_string())?;
    }
    sampler.stop();
    Ok(())
}
