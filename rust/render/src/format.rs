//! 把原始數值轉成畫面上的字樣（GB、Mbps、MB/s、運作時間），單位規則仿工作管理員。對應 C# 版 Format.cs。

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

/// 【行為】運作時間轉「天:時:分:秒」，例如「0:01:13:02」，同工作管理員。
pub fn uptime(t: Duration) -> String {
    let s = t.as_secs();
    format!("{}:{:02}:{:02}:{:02}", s / 86400, s / 3600 % 24, s / 60 % 60, s % 60)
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
