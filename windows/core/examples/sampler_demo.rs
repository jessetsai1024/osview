//! 排程驗證：啟動 Sampler 跑約 5 秒（預設每秒 5 次），印出每份新快照的延遲（Instant::now() - snap.time）與幾個代表值。
//! 用法：cargo run -p osview-core --example sampler_demo -- [每秒次數] [秒數]

use std::time::{Duration, Instant};

fn main() {
    let rate: u32 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(5);
    let secs: u64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(5);
    let sampler = osview_core::Sampler::new(rate);
    let si = sampler.static_info();
    println!("CPU {}；核心 {}（P {} / E {}）；GPU {} 張", si.cpu.name, si.cpu.cores.len(), si.cpu.performance_core_count(), si.cpu.efficient_core_count(), si.gpus.len());
    sampler.start();
    let begin = Instant::now();
    let mut last: Option<Instant> = None;
    let mut lateness_ms: Vec<f64> = Vec::new();
    let mut spacing_ms: Vec<f64> = Vec::new();
    while begin.elapsed() < Duration::from_secs(secs) {
        if let Some(s) = sampler.latest()
            && last != Some(s.time) {
                let late = Instant::now().saturating_duration_since(s.time).as_secs_f64() * 1000.0;
                if let Some(l) = last {
                    spacing_ms.push(s.time.duration_since(l).as_secs_f64() * 1000.0);
                }
                last = Some(s.time);
                lateness_ms.push(late);
                let gpu = s.gpus.first().map(|g| format!("{} {:.1}% temp={:?}", g.name, g.usage, g.temp)).unwrap_or_default();
                println!(
                    "late={late:6.1} ms  cpu={:5.1}% speed={:.2}GHz mem={:.1}% pkgTemp={:?} {gpu} hist={}",
                    s.cpu.total, s.cpu.speed_ghz, s.memory.percent(), s.cpu.package_temp,
                    s.history(osview_core::keys::CPU_TOTAL).map_or(0, |h| h.len())
                );
            }
        std::thread::sleep(Duration::from_millis(2));
    }
    // 中途換頻率，驗證歷史重新取樣不清空
    let new_rate = if rate == 10 { 5 } else { 10 };
    sampler.set_samples_per_second(new_rate);
    std::thread::sleep(Duration::from_millis(1500));
    if let Some(s) = sampler.latest() {
        let h = s.history(osview_core::keys::CPU_TOTAL).unwrap();
        println!("換成每秒 {new_rate} 次後：samples_per_second={} 歷史長度={}（預期 {}）非 NaN 筆數={}", s.samples_per_second, h.len(), osview_core::history_length_for(new_rate), h.iter().filter(|v| !v.is_nan()).count());
    }
    sampler.stop();
    if !lateness_ms.is_empty() {
        let n = lateness_ms.len() as f64;
        let max = lateness_ms.iter().cloned().fold(0.0, f64::max);
        let avg = lateness_ms.iter().sum::<f64>() / n;
        let smax = spacing_ms.iter().cloned().fold(0.0, f64::max);
        let smin = spacing_ms.iter().cloned().fold(f64::MAX, f64::min);
        println!("共 {} 份快照；延遲平均 {avg:.1} ms、最大 {max:.1} ms；相鄰 time 間隔 {smin:.1}～{smax:.1} ms（預期 {} ms）", lateness_ms.len(), 1000 / rate);
    }
}
