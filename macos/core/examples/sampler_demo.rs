//! 取樣器示範：start 之後每秒印一次重點數字，跑 N 秒（預設 10，可用第一個參數改）；第二個參數是取樣頻率（預設 2）。
//! 跑法：cargo run --release -p osview-core --example sampler_demo -- 10 30
//! 最後印出本行程的 RSS，給記憶體浸泡測試用。

use std::time::Duration;

use osview_core::*;

fn gb(b: u64) -> f64 {
    b as f64 / 1024f64.powi(3)
}

fn mbs(b: f64) -> f64 {
    b / 1e6
}

fn rss_kb() -> u64 {
    let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output();
    out.ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok()).unwrap_or(0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seconds: u64 = args.first().and_then(|s| s.parse().ok()).unwrap_or(10);
    let rate: u32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(2);
    let sampler = Sampler::new(rate);
    let si = sampler.static_info();
    let c = &si.cpu;
    println!(
        "{}（{}）macOS {}｜{}：{}P+{}E，P 上限 {:?} MHz、E 上限 {:?} MHz｜L1d P {} KB／E {} KB、L2 P {} MB／E {} MB｜記憶體 {:.0} GB｜GPU {:?} 核、上限 {:?} MHz",
        si.model_name,
        si.model_id,
        si.os_version,
        c.name,
        c.performance_core_count(),
        c.efficient_core_count(),
        c.p_max_mhz,
        c.e_max_mhz,
        c.p_l1d / 1024,
        c.e_l1d / 1024,
        c.p_l2 >> 20,
        c.e_l2 >> 20,
        gb(si.memory_total),
        si.gpu_cores,
        si.gpu_max_mhz
    );
    sampler.start();
    let rss_start = rss_kb();
    let mut rss_10s = 0;
    for i in 1..=seconds {
        std::thread::sleep(Duration::from_secs(1));
        if i == 10 {
            rss_10s = rss_kb();
        }
        let Some(s) = sampler.latest() else {
            println!("[{i:>3}s] 還沒有快照");
            continue;
        };
        let m = &s.memory;
        let disk = s.disks.iter().map(|d| format!("disk{} 讀 {:.2} 寫 {:.2} MB/s 忙 {:.1}%", d.index, mbs(d.read_bps), mbs(d.write_bps), d.active)).collect::<Vec<_>>().join("；");
        let net = s.nics.iter().map(|n| format!("{} 收 {:.1} 送 {:.1} KB/s", n.key, n.recv_bps / 1e3, n.send_bps / 1e3)).collect::<Vec<_>>().join("；");
        let t = |p: Option<TempPair>| p.map_or("-".to_string(), |p| format!("{:.0}/{:.0}", p.avg, p.max));
        println!(
            "[{i:>3}s] CPU {:5.1}%  P {:>4.0} E {:>4.0} MHz｜記憶體 App {:.2} 鎖定 {:.2} 壓縮 {:.2} 快取 {:.2} 可用 {:.2} GB（{:.0}%，{:?}）｜{disk}｜{net}｜GPU {:.0}% {:.0} MHz {:.2} W｜ANE {:.0}/s｜整機 {:.1} W CPU {:.2} W｜風扇 {:?}｜溫度 P {} E {} GPU {} 記憶體 {} SSD {:?}｜{:?}｜降頻 {:?}",
            s.cpu.total,
            s.cpu.p_cluster_mhz.unwrap_or(f32::NAN),
            s.cpu.e_cluster_mhz.unwrap_or(f32::NAN),
            gb(m.app),
            gb(m.wired),
            gb(m.compressed),
            gb(m.cached_files),
            gb(m.free),
            m.percent(),
            m.pressure,
            s.gpu.as_ref().map_or(f32::NAN, |g| g.usage),
            s.gpu.as_ref().and_then(|g| g.mhz).unwrap_or(f32::NAN),
            s.gpu.as_ref().and_then(|g| g.power_w).unwrap_or(f32::NAN),
            s.ane.as_ref().map_or(f32::NAN, |a| a.activity),
            s.power.system_w.unwrap_or(f32::NAN),
            s.cpu.power_w.unwrap_or(f32::NAN),
            s.power.fan_rpm,
            t(s.cpu.p_temp),
            t(s.cpu.e_temp),
            t(s.gpu.as_ref().and_then(|g| g.temp)),
            t(s.power.memory_temp),
            s.disks.iter().find(|d| d.internal).and_then(|d| d.temp),
            s.power.thermal,
            s.cpu.throttle,
        );
    }
    if let Some(s) = sampler.latest() {
        println!(
            "處理程序 {}、執行緒 {:?}、負載 {:.2?}、開機 {:.1} 小時、置換 {:.2}/{:.2} GB",
            s.cpu.processes,
            s.cpu.threads,
            s.cpu.load_avg,
            s.cpu.uptime.as_secs_f64() / 3600.0,
            gb(s.memory.swap_used),
            gb(s.memory.swap_total)
        );
        println!("各核心使用率 {:.0?}", s.cpu.per_core);
        println!("各核心時脈 {:.0?}", s.cpu.core_mhz);
        for d in &s.disks {
            println!(
                "磁碟 disk{}「{}」{:.1} GB 內建={} 回應 {:.2} ms 容器已用 {:?} 可用 {:?} 溫度 {:?}",
                d.index,
                d.model,
                d.capacity as f64 / 1e9,
                d.internal,
                d.avg_response_ms,
                d.volume_used.map(|v| format!("{:.1} GB", v as f64 / 1e9)),
                d.volume_free.map(|v| format!("{:.1} GB", v as f64 / 1e9)),
                d.temp
            );
        }
        for n in &s.nics {
            println!("網卡 {}「{}」{:?} {} Mbps IPv4 {:?} IPv6 {:?} MAC {}", n.key, n.name, n.kind, n.link_speed / 1_000_000, n.ipv4, n.ipv6, n.mac);
        }
        if let Some(g) = &s.gpu {
            println!("GPU 繪製 {:.0}% Tiler {:.0}% 使用中 {:.2} GB 已配置 {:.2} GB", g.renderer, g.tiler, gb(g.memory_used), gb(g.memory_alloc));
        }
        println!("風扇範圍 {:?}～{:?}；歷史鍵 {} 條，每條 {} 筆", s.power.fan_min, s.power.fan_max, s.history.len(), s.history.values().next().map_or(0, |h| h.len()));
    }
    sampler.stop();
    println!("RSS：開始 {} KB、第 10 秒 {} KB、結束 {} KB", rss_start, rss_10s, rss_kb());
}
