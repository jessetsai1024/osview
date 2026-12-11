//! 使用者設定（取樣頻率、曲線前進速度、畫面更新率）。對應 C# 版 AppSettings.cs，檔案格式相同。

use std::path::PathBuf;

use osview_core::{ALLOWED_RATES, ALLOWED_SPEEDS, DEFAULT_RATE, DEFAULT_SPEED};
use serde::{Deserialize, Serialize};

/// 【職責】使用者設定，存在 %LOCALAPPDATA%\OSView\settings.json（與 C# 版同一個檔、同樣的欄位名稱）。
/// 【生命週期】主視窗啟動時 load 一次；使用者改設定時改欄位再 save。
/// 【設計備註】讀寫失敗一律退回預設值、不回報錯誤：設定檔壞掉不該讓監看程式開不起來。
///   刻意與 C# 版共用同一個檔（Jesse 決定）：兩版對照時設定永遠一致；改欄位要兩版一起改。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    /// 取樣頻率（每秒次數）；不在 ALLOWED_RATES 裡的值會在 load 時改回預設值。
    #[serde(rename = "SamplesPerSecond", default = "default_rate")]
    pub samples_per_second: u32,
    /// 曲線前進速度（倍數）；不在 ALLOWED_SPEEDS 裡的值（含舊設定檔沒有這欄）會在 load 時改回預設值。
    #[serde(rename = "CurveSpeed", default = "default_speed")]
    pub curve_speed: u32,
    /// 畫面更新率（每秒畫幾格）；不在 ALLOWED_FPS 裡的值（含舊設定檔沒有這欄）會在 load 時改回 DEFAULT_FPS。
    #[serde(rename = "FramesPerSecond", default = "default_fps")]
    pub frames_per_second: u32,
}

/// 可選的畫面更新率（每秒格數），由快到慢；標題列依這個順序列出。與 Mac 版相同。
pub const ALLOWED_FPS: [u32; 5] = [60, 30, 20, 15, 10];
/// 預設畫面更新率。Jesse 2026-12-11 定為 30，與 Mac 版一致（原本寫死 60）。
pub const DEFAULT_FPS: u32 = 30;

fn default_rate() -> u32 { DEFAULT_RATE }
fn default_speed() -> u32 { DEFAULT_SPEED }
fn default_fps() -> u32 { DEFAULT_FPS }

impl Default for Settings {
    fn default() -> Self { Self { samples_per_second: DEFAULT_RATE, curve_speed: DEFAULT_SPEED, frames_per_second: DEFAULT_FPS } }
}

impl Settings {
    /// 【行為】讀設定檔；檔案不存在、格式錯誤或值不合法時，對應欄位用預設值。
    pub fn load() -> Settings {
        let mut s: Settings = path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        if !ALLOWED_RATES.contains(&s.samples_per_second) { s.samples_per_second = DEFAULT_RATE; }
        if !ALLOWED_SPEEDS.contains(&s.curve_speed) { s.curve_speed = DEFAULT_SPEED; }
        if !ALLOWED_FPS.contains(&s.frames_per_second) { s.frames_per_second = DEFAULT_FPS; }
        s
    }

    /// 【行為】把目前的值寫回設定檔（資料夾不存在會建立）；寫入失敗時靜默放棄。
    pub fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(dir) = p.parent() { let _ = std::fs::create_dir_all(dir); }
        if let Ok(text) = serde_json::to_string_pretty(self) { let _ = std::fs::write(p, text); }
    }
}

fn path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("OSView").join("settings.json"))
}
