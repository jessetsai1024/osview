//! 單次取樣傾印（對應 C# 版 --dump）：load_everything_now 後隔一個間隔取兩次，印出靜態細節與第二份快照的主要欄位。
//! 用法：cargo run -p osview-core --example dump

fn main() {
    let sampler = osview_core::Sampler::new(5);
    sampler.load_everything_now();
    let _ = sampler.sample_once();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let s = sampler.sample_once();
    let si = &s.static_info;
    println!("CPU: {} 核心 {} 邏輯 {} 基頻 {:.2} GHz 速度 {:.2} GHz 虛擬化 {}", si.cpu.name, si.cpu.cores.len(), si.cpu.logical_processors, si.base_ghz(), s.cpu.speed_ghz, si.virtualization_enabled);
    println!("CPU 使用率 {:.1}% 處理程序 {} 執行緒 {} 控制代碼 {} 開機 {:?}", s.cpu.total, s.cpu.processes, s.cpu.threads, s.cpu.handles, s.cpu.uptime);
    println!("CPU 溫度 package={:?} cores={:?}", s.cpu.package_temp, s.cpu.core_temps);
    println!("記憶體 {:?} 使用率 {:.1}%", s.memory, s.memory.percent());
    println!("安裝記憶體 {} 可用 {}", si.installed_memory, si.visible_memory);
    for d in &s.disks { println!("磁碟 {d:?}"); }
    for n in &s.nics { println!("網卡 {n:?}"); }
    for g in &s.gpus { println!("GPU {g:?}"); }
    println!("NPU {:?}（上限 {}）", s.npu, si.npu_shared_limit());
    match si.details.get() {
        Some(d) => {
            println!("記憶體細節 {:?}", d.memory);
            for (k, v) in &d.disks { println!("磁碟細節 {k} {v:?}"); }
            for (k, v) in &d.drivers { println!("驅動 {k} {v:?}"); }
            println!("NPU 名稱 {:?}", d.npu_name);
        }
        None => println!("details 尚未載入"),
    }
    println!("歷史鍵 {} 條", s.history.len());
}
