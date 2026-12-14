//! 整個內容區（標題列以下）的畫面：背景、左側裝置清單（含迷你即時圖）、右側目前選取的頁面。從 Windows Rust 版移植，
//! 側欄換成 Mac 的十一類：CPU、App 排行、記憶體、記憶體頻寬（讀得到 PMP 時）、磁碟、網路、GPU、Neural Engine、
//! 功耗與散熱、電池（只有筆電有）、連接埠。

use std::sync::Arc;
use std::time::Instant;

use osview_model::{keys, window_seconds_for, Snapshot, ThermalState, ALLOWED_SPEEDS, DEFAULT_SPEED};
use skia_safe::gradient::{shaders, Colors, Gradient, Interpolation};
use skia_safe::{Canvas, Color, Color4f, Paint, Point, Rect, Size, TileMode};

use crate::gfx::{self, face_for, SeriesStyle, TextAlign};
use crate::pagekit::ellipsize;
use crate::pages;
use crate::smoother::DisplaySmoother;
use crate::theme::{self, with_alpha, Face};
use crate::format;

const ITEM_HEIGHT: f32 = 56.0;
/// 項目太多放不下時，每項最矮縮到這個高度（只剩名稱與第二行）。
const MIN_ITEM_HEIGHT: f32 = 38.0;
/// 每項高度低於這個值時不畫第三行（數值）。
const THREE_LINE_HEIGHT: f32 = 52.0;
const ITEM_GAP: f32 = 4.0;
const LIST_TOP: f32 = 14.0;
const LIST_PAD_X: f32 = 10.0;

/// 頁面種類；與 PageRef::id 一起決定是哪一頁。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageKind {
    /// CPU 頁。
    Cpu,
    /// App 排行頁（有兩次讀值之後）。
    Apps,
    /// 記憶體頁。
    Memory,
    /// 記憶體頻寬頁（讀得到 PMP 時）。
    Bandwidth,
    /// 某顆磁碟，id 是磁碟編號。
    Disk,
    /// 某張網卡，id 是 BSD 名稱（例如 en0）。
    Network,
    /// GPU 頁（Apple 晶片只有一顆內建 GPU）。
    Gpu,
    /// Neural Engine 頁。
    Ane,
    /// 功耗與散熱頁。
    Power,
    /// 電池頁（只有筆電有）。
    Battery,
    /// 連接埠頁（讀得到 IOPort 時）。
    Ports,
}

/// 指向某一頁：種類加識別字（磁碟是編號字串，網卡是 BSD 名稱，其他為空字串）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageRef {
    pub kind: PageKind,
    pub id: String,
}

impl PageRef {
    /// 【行為】建一個指向某種頁面的參照。
    pub fn new(kind: PageKind, id: impl Into<String>) -> Self { Self { kind, id: id.into() } }
}

struct SideItem {
    page: PageRef,
    name: String,
    sub: String,
    value: String,
    color: Color,
    history: Option<Vec<f32>>,
    max: f32,
    /// 第三行要用的警示色（例如熱狀態偏熱時）；None 用一般的淡色。兩行模式看不到第三行時，改在名稱右邊畫一個這個顏色的小點。
    alert: Option<Color>,
}

/// 【職責】整個內容區（標題列以下）的畫面：背景、左側裝置清單（含迷你即時圖）、右側目前選取的頁面；
///   也負責側欄的點擊判定與鍵盤切頁。
/// 【生命週期】主視窗與 --dump 各建一個；selected 會跨影格保留。
/// 【執行緒】只在繪圖執行緒上用。
/// 【設計備註】側欄項目每一影格依快照重建（磁碟、網卡數量會變），點擊判定用上一影格畫出來的位置。
pub struct Dashboard {
    hit_rects: Vec<(Rect, PageRef)>,
    hover: Option<Point>,
    smoother: DisplaySmoother,
    epoch: Instant,
    view_source: Option<Arc<Snapshot>>,
    view: Option<Snapshot>,
    view_speed: u32,
    /// 目前選取的頁面；指向已不存在的裝置時，畫面會自動退回 CPU 頁。
    pub selected: PageRef,
    /// 曲線前進速度（倍數，ALLOWED_SPEEDS 之一）：曲線涵蓋 60 ÷ 倍數 秒，與取樣頻率無關。
    /// 下一個影格生效，已收集的歷史不受影響。不在允許清單裡的值會被當成預設值。
    pub speed: u32,
}

impl Default for Dashboard {
    fn default() -> Self { Self::new() }
}

impl Dashboard {
    /// 【行為】建立一個選在 CPU 頁、預設前進速度的畫面。
    pub fn new() -> Self {
        Self {
            hit_rects: Vec::new(),
            hover: None,
            smoother: DisplaySmoother::default(),
            epoch: Instant::now(),
            view_source: None,
            view: None,
            view_speed: 0,
            selected: PageRef::new(PageKind::Cpu, ""),
            speed: DEFAULT_SPEED,
        }
    }

    /// 【行為】畫一整個影格。size 是內容區大小（DIP）；snapshot 為 None 時畫「正在收集資料」。
    ///   now 用來算曲線平滑捲動的位移（以快照的取樣間隔為單位）與動畫時間；曲線固定比快照時間晚一個取樣間隔，
    ///   所以快照晚到不到一個間隔時捲動不會停頓。畫面上的數字與 CPU 核心外框亮度是平滑後的顯示值
    ///   （約 0.5 秒追上取樣值），曲線是真實取樣值；所以每個影格都要呼叫一次，平滑才會照時間前進。
    pub fn draw(&mut self, c: &Canvas, size: Size, snapshot: Option<&Arc<Snapshot>>, now: Instant) {
        let time = now.saturating_duration_since(self.epoch).as_secs_f64();
        let s = snapshot.map(|src| {
            let speed = if ALLOWED_SPEEDS.contains(&self.speed) { self.speed } else { DEFAULT_SPEED };
            let same = self.view_source.as_ref().is_some_and(|v| Arc::ptr_eq(v, src));
            if !same || speed != self.view_speed {
                self.view = Some(src.with_view(window_seconds_for(speed)));
                self.view_source = Some(src.clone());
                self.view_speed = speed;
            }
            self.smoother.apply(self.view.as_ref().unwrap(), time)
        });

        let accent = accent_of(&self.selected);
        draw_background(c, size, accent);
        let Some(s) = s else {
            gfx::text(c, "正在收集資料…", size.width / 2.0, size.height / 2.0 - 12.0, 16.0, theme::TEXT_DIM, Face::Ui, TextAlign::Center);
            return;
        };

        // 曲線固定晚一個取樣間隔顯示：資料晚到時曲線照樣等速前進，不會停住再跳一格；最新一點先在右緣外，一個間隔內滑進來
        let since = now.saturating_duration_since(s.time).as_secs_f64();
        let frac = ((since * s.samples_per_second as f64) - 1.0).clamp(-1.0, 1.0) as f32;
        let items = build_items(&s);
        if !items.iter().any(|i| i.page == self.selected) { self.selected = PageRef::new(PageKind::Cpu, ""); }
        self.draw_sidebar(c, size, &items, frac);

        let area = Rect::new(theme::SIDEBAR_WIDTH + 28.0, 22.0, size.width - 28.0, size.height - 22.0);
        c.save();
        c.clip_rect(Rect::new(theme::SIDEBAR_WIDTH, 0.0, size.width, size.height), None, None);
        self.draw_page(c, area, &s, frac, time);
        c.restore();
    }

    /// 【行為】回傳點在側欄哪一項上；不在任何一項上時回傳 None。用的是上一影格的位置。
    pub fn hit_test(&self, p: Point) -> Option<PageRef> {
        self.hit_rects.iter().find(|(r, _)| gfx::contains(*r, p)).map(|(_, page)| page.clone())
    }

    /// 【行為】記下滑鼠位置給懸停效果用；離開內容區時傳 None。
    pub fn set_hover(&mut self, p: Option<Point>) { self.hover = p; }

    /// 【行為】依側欄順序往上（delta 為負）或往下切換選取頁；到頭時停住不循環。
    pub fn step(&mut self, delta: i32) {
        if self.hit_rects.is_empty() { return; }
        let i = self.hit_rects.iter().position(|(_, p)| *p == self.selected).unwrap_or(0) as i32;
        let i = (i + delta).clamp(0, self.hit_rects.len() as i32 - 1) as usize;
        self.selected = self.hit_rects[i].1.clone();
    }

    fn draw_page(&self, c: &Canvas, a: Rect, s: &Snapshot, frac: f32, time: f64) {
        let id = &self.selected.id;
        match self.selected.kind {
            PageKind::Cpu => pages::cpu::draw(c, a, s, frac),
            PageKind::Apps => {
                if let Some(apps) = &s.apps { pages::apps::draw(c, a, s, apps) }
            }
            PageKind::Memory => pages::memory::draw(c, a, s, frac),
            PageKind::Bandwidth => {
                if let Some(b) = &s.bandwidth { pages::bandwidth::draw(c, a, s, b, frac) }
            }
            PageKind::Disk => {
                if let Some(d) = s.disks.iter().find(|d| d.index.to_string() == *id) { pages::disk::draw(c, a, s, d, frac) }
            }
            PageKind::Network => {
                if let Some(n) = s.nics.iter().find(|n| n.key == *id) { pages::network::draw(c, a, s, n, frac) }
            }
            PageKind::Gpu => {
                if let Some(g) = &s.gpu { pages::gpu::draw(c, a, s, g, frac) }
            }
            PageKind::Ane => {
                if let Some(n) = &s.ane { pages::ane::draw(c, a, s, n, frac, time) }
            }
            PageKind::Power => pages::power::draw(c, a, s, frac),
            PageKind::Battery => {
                if let Some(b) = &s.battery { pages::battery::draw(c, a, s, b, frac) }
            }
            PageKind::Ports => pages::ports::draw(c, a, s),
        }
    }

    fn draw_sidebar(&mut self, c: &Canvas, size: Size, items: &[SideItem], frac: f32) {
        let mut p = Paint::default();
        p.set_color(with_alpha(theme::WHITE, 0.025));
        c.draw_rect(Rect::new(0.0, 0.0, theme::SIDEBAR_WIDTH, size.height), &p);
        p.set_color(with_alpha(theme::WHITE, 0.05));
        p.set_stroke_width(1.0);
        c.draw_line((theme::SIDEBAR_WIDTH - 0.5, 0.0), (theme::SIDEBAR_WIDTH - 0.5, size.height), &p);

        self.hit_rects.clear();
        // 項目太多時（例如多張網卡、多顆磁碟）一起變矮，讓全部塞進視窗高度；側欄不能捲動
        let n = items.len().max(1) as f32;
        let item_h = ((size.height - LIST_TOP - 8.0) / n - ITEM_GAP).clamp(MIN_ITEM_HEIGHT, ITEM_HEIGHT);
        let three_lines = item_h >= THREE_LINE_HEIGHT;
        let mut y = LIST_TOP;
        for it in items {
            let r = Rect::new(LIST_PAD_X, y, theme::SIDEBAR_WIDTH - LIST_PAD_X, y + item_h);
            self.hit_rects.push((r, it.page.clone()));
            if it.page == self.selected {
                gfx::fill_round(c, r, 10.0, with_alpha(it.color, 0.10));
                c.save();
                gfx::clip_round(c, r, 10.0);
                let mut bar = Paint::default();
                bar.set_color(it.color);
                c.draw_rect(Rect::new(r.left, r.top, r.left + 3.0, r.bottom), &bar);
                c.restore();
            } else if self.hover.is_some_and(|h| gfx::contains(r, h)) {
                gfx::fill_round(c, r, 10.0, with_alpha(theme::WHITE, 0.05));
            }

            let spark = Rect::new(r.left + 12.0, r.top + 8.0, r.left + 12.0 + 64.0, r.bottom - 8.0);
            gfx::fill_round(c, spark, 4.0, with_alpha(theme::BLACK, 0.35));
            gfx::stroke_round(c, spark, 4.0, with_alpha(it.color, 0.35), 1.0);
            gfx::series(c, spark.with_inset((1.0, 1.0)), it.history.as_deref(), it.max, it.color, frac,
                SeriesStyle { fill: true, glow: false, dashed: false, width: 1.3 });

            let tx = spark.right + 12.0;
            let tw = r.right - 8.0 - tx;
            // 兩行模式時名稱與第二行一起往中間靠
            let ty = if three_lines { r.top + 4.0 } else { r.top + (item_h - 36.0) / 2.0 };
            gfx::text(c, &ellipsize(&it.name, 15.0, Face::Ui, tw), tx, ty, 15.0, theme::TEXT_STRONG, Face::Ui, TextAlign::Left);
            let (sub, sub_face) = fit_line(&it.sub, 12.0, tw);
            gfx::text(c, &sub, tx, ty + 20.0, 12.0, theme::TEXT_DIM, sub_face, TextAlign::Left);
            if three_lines && !it.value.is_empty() {
                let (value, vf) = fit_line(&it.value, 12.0, tw);
                gfx::text(c, &value, tx, r.top + 39.0, 12.0, it.alert.unwrap_or(theme::TEXT_SOFT), vf, TextAlign::Left);
            } else if let Some(color) = it.alert {
                let mut dot = Paint::default();
                dot.set_anti_alias(true);
                dot.set_color(color);
                c.draw_circle((r.right - 14.0, ty + 9.0), 4.0, &dot);
            }
            y += item_h + ITEM_GAP;
        }
    }
}

fn hist(s: &Snapshot, key: &str) -> Option<Vec<f32>> { s.history(key).map(<[f32]>::to_vec) }

/// 【行為】依快照列出側欄上的所有頁面，順序同側欄：CPU、App 排行、記憶體、記憶體頻寬、各顆磁碟、各張網卡、GPU、
///   Neural Engine、功耗與散熱、電池、連接埠。App 排行、記憶體頻寬、GPU、Neural Engine、連接埠讀不到時、沒有電池時不列。給 --dump 決定要畫哪幾頁用。
pub fn page_list(s: &Snapshot) -> Vec<PageRef> {
    build_items(s).into_iter().map(|i| i.page).collect()
}

fn build_items(s: &Snapshot) -> Vec<SideItem> {
    let mut list = vec![
        SideItem {
            page: PageRef::new(PageKind::Cpu, ""),
            name: "CPU".into(),
            // 效能核心叢集整段閒置（0）時改顯示節能核心的時脈；兩個都閒置時顯示「閒置」
            sub: format!("{:.0}%　{}", s.cpu.total, format::cluster_clock(
                s.cpu.p_cluster_mhz.filter(|m| *m > 0.0).or(s.cpu.e_cluster_mhz.filter(|m| *m > 0.0)).or(s.cpu.p_cluster_mhz))),
            // 熱狀態不是「正常」或正在降頻時第三行前面加上警示，例如「偏熱・降頻至 93%・96.2 °C」
            value: {
                let mut parts = Vec::new();
                if s.power.thermal != ThermalState::Nominal { parts.push(pages::power::thermal_name(s.power.thermal).to_string()); }
                if let Some(k) = s.cpu.throttle { parts.push(format!("降頻至 {:.0}%", k * 100.0)); }
                if let Some(t) = s.cpu.p_temp { parts.push(format!("{:.1} °C", t.avg)); }
                parts.join("・")
            },
            color: theme::P_CORE,
            history: hist(s, keys::CPU_TOTAL),
            max: 100.0,
            alert: thermal_alert(s).or_else(|| s.cpu.throttle.map(|_| theme::WARN)),
        },
    ];
    if let Some(a) = &s.apps {
        let h = hist(s, keys::APPS_ENERGY);
        let peak = h.as_ref().map_or(0.0, |v| v.iter().filter(|x| !x.is_nan()).fold(0.0f32, |m, &x| m.max(x)));
        let sub = a.apps.first().map_or(String::new(), |t| format!("{}　{}", t.name, pages::apps::energy_text(t.energy_w)));
        list.push(SideItem { alert: None, page: PageRef::new(PageKind::Apps, ""), name: "App 排行".into(), sub,
            // 有 App 在擋睡眠時第三行改成提醒
            value: match s.sleep_blockers.first() {
                Some(b) => format!("{} 在阻止睡眠", b.app),
                None => format!("CPU 能耗合計 {}", pages::apps::energy_text(a.energy_total_w)),
            },
            color: pages::apps::COLOR, history: h, max: format::nice_max(peak as f64 * 1.1, 1.0) as f32 });
    }
    list.extend([
        SideItem {
            page: PageRef::new(PageKind::Memory, ""),
            name: "記憶體".into(),
            sub: format!("{} / {} GB", format::gb(s.memory.used()), format::gb(s.memory.total)),
            value: format!("({:.0}%)　壓力 {}", s.memory.percent(), pages::memory::pressure_name(s.memory.pressure)),
            color: theme::MEMORY,
            history: hist(s, keys::MEMORY_PERCENT),
            max: 100.0,
            alert: None,
        },
    ]);
    if let Some(b) = &s.bandwidth {
        let h = hist(s, keys::BW_TOTAL);
        let max = pages::bandwidth::scale(&[h.as_deref()], 10.0);
        // 讀、寫低於最小一檔（4 GB/s）時不準，這時只顯示總量
        let value = match (b.read_gbps, b.write_gbps) {
            (Some(r), Some(w)) if r >= 4.0 || w >= 4.0 => format!("讀 {r:.1}　寫 {w:.1} GB/s"),
            _ => "流量很少".to_string(),
        };
        list.push(SideItem { alert: None, page: PageRef::new(PageKind::Bandwidth, ""), name: "記憶體頻寬".into(),
            sub: format!("DRAM {}", pages::bandwidth::value_text(b.total_gbps, b.total_clipped, 4.0)), value, color: theme::MEMORY, history: h, max });
    }
    for d in &s.disks {
        let sub = if d.model.is_empty() { pages::disk::kind_text(d) } else { d.model.clone() };
        list.push(SideItem { alert: None, page: PageRef::new(PageKind::Disk, d.index.to_string()), name: format!("磁碟 {}", d.index), sub,
            // 這顆是 Time Machine 目的地而且正在備份時，第三行改成備份進度
            value: match s.time_machine.as_ref().filter(|t| t.running && t.disk_index == Some(d.index)) {
                // 側欄很窄，只放百分比（tm_text 的階段名稱太長會把數字擠掉）
                Some(t) => t.percent.map_or("Time Machine 備份中".to_string(), |p| format!("Time Machine {p:.0}%")),
                None => format!("讀 {}　寫 {}", format::rate(d.read_bps), format::rate(d.write_bps)),
            },
            color: theme::DISK, history: hist(s, &keys::disk_active(d.index)), max: 100.0 });
    }
    for n in &s.nics {
        let recv = s.history(&keys::nic_recv(&n.key));
        let send = s.history(&keys::nic_send(&n.key));
        // 迷你圖畫收送較大者，刻度跟著整條歷史的峰值走
        let both: Option<Vec<f32>> = match (recv, send) {
            (None, None) => None,
            (Some(a), None) | (None, Some(a)) => Some(a.to_vec()),
            (Some(a), Some(b)) => Some(a.iter().zip(b).map(|(&x, &y)| if x.is_nan() { y } else if y.is_nan() { x } else { x.max(y) }).collect()),
        };
        let peak = both.as_ref().map_or(0.0, |v| v.iter().filter(|x| !x.is_nan()).fold(0.0f32, |m, &x| m.max(x)));
        let max = (format::nice_max(peak as f64 * 8.0, 100_000.0) / 8.0) as f32;
        list.push(SideItem { alert: None, page: PageRef::new(PageKind::Network, n.key.clone()), name: pages::network::kind_name(n).into(),
            // Wi-Fi 的第二行改成訊號強度，例如「en0　-30 dBm（極佳）」
            sub: match &n.wifi {
                Some(w) => format!("{}　{} dBm（{}）", n.key, w.rssi_dbm, w.quality()),
                None => format!("{}　{}", pages::network::display_name(&n.name), n.key),
            },
            value: format!("送 {}　收 {}", format::bits(n.send_bps), format::bits(n.recv_bps)),
            color: theme::NETWORK, history: both, max });
    }
    if let Some(g) = &s.gpu {
        let value = match g.temp { Some(t) => format!("{:.0}%　{:.1} °C", g.usage, t.avg), None => format!("{:.0}%", g.usage) };
        list.push(SideItem { alert: None, page: PageRef::new(PageKind::Gpu, ""), name: "GPU".into(), sub: pages::gpu::chip_text(s),
            value, color: theme::GPU, history: hist(s, keys::GPU_USAGE), max: 100.0 });
    }
    if let Some(a) = &s.ane {
        let h = hist(s, keys::ANE_ACTIVITY);
        let max = pages::ane::scale(a, h.as_deref());
        // 有媒體引擎時第二行改成它的摘要（例如「解碼 47%」），晶片名稱在頁面標題已經有了
        let sub = s.media.as_ref().map_or_else(|| s.static_info.cpu.name.clone(), pages::ane::media_summary);
        list.push(SideItem { alert: None, page: PageRef::new(PageKind::Ane, ""), name: "Neural Engine".into(), sub,
            value: format!("{}（{}）", a.text(), if a.busy() { "運作中" } else { "閒置" }),
            color: theme::NPU, history: h, max });
    }
    let p = &s.power;
    let h = hist(s, keys::POWER_SYSTEM);
    let max = pages::power::watt_scale(h.as_deref());
    list.push(SideItem { page: PageRef::new(PageKind::Power, ""), name: "功耗與散熱".into(), sub: format!("整機 {}", format::watts(p.system_w)),
        // 有風扇的機型平常顯示轉速；熱狀態不是「正常」時兩個都顯示，例如「偏熱・風扇 4200 rpm」（待 M4 驗證）
        value: match p.fan_rpm {
            Some(r) if p.thermal != ThermalState::Nominal => format!("{}・風扇 {r:.0} rpm", pages::power::thermal_name(p.thermal)),
            Some(r) => format!("風扇 {r:.0} rpm"),
            None => pages::power::thermal_name(p.thermal).to_string(),
        },
        color: theme::POWER, history: h, max, alert: thermal_alert(s) });
    if let Some(b) = &s.battery {
        let (label, time) = pages::battery::time_text(b);
        let value = if b.minutes_to_empty.is_some() || b.minutes_to_full.is_some() { format!("{label} {time}") } else { pages::battery::power_text(b) };
        list.push(SideItem { alert: None, page: PageRef::new(PageKind::Battery, ""), name: "電池".into(),
            sub: format!("{:.0}%　{}", b.percent, pages::battery::state_name(b.state)), value,
            color: theme::BATTERY, history: hist(s, keys::BATTERY_PERCENT), max: 100.0 });
    }
    let bt = s.bluetooth.as_deref().unwrap_or(&[]);
    if !s.ports.is_empty() || !bt.is_empty() {
        let connected = s.ports.iter().filter(|p| p.connected).count();
        // 第三行：插著的裝置與充電器、藍牙裝置的最低電量，例如「MagSafe 3 充電・iPhone・AirPods 89%」
        let mut what: Vec<String> = s.ports.iter().filter(|p| p.power_in.is_some()).map(|p| format!("{} 充電", pages::ports::port_title(p))).collect();
        what.extend(s.ports.iter().flat_map(|p| p.devices.iter().map(|d| d.name.clone())));
        what.extend(bt.iter().map(|d| match d.batteries.iter().map(|b| b.percent).reduce(f32::min) {
            Some(low) => format!("{} {low:.0}%", d.kind),
            None => d.kind.clone(),
        }));
        let h = hist(s, keys::PORTS_OUT);
        let peak = h.as_ref().map_or(0.0, |v| v.iter().filter(|x| !x.is_nan()).fold(0.0f32, |m, &x| m.max(x)));
        // 有程式在用麥克風或相機時，第三行改成提示並亮警告色
        let capture = s.av.as_ref().filter(|v| v.capturing()).map(|v| match v.mic_apps.first() {
            Some(app) => format!("麥克風使用中：{app}"),
            None => "相機使用中".to_string(),
        });
        list.push(SideItem { alert: capture.as_ref().map(|_| theme::WARN), page: PageRef::new(PageKind::Ports, ""), name: "連接埠".into(),
            sub: format!("已連接 {connected}／{}", s.ports.len()),
            value: capture.unwrap_or_else(|| if what.is_empty() { "沒有接東西".to_string() } else { what.join("・") }),
            color: pages::ports::COLOR, history: h, max: format::nice_max(peak as f64 * 1.2, 5.0) as f32 });
    }
    list
}

// 熱狀態不是「正常」時回傳它的警示色，給 CPU 與功耗兩格側欄用。
fn thermal_alert(s: &Snapshot) -> Option<Color> {
    (s.power.thermal != ThermalState::Nominal).then(|| pages::power::thermal_color(s.power.thermal))
}

fn accent_of(p: &PageRef) -> Color {
    match p.kind {
        PageKind::Memory | PageKind::Bandwidth => theme::MEMORY,
        PageKind::Disk => theme::DISK,
        PageKind::Network => theme::NETWORK,
        PageKind::Ane => theme::NPU,
        PageKind::Gpu => theme::GPU,
        PageKind::Power => theme::POWER,
        PageKind::Battery => theme::BATTERY,
        PageKind::Ports => pages::ports::COLOR,
        PageKind::Cpu => theme::P_CORE,
        PageKind::Apps => pages::apps::COLOR,
    }
}

fn draw_background(c: &Canvas, size: Size, accent: Color) {
    c.clear(theme::BACKGROUND);
    // 右上角帶目前頁面代表色的光暈、左下角淡淡的青色，仿 mockup 的兩個 radial-gradient
    let full = Rect::from_wh(size.width, size.height);
    for (center, radius, color, alpha) in [
        ((size.width * 0.85, -size.height * 0.1), size.width * 0.6, accent, 0.13),
        ((size.width * 0.1, size.height * 1.1), size.width * 0.45, theme::P_CORE, 0.06),
    ] {
        let colors = [Color4f::from(with_alpha(color, alpha)), Color4f::from(with_alpha(color, 0.0))];
        let grad = Gradient::new(Colors::new(&colors, None, TileMode::Clamp, None), Interpolation::default());
        if let Some(sh) = shaders::radial_gradient((center, radius), &grad, None) {
            let mut p = Paint::default();
            p.set_shader(sh);
            c.draw_rect(full, &p);
        }
    }
}

/// 側欄一行放不下時依序退讓，回傳要畫的字與字型：
/// 1. 全形空白（項目之間的分隔）換成半形空白；
/// 2. 速率單位縮短（「453 KB/s」→「453K」、「74 Kbps」→「74K」），數字比單位重要；
/// 3. 只縮第一段（例如很長的 App 名稱），後面的數字保留；
/// 4. 還是放不下就整行加「…」。
fn fit_line(text: &str, size: f32, max_w: f32) -> (String, Face) {
    let fits = |t: &str| gfx::measure(t, size, face_for(t, false)) <= max_w;
    if fits(text) {
        return (text.to_string(), face_for(text, false));
    }
    let narrow = text.replace('　', " ");
    let compact = compact_units(&narrow);
    for t in [&narrow, &compact] {
        if fits(t) {
            return (t.clone(), face_for(t, false));
        }
    }
    if let Some((head, tail)) = text.split_once('　') {
        let tail = format!(" {}", compact_units(tail));
        let face = face_for(text, false);
        let room = max_w - gfx::measure(&tail, size, face);
        if room > max_w * 0.35 {
            let t = format!("{}{tail}", ellipsize(head, size, face, room));
            return (t, face);
        }
    }
    let face = face_for(&compact, false);
    (ellipsize(&compact, size, face, max_w), face)
}

/// 「453 KB/s」→「453K」、「8.4 MB/s」→「8.4M」、「134 Kbps」→「134K」、「1.2 Gbps」→「1.2G」；其他字不動。
fn compact_units(s: &str) -> String {
    [(" KB/s", "K"), (" MB/s", "M"), (" GB/s", "G"), (" Kbps", "K"), (" Mbps", "M"), (" Gbps", "G")]
        .iter()
        .fold(s.to_string(), |acc, (from, to)| acc.replace(from, to))
}

#[cfg(test)]
mod fit_tests {
    use super::compact_units;

    #[test]
    fn compact_units_keeps_numbers() {
        assert_eq!(compact_units("讀 453 KB/s 寫 12.5 MB/s"), "讀 453K 寫 12.5M");
        assert_eq!(compact_units("送 134 Kbps 收 1.2 Gbps"), "送 134K 收 1.2G");
        assert_eq!(compact_units("整機 7.1 W"), "整機 7.1 W");
    }
}
