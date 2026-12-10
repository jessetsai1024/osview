//! 量取樣層本身的 CPU 成本：以指定頻率跑 Sampler 一段時間，印出這個行程用掉的 CPU 時間佔單核的百分比。
//! 用法：cargo run --release -p osview-core --example cpu_cost -- <每秒次數> <秒數>

use std::time::{Duration, Instant};

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

fn cpu_seconds() -> f64 {
    let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { let _ = GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u); }
    let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64 / 1e7;
    t(k) + t(u)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rate: u32 = args.first().and_then(|s| s.parse().ok()).unwrap_or(30);
    let secs: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(30);
    let sampler = osview_core::Sampler::new(rate);
    sampler.start();
    std::thread::sleep(Duration::from_secs(8));
    let (c0, t0) = (cpu_seconds(), Instant::now());
    std::thread::sleep(Duration::from_secs(secs));
    let used = cpu_seconds() - c0;
    println!("rate {rate}/s: sampler-only CPU {:.1}% of one core", used / t0.elapsed().as_secs_f64() * 100.0);
    sampler.stop();
}
