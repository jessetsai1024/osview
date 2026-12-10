//! 核准過的 mockup（CPU 頁）的配色與字型，所有頁面共用；改外觀只改這裡。對應 C# 版 Theme.cs。

use std::sync::OnceLock;

use skia_safe::{font_style, Color, FontMgr, FontStyle, Typeface};

/// 視窗底色。
pub const BACKGROUND: Color = rgb(0x0b0f17);
/// 主要文字。
pub const TEXT: Color = rgb(0xe6edf3);
/// 大標與側欄名稱。
pub const TEXT_STRONG: Color = rgb(0xf0f4f8);
/// 次要文字（欄位名稱、說明）。
pub const TEXT_DIM: Color = rgb(0x9aa4b2);
/// 介於主次之間的文字（副標、數值）。
pub const TEXT_SOFT: Color = rgb(0xc9d3de);
/// 圖表卡片底色；不透明，卡片外光暈才不會從內側透出來。
pub const CARD_FILL: Color = rgb(0x090c13);

/// 效能核心（P-core）主色，也是 CPU 的代表色。
pub const P_CORE: Color = rgb(0x3fd0ff);
/// 節能核心（E-core）主色。
pub const E_CORE: Color = rgb(0xffb347);
/// 記憶體代表色。
pub const MEMORY: Color = rgb(0xb48cff);
/// 磁碟代表色（讀取也用這個）。
pub const DISK: Color = rgb(0x7ee787);
/// 磁碟寫入。
pub const DISK_WRITE: Color = rgb(0xffb347);
/// 網路代表色（接收也用這個）。
pub const NETWORK: Color = rgb(0xff7eb6);
/// 網路傳送。
pub const NETWORK_SEND: Color = rgb(0xffd36b);
/// NPU 代表色。
pub const NPU: Color = rgb(0x5cf2c4);
/// 警告（溫度偏高）。
pub const WARN: Color = rgb(0xffb347);
/// 危險（溫度過高）。
pub const DANGER: Color = rgb(0xff5f4d);
/// 白色（拿來配 with_alpha 畫淡色線條與底）。
pub const WHITE: Color = Color::WHITE;
/// 黑色。
pub const BLACK: Color = Color::BLACK;

/// 側欄寬度（DIP）。
pub const SIDEBAR_WIDTH: f32 = 268.0;

const fn rgb(hex: u32) -> Color {
    Color::from_argb(0xff, (hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// 【行為】依廠商挑 GPU 的代表色：NVIDIA 綠、AMD 紅、其他（Intel 等）藍。
pub fn gpu_color(name: &str) -> Color {
    let n = name.to_ascii_uppercase();
    if n.contains("NVIDIA") { rgb(0x8fd61a) } else if n.contains("AMD") || n.contains("RADEON") { rgb(0xff6b5a) } else { rgb(0x6ea8ff) }
}

/// 【行為】依溫度挑顏色：70 °C 以下用 normal，85 °C 以下用警告色，再高用危險色。
pub fn temp_color(celsius: f32, normal: Color) -> Color {
    if celsius < 70.0 { normal } else if celsius < 85.0 { WARN } else { DANGER }
}

/// 【行為】回傳同色但不透明度改成 alpha（0～1）的顏色。
pub fn with_alpha(c: Color, alpha: f32) -> Color {
    c.with_a((alpha.clamp(0.0, 1.0) * 255.0) as u8)
}

/// 四種字型。Skia 的 draw_str 不做字型後援，所以含中文的字一律用 Ui 系列（微軟正黑體 UI），
/// 純數字用 Mono 系列（Cascadia Mono，沒有時退到 Consolas）。混了中文的字串不要用 Mono。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    /// 含中文的介面文字（一般粗細）。
    Ui,
    /// 含中文的介面文字（粗體）。
    UiBold,
    /// 數字用的等寬字型。
    Mono,
    /// 數字用的等寬字型（半粗）。
    MonoBold,
}

impl Face {
    /// 【行為】取得這種字型的 Typeface（第一次用時載入，之後共用）。
    /// 【執行緒】任何執行緒都可呼叫。
    pub fn typeface(self) -> Typeface {
        static FACES: OnceLock<[Typeface; 4]> = OnceLock::new();
        let faces = FACES.get_or_init(|| {
            let ui = ["Microsoft JhengHei UI", "Microsoft JhengHei", "Segoe UI"];
            let mono = ["Cascadia Mono", "Consolas"];
            [
                load(&ui, font_style::Weight::NORMAL),
                load(&ui, font_style::Weight::BOLD),
                load(&mono, font_style::Weight::NORMAL),
                load(&mono, font_style::Weight::SEMI_BOLD),
            ]
        });
        faces[self as usize].clone()
    }
}

fn load(families: &[&str], weight: font_style::Weight) -> Typeface {
    let mgr = FontMgr::new();
    let style = FontStyle::new(weight, font_style::Width::NORMAL, font_style::Slant::Upright);
    for f in families {
        if let Some(tf) = mgr.match_family_style(f, style)
            && tf.family_name().eq_ignore_ascii_case(f) {
                return tf;
            }
    }
    mgr.match_family_style(families[families.len() - 1], style)
        .or_else(|| mgr.legacy_make_typeface(None, style))
        .expect("系統上找不到任何字型")
}
