//! 主視窗：Win32 無框視窗（自繪標題列）＋獨立的繪圖執行緒。對應 C# 版 MainWindow.xaml(.cs)。
//! 視窗執行緒只處理訊息、把滑鼠鍵盤事件丟進共用狀態；繪圖執行緒依設定的畫面更新率（預設 30 fps）讀共用狀態、畫圖、送出畫面，
//! 所以拖曳或縮放視窗（Windows 的強制回圈）時曲線照樣在動。

use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use osview_core::{cpu_temp_status, Sampler, TempStatus};
use osview_render::Dashboard;
use skia_safe::{Point, Size};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, ScreenToClient, ValidateRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_DOWN, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gpu::Gpu;
use crate::settings::Settings;
use crate::titlebar::{self, Layout, Target};

const MIN_W: f32 = 1360.0;
const MIN_H: f32 = 760.0;
const RESIZE_BORDER: f32 = 6.0;
const TOOLTIP_DELAY: Duration = Duration::from_millis(600);
// windows 0.62 的 WindowsAndMessaging 沒有這個常數
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone, Copy, Debug)]
enum Input {
    Down(Point),
    Up(Point),
    Key(u16),
}

// 視窗執行緒與繪圖執行緒共用的狀態；座標一律是 DIP
struct Shared {
    client_px: (u32, u32),
    dpi: u32,
    maximized: bool,
    minimized: bool,
    mouse: Option<Point>,
    inputs: Vec<Input>,
    quit: bool,
}

struct App {
    shared: Mutex<Shared>,
    render_done: Mutex<Option<mpsc::Receiver<()>>>,
}

static APP: OnceLock<Arc<App>> = OnceLock::new();

/// 【行為】建立主視窗並跑訊息回圈，直到視窗關閉才回傳。取樣器與設定由呼叫端給；視窗關閉前會停掉繪圖執行緒。
/// 【何時能呼叫】一個行程只能呼叫一次，而且要在主執行緒。
/// 【會失敗】建視窗或建 D3D12 繪圖環境失敗時回傳 Err（字串說明哪一步）。
pub fn run(sampler: Arc<Sampler>, settings: Settings) -> Result<(), String> {
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class = w!("OSViewWindow");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: load_icon(instance.into(), GetSystemMetrics(SM_CXICON)),
            hIconSm: load_icon(instance.into(), GetSystemMetrics(SM_CXSMICON)),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let app = Arc::new(App {
            shared: Mutex::new(Shared { client_px: (1, 1), dpi: 96, maximized: false, minimized: false, mouse: None, inputs: Vec::new(), quit: false }),
            render_done: Mutex::new(None),
        });
        let _ = APP.set(app.clone());

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0), class, w!("OSView 系統監看"), WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT, CW_USEDEFAULT, 1360, 840, None, None, Some(instance.into()), None,
        ).map_err(|e| format!("CreateWindowExW：{e}"))?;

        // 依視窗所在螢幕的 DPI 換算 1360 × 840 DIP，置中在工作區
        let dpi = GetDpiForWindow(hwnd).max(96);
        let scale = dpi as f32 / 96.0;
        let (w, h) = ((1360.0 * scale) as i32, (840.0 * scale) as i32);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
        let wa = mi.rcWork;
        let x = wa.left + ((wa.right - wa.left) - w).max(0) / 2;
        let y = wa.top + ((wa.bottom - wa.top) - h).max(0) / 2;
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_FRAMECHANGED);
        apply_dwm_style(hwnd);
        {
            let mut s = app.shared.lock().unwrap();
            s.dpi = dpi;
            s.client_px = client_size(hwnd);
        }

        let (w_px, h_px) = client_size(hwnd);
        let (tx, rx) = mpsc::channel();
        let (init_tx, init_rx) = mpsc::channel::<Result<(), String>>();
        *app.render_done.lock().unwrap() = Some(rx);
        let hwnd_raw = hwnd.0 as isize;
        let app_r = app.clone();
        // Skia 的 DirectContext 不能跨執行緒傳遞，所以 D3D12 與 Skia 都在繪圖執行緒裡建
        thread::Builder::new()
            .name("OSView render".into())
            .spawn(move || {
                let hwnd = HWND(hwnd_raw as _);
                match Gpu::new(hwnd, w_px, h_px) {
                    Ok(gpu) => {
                        let _ = init_tx.send(Ok(()));
                        render_loop(hwnd, &app_r, gpu, sampler, settings);
                    }
                    Err(e) => { let _ = init_tx.send(Err(e)); }
                }
                let _ = tx.send(());
            })
            .map_err(|e| e.to_string())?;
        init_rx.recv().map_err(|e| e.to_string())??;

        let _ = ShowWindow(hwnd, SW_SHOW);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

// 讀 exe 裡的圖示資源（osview.rc 的 1 號）並挑最接近 size 像素的那張；沒有資源時回傳空的，視窗改用系統預設圖示
fn load_icon(instance: windows::Win32::Foundation::HINSTANCE, size: i32) -> HICON {
    let name = windows::core::PCWSTR(1 as _);
    unsafe { LoadImageW(Some(instance), name, IMAGE_ICON, size, size, LR_DEFAULTCOLOR) }.map(|h| HICON(h.0)).unwrap_or_default()
}

fn client_size(hwnd: HWND) -> (u32, u32) {
    let mut r = RECT::default();
    unsafe { let _ = GetClientRect(hwnd, &mut r); }
    ((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32)
}

fn apply_dwm_style(hwnd: HWND) {
    // 深色、圓角、邊框色 #192633（COLORREF 是 0x00BBGGRR），同 C# 版；上緣延伸 1 像素讓 DWM 保留陰影
    let dark: i32 = 1;
    let round: i32 = 2;
    let border: u32 = 0x0033_2619;
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(20), &dark as *const _ as _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(33), &round as *const _ as _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(34), &border as *const _ as _, 4);
        let _ = DwmExtendFrameIntoClientArea(hwnd, &MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 1, cyBottomHeight: 0 });
    }
}

fn lparam_point(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

fn to_dip(px: (i32, i32), dpi: u32) -> Point {
    let s = 96.0 / dpi as f32;
    Point::new(px.0 as f32 * s, px.1 as f32 * s)
}

thread_local! {
    // 視窗執行緒判斷「標題列哪裡可拖曳」用的版面快取（依寬度）
    static LAYOUT: std::cell::RefCell<Layout> = std::cell::RefCell::new(Layout::default());
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(app) = APP.get() else { return unsafe { DefWindowProcW(hwnd, msg, wp, lp) } };
    match msg {
        WM_NCCALCSIZE if wp.0 != 0 => {
            // 整個視窗都當工作區（自繪標題列）；最大化時視窗會超出螢幕一圈邊框寬，往內縮回來
            if unsafe { IsZoomed(hwnd) }.as_bool() {
                let params = unsafe { &mut *(lp.0 as *mut NCCALCSIZE_PARAMS) };
                let dpi = unsafe { GetDpiForWindow(hwnd) };
                let frame = unsafe { GetSystemMetricsForDpi(SM_CXFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) };
                let r = &mut params.rgrc[0];
                r.left += frame;
                r.top += frame;
                r.right -= frame;
                r.bottom -= frame;
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let (sx, sy) = lparam_point(lp);
            let mut pt = POINT { x: sx, y: sy };
            unsafe { let _ = ScreenToClient(hwnd, &mut pt); }
            let s = app.shared.lock().unwrap();
            let (dpi, (cw, ch), maximized) = (s.dpi, s.client_px, s.maximized);
            drop(s);
            let p = to_dip((pt.x, pt.y), dpi);
            let (w, h) = (cw as f32 * 96.0 / dpi as f32, ch as f32 * 96.0 / dpi as f32);
            if !maximized {
                let b = RESIZE_BORDER;
                let (l, r, t, bt) = (p.x < b, p.x >= w - b, p.y < b, p.y >= h - b);
                let code = match (l, r, t, bt) {
                    (true, _, true, _) => HTTOPLEFT,
                    (_, true, true, _) => HTTOPRIGHT,
                    (true, _, _, true) => HTBOTTOMLEFT,
                    (_, true, _, true) => HTBOTTOMRIGHT,
                    (true, _, _, _) => HTLEFT,
                    (_, true, _, _) => HTRIGHT,
                    (_, _, true, _) => HTTOP,
                    (_, _, _, true) => HTBOTTOM,
                    _ => HTNOWHERE,
                };
                if code != HTNOWHERE { return LRESULT(code as isize); }
            }
            if p.y < titlebar::HEIGHT {
                let hit = LAYOUT.with(|l| {
                    let mut l = l.borrow_mut();
                    if (l.width - w).abs() > 0.1 { *l = Layout::new(w); }
                    l.hit(p)
                });
                return LRESULT(if hit.is_some() { HTCLIENT } else { HTCAPTION } as isize);
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_GETMINMAXINFO => {
            let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
            let info = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
            info.ptMinTrackSize = POINT { x: (MIN_W * dpi as f32 / 96.0) as i32, y: (MIN_H * dpi as f32 / 96.0) as i32 };
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let suggested = unsafe { &*(lp.0 as *const RECT) };
            app.shared.lock().unwrap().dpi = (wp.0 & 0xFFFF) as u32;
            unsafe {
                let _ = SetWindowPos(hwnd, None, suggested.left, suggested.top, suggested.right - suggested.left,
                    suggested.bottom - suggested.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let mut s = app.shared.lock().unwrap();
            s.client_px = ((lp.0 & 0xFFFF).max(1) as u32, ((lp.0 >> 16) & 0xFFFF).max(1) as u32);
            s.maximized = wp.0 as u32 == SIZE_MAXIMIZED;
            s.minimized = wp.0 as u32 == SIZE_MINIMIZED;
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            unsafe { let _ = TrackMouseEvent(&mut tme); }
            let mut s = app.shared.lock().unwrap();
            s.mouse = Some(to_dip(lparam_point(lp), s.dpi));
            LRESULT(0)
        }
        WM_MOUSELEAVE | WM_NCMOUSEMOVE => {
            app.shared.lock().unwrap().mouse = None;
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP => {
            unsafe { if msg == WM_LBUTTONDOWN { SetCapture(hwnd); } else { let _ = ReleaseCapture(); } }
            let mut s = app.shared.lock().unwrap();
            let p = to_dip(lparam_point(lp), s.dpi);
            s.inputs.push(if msg == WM_LBUTTONDOWN { Input::Down(p) } else { Input::Up(p) });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wp.0 as u16;
            if vk == VK_UP.0 || vk == VK_DOWN.0 { app.shared.lock().unwrap().inputs.push(Input::Key(vk)); }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            unsafe { let _ = ValidateRect(Some(hwnd), None); }
            LRESULT(0)
        }
        WM_CLOSE => {
            // 先停繪圖執行緒（它持有交換鏈），再拆視窗
            app.shared.lock().unwrap().quit = true;
            if let Some(rx) = app.render_done.lock().unwrap().take() { let _ = rx.recv_timeout(Duration::from_secs(2)); }
            unsafe { let _ = DestroyWindow(hwnd); }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn post(hwnd: HWND, msg: u32, wp: usize) {
    unsafe { let _ = PostMessageW(Some(hwnd), msg, WPARAM(wp), LPARAM(0)); }
}

fn render_loop(hwnd: HWND, app: &App, mut gpu: Gpu, sampler: Arc<Sampler>, mut settings: Settings) {
    let mut dash = Dashboard::new();
    dash.speed = settings.curve_speed;
    let hint = match cpu_temp_status() {
        TempStatus::Available => None,
        TempStatus::NotElevated => Some("CPU 溫度需要以系統管理員身分執行"),
        TempStatus::PawnIoMissing => Some("CPU 溫度需要安裝 PawnIO 驅動程式"),
    };
    let mut pressed: Option<Target> = None;
    let mut hover_since: Option<(Target, Instant)> = None;
    let mut next = Instant::now();

    loop {
        // 依排程節流到設定的畫面更新率（高更新率螢幕上也是平均這個數），再由 Present(1) 對齊垂直同步
        let period = Duration::from_secs_f64(1.0 / settings.frames_per_second.max(1) as f64);
        let now = Instant::now();
        if next > now + Duration::from_millis(2) { thread::sleep(next - now - Duration::from_millis(1)); }
        next = if Instant::now().saturating_duration_since(next) > period { Instant::now() + period } else { next + period };

        let (px, dpi, maximized, minimized, mouse, inputs) = {
            let mut s = app.shared.lock().unwrap();
            if s.quit { break; }
            (s.client_px, s.dpi, s.maximized, s.minimized, s.mouse, std::mem::take(&mut s.inputs))
        };
        if minimized { thread::sleep(Duration::from_millis(50)); continue; }
        if gpu.resize(px.0, px.1).is_err() { continue; }
        let scale = dpi as f32 / 96.0;
        let (w, h) = (px.0 as f32 / scale, px.1 as f32 / scale);
        let layout = Layout::new(w);

        for input in inputs {
            match input {
                Input::Down(p) if p.y < titlebar::HEIGHT => pressed = layout.hit(p),
                Input::Down(p) => {
                    pressed = None;
                    if let Some(page) = dash.hit_test(Point::new(p.x, p.y - titlebar::HEIGHT)) { dash.selected = page; }
                }
                Input::Up(p) => {
                    let t = if p.y < titlebar::HEIGHT { layout.hit(p) } else { None };
                    if let (Some(a), Some(b)) = (pressed, t)
                        && a == b { activate(a, hwnd, maximized, &sampler, &mut dash, &mut settings); }
                    pressed = None;
                }
                Input::Key(vk) => dash.step(if vk == VK_UP.0 { -1 } else { 1 }),
            }
        }

        let hover = mouse.filter(|p| p.y < titlebar::HEIGHT).and_then(|p| layout.hit(p));
        hover_since = match (hover, hover_since) {
            (Some(t), Some((old, since))) if t == old => Some((old, since)),
            (Some(t), _) => Some((t, Instant::now())),
            (None, _) => None,
        };
        dash.set_hover(mouse.filter(|p| p.y >= titlebar::HEIGHT).map(|p| Point::new(p.x, p.y - titlebar::HEIGHT)));

        let latest = sampler.latest();
        let canvas = gpu.surface().canvas();
        canvas.save();
        canvas.scale((scale, scale));
        titlebar::draw(canvas, &layout, &titlebar::State {
            rate: sampler.samples_per_second(), speed: dash.speed, fps: settings.frames_per_second, hover, maximized, temp_hint: hint,
        });
        canvas.save();
        canvas.translate((0.0, titlebar::HEIGHT));
        canvas.clip_rect(skia_safe::Rect::from_wh(w, h - titlebar::HEIGHT), None, None);
        dash.draw(canvas, Size::new(w, h - titlebar::HEIGHT), latest.as_ref(), Instant::now());
        canvas.restore();
        if let (Some((t, since)), Some(m)) = (hover_since, mouse)
            && since.elapsed() >= TOOLTIP_DELAY { titlebar::draw_tooltip(canvas, &t.tooltip(maximized), m, w); }
        canvas.restore();
        if gpu.present(true).is_err() { thread::sleep(Duration::from_millis(100)); }
    }
}

fn activate(t: Target, hwnd: HWND, maximized: bool, sampler: &Sampler, dash: &mut Dashboard, settings: &mut Settings) {
    match t {
        Target::Rate(r) => {
            sampler.set_samples_per_second(r);
            settings.samples_per_second = r;
            settings.save();
        }
        Target::Speed(v) => {
            dash.speed = v;
            settings.curve_speed = v;
            settings.save();
        }
        Target::Fps(f) => {
            settings.frames_per_second = f;
            settings.save();
        }
        Target::Minimize => post(hwnd, WM_SYSCOMMAND, SC_MINIMIZE as usize),
        Target::Maximize => post(hwnd, WM_SYSCOMMAND, if maximized { SC_RESTORE } else { SC_MAXIMIZE } as usize),
        Target::Close => post(hwnd, WM_CLOSE, 0),
    }
}


// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 繪圖放在獨立執行緒：Win32 的移動／縮放強制回圈會卡住視窗執行緒，若在訊息回圈裡畫，拖曳視窗時曲線會停住。
//   Skia 的 DirectContext 不能跨執行緒傳，所以 Gpu 要在繪圖執行緒裡建，建立結果用通道回報給 run()。
// 2026-12-10 WM_CLOSE 要先等繪圖執行緒結束（它持有交換鏈）再 DestroyWindow；等待上限 2 秒。
// 2026-12-10 沒做 Windows 11 最大化鈕的「貼齊版面」浮出選單：那需要在 WM_NCHITTEST 回 HTMAXBUTTON 並自己處理非工作區點擊。
// 2026-12-10 windows 0.62 的 WindowsAndMessaging 沒有 WM_MOUSELEAVE 常數，自己定義 0x02A3。
// 2026-12-11 MIN_W 與預設寬度 1360 是為了標題列排得下：溫度提示（最長約到 x=361 DIP）＋三排選鈕＋視窗鈕。
//   原本 1240／1280 時加了「畫面更新」選鈕後會和溫度提示重疊。標題列再加東西要重算這個寬度。
// #endregion