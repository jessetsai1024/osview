//! 螢幕：名稱、解析度、更新率、種類來自 `system_profiler SPDisplaysDataType -json`（約 0.15 秒，跟藍牙一樣約每 15 秒讀一次）；
//! 亮度每秒讀：滑桿值用 DisplayServices（私有框架，dlopen）。

use std::ffi::c_void;
use std::process::Command;
use std::sync::OnceLock;

use osview_model::DisplayInfo;
use serde_json::Value;


/// 【行為】讀螢幕清單（主螢幕排第一）；跑不了 system_profiler 或格式不對時 None。brightness 留空，由 fill_brightness 補。
pub(crate) fn read_displays() -> Option<Vec<DisplayInfo>> {
    let out = Command::new("/usr/sbin/system_profiler").args(["SPDisplaysDataType", "-json"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    parse(&serde_json::from_slice(&out.stdout).ok()?)
}

fn parse(v: &Value) -> Option<Vec<DisplayInfo>> {
    let mut list = Vec::new();
    for gpu in v.get("SPDisplaysDataType")?.as_array()? {
        for d in gpu.get("spdisplays_ndrvs").and_then(Value::as_array).into_iter().flatten() {
            let s = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or_default();
            let builtin = s("spdisplays_connection_type") == "spdisplays_internal";
            let (resolution, refresh_hz) = parse_resolution(s("_spdisplays_resolution"));
            list.push(DisplayInfo {
                id: s("_spdisplays_displayID").parse().unwrap_or(0),
                name: s("_name").to_string(),
                kind: kind_name(s("spdisplays_display_type"), builtin),
                builtin,
                main: s("spdisplays_main") == "spdisplays_yes",
                resolution,
                pixels: parse_size(s("_spdisplays_pixels")),
                refresh_hz,
                brightness: None,
            });
        }
    }
    list.sort_by_key(|d| !d.main);
    Some(list)
}

/// 「1470 x 956 @ 60.00Hz」拆成（(1470, 956), 60.0）；沒有 @ 的時候更新率 None。
fn parse_resolution(s: &str) -> (Option<(u32, u32)>, Option<f32>) {
    let (size, hz) = match s.split_once('@') {
        Some((a, b)) => (a, b.trim().trim_end_matches("Hz").trim().parse().ok()),
        None => (s, None),
    };
    (parse_size(size), hz)
}

/// 「2940 x 1912」拆成 (2940, 1912)。
fn parse_size(s: &str) -> Option<(u32, u32)> {
    let (w, h) = s.split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().split_whitespace().next()?.parse().ok()?))
}

/// spdisplays_display_type 換成中文種類：「spdisplays_built-in-liquid-retina」→「內建 Liquid Retina」。
fn kind_name(ty: &str, builtin: bool) -> String {
    let t = ty.strip_prefix("spdisplays_").unwrap_or(ty);
    match t {
        "built-in-liquid-retina" => "內建 Liquid Retina".to_string(),
        "built-in-liquid-retina-xdr" => "內建 Liquid Retina XDR".to_string(),
        "built-in-retina" | "retina" if builtin => "內建 Retina".to_string(),
        _ if builtin => "內建螢幕".to_string(),
        _ => "外接螢幕".to_string(),
    }
}

/// DisplayServicesGetBrightness(CGDirectDisplayID, *mut f32) -> i32（0 是成功）。
type GetBrightness = unsafe extern "C" fn(u32, *mut f32) -> i32;

fn display_services() -> Option<GetBrightness> {
    static F: OnceLock<Option<GetBrightness>> = OnceLock::new();
    *F.get_or_init(|| unsafe {
        let h = libc::dlopen(c"/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices".as_ptr(), libc::RTLD_LAZY);
        if h.is_null() {
            return None;
        }
        let f = libc::dlsym(h, c"DisplayServicesGetBrightness".as_ptr());
        (!f.is_null()).then(|| std::mem::transmute::<*mut c_void, GetBrightness>(f))
    })
}

/// 【行為】補上每個螢幕的亮度滑桿值（%，DisplayServices；外接螢幕通常讀不到，是 None）。
pub(crate) fn fill_brightness(list: &mut [DisplayInfo]) {
    let get = display_services();
    for d in list {
        d.brightness = get.and_then(|f| {
            let mut b = -1.0f32;
            (unsafe { f(d.id, &mut b) } == 0 && (0.0..=1.0).contains(&b)).then_some(b * 100.0)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_builtin_display() {
        let json = r#"{"SPDisplaysDataType":[{"spdisplays_ndrvs":[{"_name":"Color LCD","_spdisplays_displayID":"1",
            "_spdisplays_pixels":"2940 x 1912","_spdisplays_resolution":"1470 x 956 @ 60.00Hz",
            "spdisplays_connection_type":"spdisplays_internal","spdisplays_display_type":"spdisplays_built-in-liquid-retina",
            "spdisplays_main":"spdisplays_yes"}]}]}"#;
        let d = &parse(&serde_json::from_str(json).unwrap()).unwrap()[0];
        assert_eq!((d.id, d.builtin, d.main), (1, true, true));
        assert_eq!((d.resolution, d.pixels, d.refresh_hz), (Some((1470, 956)), Some((2940, 1912)), Some(60.0)));
        assert_eq!(d.kind, "內建 Liquid Retina");
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-13 MacBook Air M5：system_profiler 給「Color LCD」、_spdisplays_pixels 2940 x 1912、
//   _spdisplays_resolution「1470 x 956 @ 60.00Hz」、display_type built-in-liquid-retina、displayID "1"（＝CGDirectDisplayID）。
//   DisplayServicesGetBrightness(1)：滑桿 51.6% 讀 0.516、調到最亮讀 1.000。
//   內建 framebuffer 的 IOMFBBrightnessLevel ÷ 65536 同時是 144.4 與 420.0，會跟著亮度變，但 MacBook Air 規格是 500 nits，
//   單位對不上（可能還受原彩、環境光影響），所以沒顯示。另外兩個 IOMobileFramebufferShim 是 external=Yes、值 1.0（沒接螢幕的通道）。
//   外接螢幕沒測過。
// #endregion
