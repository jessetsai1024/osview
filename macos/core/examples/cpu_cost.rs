//! 量取樣耗時：用 Sampler::sample_once 以 30 次/秒連續取樣 300 次（暖機那次不算），印出平均、中位數、P95、最大耗時，
//! 以及這段時間本行程用掉的 CPU 時間。跑法：cargo run --release -p osview-core --example cpu_cost

use std::time::{Duration, Instant};

use osview_core::Sampler;

fn cpu_time() -> Duration {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let tv = |t: libc::timeval| Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64);
    tv(u.ru_utime) + tv(u.ru_stime)
}

fn main() {
    let sampler = Sampler::new(30);
    // 暖機：第一次會先讀基準、睡一個間隔
    let _ = sampler.sample_once();
    let interval = Duration::from_millis(1000 / 30);
    let mut times = Vec::with_capacity(300);
    let (wall0, cpu0) = (Instant::now(), cpu_time());
    for _ in 0..300 {
        std::thread::sleep(interval);
        let t = Instant::now();
        let snap = sampler.sample_once();
        times.push(t.elapsed());
        std::hint::black_box(snap);
    }
    let (wall, cpu) = (wall0.elapsed(), cpu_time() - cpu0);
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let avg = times.iter().map(|d| ms(*d)).sum::<f64>() / times.len() as f64;
    let mut sorted: Vec<f64> = times.iter().map(|d| ms(*d)).collect();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pct = |p: f64| sorted[((sorted.len() - 1) as f64 * p).round() as usize];
    println!("取樣 {} 次（30 次/秒）", times.len());
    println!("平均 {avg:.3} ms、中位數 {:.3} ms、P95 {:.3} ms、P99 {:.3} ms、最大 {:.3} ms", pct(0.5), pct(0.95), pct(0.99), pct(1.0));
    println!("最慢的 5 次：{:?}", sorted.iter().rev().take(5).map(|v| format!("{v:.2}")).collect::<Vec<_>>());
    println!("這段 {:.1} 秒本行程用掉 CPU {:.0} ms（約單核 {:.2}%）", wall.as_secs_f64(), ms(cpu), ms(cpu) / ms(wall) * 100.0);
}
