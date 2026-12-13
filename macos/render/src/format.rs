//! 把原始數值轉成畫面上的字樣（GB、Mbps、MB/s、運作時間），單位規則仿工作管理員。從 Windows Rust 版移植，加上 Mac 版用到的時脈、瓦數、轉速。

use std::time::Duration;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// 【行為】位元組轉「21.1 GB」；小於 1 GB 時用 MB。
pub fn bytes(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= GIB { format!("{:.1} GB", b / GIB) } else { format!("{:.0} MB", b / 1024.0 / 1024.0) }
}

/// 【行為】位元組轉 GB 數字（不帶單位），例如「21.1」。
pub fn gb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / GIB)
}

/// 【行為】位元組/秒轉網路速率（位元/秒）：「840 Kbps」「1.1 Mbps」「1.2 Gbps」。
pub fn bits(bytes_per_sec: f64) -> String {
    let bps = bytes_per_sec * 8.0;
    if bps >= 1e9 { format!("{:.1} Gbps", bps / 1e9) } else if bps >= 1e6 { format!("{:.1} Mbps", bps / 1e6) } else { format!("{:.0} Kbps", bps / 1e3) }
}

/// 【行為】位元組/秒轉磁碟速率：「512 KB/s」「8.4 MB/s」。
pub fn rate(bytes_per_sec: f64) -> String {
    if bytes_per_sec >= 1024.0 * 1024.0 { format!("{:.1} MB/s", bytes_per_sec / 1024.0 / 1024.0) } else { format!("{:.0} KB/s", bytes_per_sec / 1024.0) }
}

/// 【行為】曲線涵蓋的時間轉短字串：未滿 2 分鐘寫「6 秒」「2.5 秒」「75 秒」，否則寫「2.5 分鐘」「5 分鐘」。
pub fn window(seconds: f64) -> String {
    if seconds < 120.0 { format!("{} 秒", trim1(seconds)) } else { format!("{} 分鐘", trim1(seconds / 60.0)) }
}

/// 【行為】運作時間轉「3 天 21:34」（天、時:分）；未滿一天時只寫「21:34」。
pub fn uptime(t: Duration) -> String {
    let s = t.as_secs();
    let (d, h, m) = (s / 86400, s / 3600 % 24, s / 60 % 60);
    if d > 0 { format!("{d} 天 {h:02}:{m:02}") } else { format!("{h:02}:{m:02}") }
}

/// 【行為】MHz 轉「1.90 GHz」；None 或 0 以下回傳「—」。
pub fn ghz(mhz: Option<f32>) -> String {
    match mhz { Some(m) if m > 0.0 => format!("{:.2} GHz", m / 1000.0), _ => "—".to_string() }
}

/// 【行為】叢集時脈字樣：有值時同 ghz，0（整段取樣都閒置）時「閒置」，None 時「—」。
pub fn cluster_clock(mhz: Option<f32>) -> String {
    match mhz { Some(m) if m <= 0.0 => "閒置".to_string(), m => ghz(m) }
}

/// 【行為】瓦數轉字樣：10 W 以上「18 W」、1～10 W「6.6 W」、1 W 以下「0.42 W」；None 回傳「—」。
pub fn watts(w: Option<f32>) -> String {
    match w {
        Some(v) if v >= 10.0 => format!("{v:.0} W"),
        Some(v) if v >= 1.0 => format!("{v:.1} W"),
        Some(v) => format!("{v:.2} W"),
        None => "—".to_string(),
    }
}

/// 【行為】頻寬字樣：100 GB/s 以上「120 GB/s」、10 以上「15.2 GB/s」、以下「3.67 GB/s」。
pub fn gbps(v: f32) -> String {
    if v >= 100.0 { format!("{v:.0} GB/s") } else if v >= 10.0 { format!("{v:.1} GB/s") } else { format!("{v:.2} GB/s") }
}

/// 【行為】分鐘數轉「3 小時 05 分」（不到 1 小時時「42 分」）；None 回傳「—」。
pub fn minutes(m: Option<u32>) -> String {
    match m {
        Some(m) if m >= 60 => format!("{} 小時 {:02} 分", m / 60, m % 60),
        Some(m) => format!("{m} 分"),
        None => "—".to_string(),
    }
}

/// 【行為】轉速轉「1000 rpm」；None 回傳「—」。
pub fn rpm(r: Option<f32>) -> String {
    match r { Some(v) => format!("{v:.0} rpm"), None => "—".to_string() }
}

/// 【行為】溫度轉「58.6 °C」（一位小數）；None 回傳「—」。
pub fn temp1(c: Option<f32>) -> String {
    match c { Some(v) => format!("{v:.1} °C"), None => "—".to_string() }
}

/// 【行為】容量字樣：1 TB 以上用 TB（一位小數），否則 GB（整數）。磁碟容量用十進位（1 GB = 10⁹ 位元組），同「關於這台 Mac」。
pub fn capacity(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1000.0 { format!("{:.1} TB", gb / 1000.0) } else { format!("{:.0} GB", gb) }
}

/// 【行為】溫度轉「52 °C」；None 時回傳「—」。
pub fn temp(c: Option<f32>) -> String {
    match c { Some(v) => format!("{v:.0} °C"), None => "—".to_string() }
}

/// 【行為】替速率圖挑一個好讀的上限：不小於 value，且是 1、2、5 乘以 10 的次方；最小 minimum。
pub fn nice_max(value: f64, minimum: f64) -> f64 {
    let v = value.max(minimum);
    let p = 10f64.powf(v.log10().floor());
    for m in [1.0, 2.0, 5.0, 10.0] {
        if v <= m * p { return m * p; }
    }
    10.0 * p
}

// 對應 C# 的「0.#」：最多一位小數，整數不帶小數點
fn trim1(v: f64) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}
