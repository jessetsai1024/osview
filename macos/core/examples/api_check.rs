//! 對外 API 的冒煙檢查：--dump 路徑（load_everything_now ＋ sample_once）與執行中切換取樣頻率。
//! 跑法：cargo run --release -p osview-core --example api_check

use std::time::{Duration, Instant};

use osview_core::*;

fn main() {
    let t = Instant::now();
    let s = Sampler::new(10);
    println!("Sampler::new {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    let t = Instant::now();
    s.load_everything_now();
    println!("load_everything_now {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    let a = s.sample_once();
    std::thread::sleep(Duration::from_millis(500));
    let b = s.sample_once();
    for (n, x) in [("第一次", &a), ("第二次", &b)] {
        println!(
            "{n}：CPU {:.1}% P溫 {:?} 整機 {:?} W 風扇 {:?} 執行緒 {:?} 行程 {} 磁碟讀寫 {:?} 網路 {:?} P時脈 {:?}",
            x.cpu.total,
            x.cpu.p_temp,
            x.power.system_w,
            x.power.fan_rpm,
            x.cpu.threads,
            x.cpu.processes,
            x.disks.iter().map(|d| (d.read_bps as u64, d.write_bps as u64)).collect::<Vec<_>>(),
            x.nics.iter().map(|n| (n.recv_bps as u64, n.send_bps as u64)).collect::<Vec<_>>(),
            x.cpu.p_cluster_mhz
        );
    }
    drop(s);

    let s = Sampler::new(2);
    s.start();
    let len = |s: &Sampler| s.latest().map(|x| (x.samples_per_second, x.history(keys::CPU_TOTAL).map_or(0, |h| h.len())));
    std::thread::sleep(Duration::from_millis(1500));
    println!("2 次/秒：{:?}", len(&s));
    println!("設 7 回傳 {}、設 30 回傳 {}、設 10 回傳 {}", s.set_samples_per_second(7), s.set_samples_per_second(30), s.set_samples_per_second(10));
    std::thread::sleep(Duration::from_millis(500));
    let snap = s.latest().unwrap();
    let h = snap.history(keys::CPU_TOTAL).unwrap();
    let filled = h.iter().filter(|v| !v.is_nan()).count();
    println!("10 次/秒：{:?}，已填 {filled} 格（舊歷史依時間換算後保留）", len(&s));
    s.set_samples_per_second(2);
    std::thread::sleep(Duration::from_millis(1200));
    println!("回到 2 次/秒：{:?}，samples_per_second() = {}", len(&s), s.samples_per_second());
    let t = Instant::now();
    s.stop();
    println!("stop {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
}
