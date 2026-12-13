//! OSView Mac 版的探測工具：逐項試讀私有資料來源（IOReport、SMC、HID 溫度），把讀到的原始值印出來，
//! 用來決定 Mac 版畫面能放哪些資訊。不需要 sudo。
//!
//! 用法：
//!   osview-mac-probe list              列出所有 IOReport 群組與頻道
//!   osview-mac-probe vt                列出 pmgr 的時脈表
//!   osview-mac-probe sample G[/SG] ... 訂閱群組、取 1 秒差值並印出
//!     環境變數：PROBE_MS=毫秒（差值間隔）、PROBE_RAW（印累計值）、PROBE_ALLSTATES（停留 0 的狀態也印）、
//!     PROBE_ALL（改從 IOReportCopyAllChannels 挑頻道，給 CopyChannelsInGroup 拿不到的頻道用）
//!   osview-mac-probe smc [前綴]         列出 SMC 鍵與可解讀的數值
//!   osview-mac-probe hid               列出 HID 溫度感測器

mod ffi;
mod hid;
mod ioreport;
mod smc;

use ioreport::Reading;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("list") => cmd_list(),
        Some("vt") => cmd_vt(),
        Some("sample") => cmd_sample(&args[1..]),
        Some("smc") => cmd_smc(args.get(1).map(String::as_str).unwrap_or("")),
        Some("hid") => cmd_hid(),
        Some("summary") => cmd_summary(),
        _ => eprintln!("用法：list | vt | sample G[/SG]... | smc [前綴] | hid | summary"),
    }
}

/// 把 Mac 版畫面可能用到的私有讀值一次算好印出：各叢集與各核心時脈、GPU 時脈與功耗、整機與 CPU 功耗、風扇、分區溫度。
fn cmd_summary() {
    let tables = ioreport::voltage_tables();
    let khz_to_mhz = |v: &Vec<u32>| v.iter().map(|f| f / 1000).collect::<Vec<u32>>();
    let e_mhz = tables.get("voltage-states1-sram").map(khz_to_mhz).unwrap_or_default();
    let p_mhz = tables.get("voltage-states5-sram").map(khz_to_mhz).unwrap_or_default();
    let g_mhz: Vec<u32> = tables.get("voltage-states9").map(|v| v.iter().map(|f| f / 1_000_000).collect()).unwrap_or_default();

    let Some(sub) = ioreport::Subscription::new(&[
        ("CPU Stats", Some("CPU Complex Performance States")),
        ("CPU Stats", Some("CPU Core Performance States")),
        ("GPU Stats", Some("GPU Performance States")),
        ("Energy Model", None),
    ]) else {
        println!("IOReport 訂閱失敗");
        return;
    };
    for ch in sub.sample_delta(1000) {
        match (&ch.reading, ch.subgroup.as_str(), ch.name.as_str()) {
            (Reading::States(s), "CPU Complex Performance States" | "CPU Core Performance States", n) if n.starts_with("ECPU") || n.starts_with("PCPU") => {
                if n.ends_with('M') {
                    continue;
                }
                let t = if n.starts_with('E') { &e_mhz } else { &p_mhz };
                let (mhz, busy) = ioreport::average_frequency(s, t);
                println!("{n:<6} 平均 {mhz:>6.0} MHz  忙碌 {:>5.1}%", busy * 100.0);
            }
            (Reading::States(s), _, "GPUPH") => {
                // GPU 的狀態從 OFF 開始，頻率表第 0 項就是 0，所以 OFF 不另外跳過
                let total: i64 = s.iter().map(|(_, r)| *r).sum();
                let busy: i64 = s.iter().skip(1).map(|(_, r)| *r).sum();
                let w: f64 = s.iter().enumerate().skip(1).map(|(i, (_, r))| *r as f64 * *g_mhz.get(i).unwrap_or(&0) as f64).sum();
                let mhz = if busy > 0 { w / busy as f64 } else { 0.0 };
                println!("GPU    平均 {mhz:>6.0} MHz  忙碌 {:>5.1}%", busy as f64 * 100.0 / total.max(1) as f64);
            }
            (Reading::Simple { value, unit }, _, "GPU Energy" | "CPU Energy" | "ANE" | "DRAM") => {
                println!("{:<10} {:.3} W（IOReport 能量差值）", ch.name, ioreport::watts(*value, unit, 1.0).unwrap_or(0.0));
            }
            _ => {}
        }
    }
    println!("時脈表上限：E {:?} MHz、P {:?} MHz、GPU {:?} MHz", e_mhz.last(), p_mhz.last(), g_mhz.iter().max());

    let Some(smc) = smc::Smc::open() else {
        println!("SMC 連不上");
        return;
    };
    let f = |k: &str| smc.read(k).and_then(|v| v.as_f64());
    println!("整機功耗 PSTR {:?} W、DC 輸入 PDTR {:?} W、CPU 候選 PHPC {:?} W", f("PSTR"), f("PDTR"), f("PHPC"));
    println!("風扇 {:?} rpm（範圍 {:?}～{:?}）", f("F0Ac"), f("F0Mn"), f("F0Mx"));
    let keys = smc.keys();
    for (label, prefix) in [("效能核心", "Tp"), ("節能核心", "Te"), ("GPU", "Tg"), ("記憶體", "Tm")] {
        let vals: Vec<f64> = keys.iter().filter(|k| k.starts_with(prefix)).filter_map(|k| f(k)).filter(|t| (10.0..130.0).contains(t)).collect();
        if vals.is_empty() {
            continue;
        }
        let max = vals.iter().cloned().fold(f64::MIN, f64::max);
        let avg = vals.iter().sum::<f64>() / vals.len() as f64;
        println!("{label:<6} 溫度 {} 個感測器：平均 {avg:.1} °C、最高 {max:.1} °C", vals.len());
    }
    println!("SSD 溫度 TH0x {:?} °C", f("TH0x"));
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-13 M5（Mac17,3）：時脈表同 M4 的表號（E 8 檔、P 19 檔、GPU voltage-states9 13 檔），時脈與 GPU Energy 都正常。
//   「ane 0」中斷頻道 list 看得到、CopyChannelsInGroup 也拿得到，但訂閱時被系統丟掉（PROBE_ALL 硬訂也失敗），疑似 ANE
//   搬進 exclave。可用的替代是 PMP/AF BW 的「ANE0 RD+WR」（32 檔 1～32GB/s，沒有 idle）：閒置停留全 0，Vision 分類
//   負載下每 100 ms 穩定約 494。PMP 訂閱每讀一次約多 12 ms，別放進高頻的主訂閱。
// 2026-12-10 M4（Mac16,10）的時脈表對應：ECPU = voltage-states1-sram（kHz，8 檔 900～2892 MHz）、
//   PCPU = voltage-states5-sram（kHz，20 檔 912～4464 MHz）、GPU = voltage-states9（Hz，16 檔，第 0 檔是 0）。
//   狀態名 VxPy 依序對到表的第 0、1、2… 檔；別的晶片表號與單位可能不同，換機要重驗。
// 2026-12-10 CPU 全速驗證：PCPU 停在 V18P1 = 4416 MHz、ECPU 停在 V7P0 = 2892 MHz，與表一致。
// 2026-12-10 "Energy Model" 的 mJ 頻道在 macOS 27.2.1 凍結（35 秒內累計值不變），只有 "GPU Energy"（nJ）會動。
//   別再花時間調訂閱流程；改用 SMC PSTR（整機）與 PHPC（推測是 CPU）。
// 2026-12-10 ECPM／PCPM 含義未確認（沒有 IDLE 狀態、檔位分布跟 ECPU／PCPU 相近），summary 刻意略過。
// #endregion

fn cmd_list() {
    for ((g, sg), names) in ioreport::list_all() {
        let shown: Vec<&str> = names.iter().take(8).map(String::as_str).collect();
        println!("[{g}] / [{sg}]  {} 個：{}{}", names.len(), shown.join(", "), if names.len() > 8 { " …" } else { "" });
    }
}

fn cmd_vt() {
    for (k, v) in ioreport::voltage_tables() {
        println!("{k}: {} 檔 {:?}", v.len(), v);
    }
}

fn cmd_sample(specs: &[String]) {
    let groups: Vec<(&str, Option<&str>)> = specs
        .iter()
        .map(|s| match s.split_once('/') {
            Some((g, sg)) => (g, Some(sg)),
            None => (s.as_str(), None),
        })
        .collect();
    // PROBE_ALL：改從全部頻道裡挑（群組相同、子群組相同或沒指定），給 CopyChannelsInGroup 拿不到的頻道用
    let sub = if std::env::var("PROBE_ALL").is_ok() {
        ioreport::Subscription::from_all(|g, sg| groups.iter().any(|(wg, wsg)| *wg == g && wsg.is_none_or(|w| w == sg)))
    } else {
        ioreport::Subscription::new(&groups)
    };
    let Some(sub) = sub else {
        println!("訂閱失敗：群組都不存在");
        return;
    };
    let ms: u64 = std::env::var("PROBE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(1000);
    let channels = if std::env::var("PROBE_RAW").is_ok() { sub.sample_raw() } else { sub.sample_delta(ms) };
    for ch in channels {
        let head = format!("[{}/{}] {}", ch.group, ch.subgroup, ch.name);
        match ch.reading {
            Reading::Simple { value, unit } => {
                let w = ioreport::watts(value, &unit, ms as f64 / 1000.0).map(|w| format!("  ≈ {w:.3} W")).unwrap_or_default();
                println!("{head} = {value} {unit}{w}");
            }
            Reading::States(states) => {
                let s: Vec<String> = states.iter().filter(|(_, r)| *r > 0 || std::env::var("PROBE_ALLSTATES").is_ok()).map(|(n, r)| format!("{n}:{r}")).collect();
                println!("{head} 狀態 {} 個，有停留的：{}", states.len(), s.join(" "));
            }
            Reading::Other(f) => println!("{head} 格式 {f}（未解讀）"),
        }
    }
}

fn cmd_smc(prefix: &str) {
    let Some(smc) = smc::Smc::open() else {
        println!("SMC 連不上");
        return;
    };
    let keys = smc.keys();
    println!("SMC 共 {} 個鍵", keys.len());
    for k in keys.iter().filter(|k| k.starts_with(prefix)) {
        if let Some(v) = smc.read(k) {
            let num = v.as_f64().map(|x| format!("{x:.3}")).unwrap_or_else(|| format!("{:02x?}", v.bytes));
            println!("{} [{}] {num}", v.key, v.kind);
        }
    }
}

fn cmd_hid() {
    let mut t = hid::temperatures();
    t.sort_by(|a, b| a.0.cmp(&b.0));
    println!("HID 溫度感測器 {} 個", t.len());
    for (n, c) in t {
        println!("{n}: {c:.2} °C");
    }
}
