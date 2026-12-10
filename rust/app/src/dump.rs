//! --dump：用真實資料把每一頁畫成 PNG，給不開視窗的檢查與兩版並排對照用。對應 C# 版 Dump.cs。

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use osview_core::{Sampler, DEFAULT_RATE};
use osview_render::{Dashboard, PageKind, PageRef};
use skia_safe::{surfaces, EncodedImageFormat, Size};

/// 【行為】先取樣 seconds 秒（讓曲線有內容），再把側欄上的每一頁各畫一張 width × height（DIP）、scale 倍率的 PNG
///   到 directory（不存在會建立），檔名依頁面種類與編號（例如 Cpu.png、Disk0.png、Gpu1.png），同名檔案會覆寫。
///   取樣頻率用預設值（DEFAULT_RATE），曲線速度用 Dashboard 的預設值；用 CPU 繪圖，不需要顯示卡。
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

    let mut pages = vec![PageRef::new(PageKind::Cpu, ""), PageRef::new(PageKind::Memory, "")];
    pages.extend(snap.disks.iter().map(|d| PageRef::new(PageKind::Disk, d.index.to_string())));
    pages.extend(snap.nics.iter().map(|n| PageRef::new(PageKind::Network, n.key.clone())));
    if snap.npu.is_some() { pages.push(PageRef::new(PageKind::Npu, "")); }
    pages.extend(snap.gpus.iter().map(|g| PageRef::new(PageKind::Gpu, g.index.to_string())));

    let mut dash = Dashboard::new();
    let snap: Arc<_> = snap;
    let mut n = 0;
    for page in pages {
        let mut surface = surfaces::raster_n32_premul(((width * scale) as i32, (height * scale) as i32)).ok_or("建不出點陣繪圖面")?;
        let canvas = surface.canvas();
        canvas.scale((scale, scale));
        dash.selected = page.clone();
        dash.draw(canvas, Size::new(width, height), Some(&snap), snap.time);
        let image = surface.image_snapshot();
        let data = image.encode(None, EncodedImageFormat::PNG, 100).ok_or("PNG 編碼失敗")?;
        // 網卡的 id 是很長的 PDH 名稱，改用流水號
        let id: String = if page.id.chars().count() > 6 { n += 1; (n - 1).to_string() } else { page.id.chars().filter(|c| c.is_alphanumeric()).collect() };
        let name = format!("{:?}{}.png", page.kind, id);
        std::fs::write(directory.join(name), data.as_bytes()).map_err(|e| e.to_string())?;
    }
    sampler.stop();
    Ok(())
}
