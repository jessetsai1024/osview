//! 主視窗：winit 視窗＋CAMetalLayer＋Skia（Metal 後端）。標題列透明、內容延伸到整個視窗，
//! 系統的紅黃綠按鈕留在左上角，其餘標題列由 titlebar 模組自己畫。畫面每秒 60／30／20／15／10 格（使用者選，預設 30），被完全遮住時暫停繪圖。

use std::sync::Arc;
use std::time::{Duration, Instant};

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSImage, NSView, NSWindowButton};
use objc2_core_foundation::CGSize;
use objc2_core_graphics::{kCGColorSpaceSRGB, CGColorSpace};
use objc2_foundation::{NSData, NSPoint};
use objc2_metal::{MTLCommandBuffer, MTLCommandQueue, MTLCreateSystemDefaultDevice, MTLDevice, MTLPixelFormat};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use osview_core::Sampler;
use osview_render::{gfx, Dashboard};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use skia_safe::gpu::{self, backend_render_targets, mtl, DirectContext, SurfaceOrigin};
use skia_safe::{ColorType, Point, Rect, Size};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::platform::macos::WindowAttributesExtMacOS;
use winit::window::{Window, WindowId};

use crate::settings::Settings;
use crate::titlebar::{self, Layout, Target};

const TOOLTIP_DELAY: Duration = Duration::from_millis(600);
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
const CACHE_LIMIT: usize = 48 * 1024 * 1024;

// 視窗與它的 Metal／Skia 資源；視窗建立後才有
struct Gpu {
    window: Window,
    layer: Retained<CAMetalLayer>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    skia: DirectContext,
}

struct App {
    sampler: Arc<Sampler>,
    settings: Settings,
    gpu: Option<Gpu>,
    dash: Dashboard,
    layout: Layout,
    mouse: Option<Point>,
    hover_since: Option<(Target, Instant)>,
    last_title_click: Option<Instant>,
    occluded: bool,
    next_frame: Instant,
    last_cleanup: Instant,
    profile: Option<Profile>,
    error: Option<String>,
}

// 設了環境變數 OSVIEW_PROFILE 時，每 5 秒把繪圖耗時與 Skia 快取用量印到 stderr，給效能調校用
struct Profile {
    since: Instant,
    frames: u32,
    total: Duration,
    worst: Duration,
    cpu: Duration,
    wait: Duration,
    wait_cpu: Duration,
    draw: Duration,
    flush: Duration,
}

// 目前執行緒用掉的 CPU 時間（不含等待）
fn thread_cpu() -> Duration {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

/// 【何時能呼叫】主執行緒，整個行程只能呼叫一次（AppKit 的事件迴圈只能有一個）。
/// 【行為】開主視窗並跑事件迴圈，直到使用者關掉視窗才返回；畫面更新率依 settings，取樣頻率、曲線速度、畫面更新率的變更會寫回設定檔。
///   sampler 要已經 start 過，這裡只讀它的最新快照與改它的取樣頻率。
/// 【會失敗】建不出事件迴圈、視窗、Metal 裝置或 Skia 繪圖環境時回傳 Err。
pub fn run(sampler: Arc<Sampler>, settings: Settings) -> Result<(), String> {
    let event_loop = EventLoop::new().map_err(|e| e.to_string())?;
    let mut dash = Dashboard::new();
    dash.speed = settings.curve_speed;
    gfx::set_glow(settings.glow);
    let mut app = App {
        sampler,
        settings,
        gpu: None,
        dash,
        layout: Layout::default(),
        mouse: None,
        hover_since: None,
        last_title_click: None,
        occluded: false,
        next_frame: Instant::now(),
        last_cleanup: Instant::now(),
        profile: std::env::var_os("OSVIEW_PROFILE").map(|_| Profile { since: Instant::now(), frames: 0, total: Duration::ZERO, worst: Duration::ZERO, cpu: Duration::ZERO, wait: Duration::ZERO, wait_cpu: Duration::ZERO, draw: Duration::ZERO, flush: Duration::ZERO }),
        error: None,
    };
    autoreleasepool(|_| event_loop.run_app(&mut app)).map_err(|e| e.to_string())?;
    match app.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        match create_gpu(event_loop) {
            Ok(g) => {
                set_dock_icon();
                center_traffic_lights(&g.window);
                g.window.request_redraw();
                self.gpu = Some(g);
            }
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(g) = &self.gpu else { return };
        let scale = g.window.scale_factor();
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                g.layer.setDrawableSize(CGSize::new(size.width as f64, size.height as f64));
                center_traffic_lights(&g.window);
                // 拖曳縮放時立刻重畫，不等下一個影格，畫面才不會被拉伸
                self.render();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                g.layer.setContentsScale(scale_factor);
                let size = g.window.inner_size();
                g.layer.setDrawableSize(CGSize::new(size.width as f64, size.height as f64));
            }
            WindowEvent::Occluded(o) => self.occluded = o,
            WindowEvent::CursorMoved { position, .. } => {
                let p = Point::new((position.x / scale) as f32, (position.y / scale) as f32);
                self.mouse = Some(p);
                self.dash.set_hover(content_point(p));
            }
            WindowEvent::CursorLeft { .. } => {
                self.mouse = None;
                self.dash.set_hover(None);
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => self.click(),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => match event.logical_key {
                Key::Named(NamedKey::ArrowUp) => self.dash.step(-1),
                Key::Named(NamedKey::ArrowDown) => self.dash.step(1),
                _ => {}
            },
            WindowEvent::RedrawRequested => self.render(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if now >= self.next_frame {
            // 落後超過一個影格（例如剛從睡眠醒來）就重新對齊，不連續補畫
            let frame = Duration::from_nanos(1_000_000_000 / self.settings.frames_per_second.max(1) as u64);
            self.next_frame = if now - self.next_frame > frame { now + frame } else { self.next_frame + frame };
            if let Some(g) = &self.gpu
                && !self.occluded {
                g.window.request_redraw();
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_frame));
    }
}

impl App {
    fn click(&mut self) {
        let Some(p) = self.mouse else { return };
        let Some(g) = &self.gpu else { return };
        if p.y < titlebar::HEIGHT {
            match self.layout.hit(p) {
                Some(Target::Rate(r)) => {
                    if self.sampler.set_samples_per_second(r) {
                        self.settings.samples_per_second = r;
                        self.settings.save();
                    }
                }
                Some(Target::Fps(f)) => {
                    self.settings.frames_per_second = f;
                    self.settings.save();
                }
                Some(Target::Glow(on)) => {
                    gfx::set_glow(on);
                    self.settings.glow = on;
                    self.settings.save();
                }
                Some(Target::Speed(v)) => {
                    self.dash.speed = v;
                    self.settings.curve_speed = v;
                    self.settings.save();
                }
                None => {
                    // 標題列空白處：雙擊縮放（同 Mac 慣例），單擊開始拖曳視窗
                    let now = Instant::now();
                    if self.last_title_click.is_some_and(|t| now - t < DOUBLE_CLICK) {
                        self.last_title_click = None;
                        g.window.set_maximized(!g.window.is_maximized());
                    } else {
                        self.last_title_click = Some(now);
                        let _ = g.window.drag_window();
                    }
                }
            }
        } else if let Some(cp) = content_point(p)
            && let Some(page) = self.dash.hit_test(cp) {
            self.dash.selected = page;
        }
    }

    fn render(&mut self) {
        let started = Instant::now();
        let cpu0 = self.profile.as_ref().map(|_| thread_cpu());
        self.render_frame();
        let Some(g) = &mut self.gpu else { return };
        // 每秒清一次超過 3 秒沒用到的 GPU 資源（模糊遮罩、文字圖集等），快取才不會一路長到上限
        if self.last_cleanup.elapsed() >= Duration::from_secs(1) {
            self.last_cleanup = Instant::now();
            g.skia.perform_deferred_cleanup(Duration::from_secs(3), None);
        }
        if let Some(p) = &mut self.profile {
            let d = started.elapsed();
            p.frames += 1;
            p.total += d;
            p.worst = p.worst.max(d);
            p.cpu += thread_cpu().saturating_sub(cpu0.unwrap_or_default());
            if p.since.elapsed() >= Duration::from_secs(5) {
                let usage = g.skia.resource_cache_usage();
                eprintln!(
                    "[profile] {} 格，平均 {:.2} ms（CPU {:.2} ms；其中等畫布 {:.2} ms、CPU {:.2} ms；畫內容 CPU {:.2} ms、送出 CPU {:.2} ms），最慢 {:.2} ms，Skia 快取 {} 個 / {:.1} MB",
                    p.frames,
                    p.total.as_secs_f64() * 1000.0 / p.frames.max(1) as f64,
                    p.cpu.as_secs_f64() * 1000.0 / p.frames.max(1) as f64,
                    p.wait.as_secs_f64() * 1000.0 / p.frames.max(1) as f64,
                    p.wait_cpu.as_secs_f64() * 1000.0 / p.frames.max(1) as f64,
                    p.draw.as_secs_f64() * 1000.0 / p.frames.max(1) as f64,
                    p.flush.as_secs_f64() * 1000.0 / p.frames.max(1) as f64,
                    p.worst.as_secs_f64() * 1000.0,
                    usage.resource_count,
                    usage.resource_bytes as f64 / 1048576.0
                );
                *p = Profile { since: Instant::now(), frames: 0, total: Duration::ZERO, worst: Duration::ZERO, cpu: Duration::ZERO, wait: Duration::ZERO, wait_cpu: Duration::ZERO, draw: Duration::ZERO, flush: Duration::ZERO };
            }
        }
    }

    fn render_frame(&mut self) {
        let Some(g) = &mut self.gpu else { return };
        autoreleasepool(|_| {
            let (w0, c0) = (Instant::now(), thread_cpu());
            let drawable = g.layer.nextDrawable();
            if let Some(p) = &mut self.profile {
                p.wait += w0.elapsed();
                p.wait_cpu += thread_cpu().saturating_sub(c0);
            }
            let Some(drawable) = drawable else { return };
            let px = g.layer.drawableSize();
            if px.width < 1.0 || px.height < 1.0 {
                return;
            }
            let texture = unsafe { mtl::TextureInfo::new(Retained::as_ptr(&drawable.texture()) as mtl::Handle) };
            let target = backend_render_targets::make_mtl((px.width as i32, px.height as i32), &texture);
            let Some(mut surface) =
                gpu::surfaces::wrap_backend_render_target(&mut g.skia, &target, SurfaceOrigin::TopLeft, ColorType::BGRA8888, None, None)
            else {
                return;
            };

            // 繪圖倍率 = 畫布像素寬 ÷ 視窗的 DIP 寬（通常等於螢幕倍率）
            let logical_w = g.window.inner_size().width as f64 / g.window.scale_factor();
            let scale = (px.width / logical_w.max(1.0)) as f32;
            let (w, h) = (px.width as f32 / scale, px.height as f32 / scale);
            if (self.layout.width - w).abs() > 0.5 {
                self.layout = Layout::new(w);
            }
            let hover = self.mouse.filter(|p| p.y < titlebar::HEIGHT).and_then(|p| self.layout.hit(p));
            self.hover_since = match (hover, self.hover_since) {
                (Some(t), Some((old, since))) if t == old => Some((t, since)),
                (Some(t), _) => Some((t, Instant::now())),
                (None, _) => None,
            };

            let canvas = surface.canvas();
            canvas.reset_matrix();
            canvas.scale((scale, scale));
            titlebar::draw(canvas, &self.layout, &titlebar::State {
                rate: self.sampler.samples_per_second(),
                speed: self.dash.speed,
                fps: self.settings.frames_per_second,
                glow: self.settings.glow,
                hover,
            });
            canvas.save();
            canvas.translate((0.0, titlebar::HEIGHT));
            canvas.clip_rect(Rect::from_wh(w, h - titlebar::HEIGHT), None, None);
            let latest = self.sampler.latest();
            let c0 = thread_cpu();
            self.dash.draw(canvas, Size::new(w, h - titlebar::HEIGHT), latest.as_ref(), Instant::now());
            if let Some(p) = &mut self.profile { p.draw += thread_cpu().saturating_sub(c0); }
            canvas.restore();
            if let (Some((t, since)), Some(m)) = (self.hover_since, self.mouse)
                && since.elapsed() >= TOOLTIP_DELAY {
                titlebar::draw_tooltip(canvas, &t.tooltip(), m, w);
            }

            // 送出失敗代表這一格的結果不可信，丟掉不顯示
            let c0 = thread_cpu();
            let flushed = g.skia.flush_and_submit();
            if let Some(p) = &mut self.profile { p.flush += thread_cpu().saturating_sub(c0); }
            if flushed.is_err() {
                return;
            }
            drop(surface);
            let Some(cb) = g.queue.commandBuffer() else { return };
            let drawable: Retained<ProtocolObject<dyn objc2_metal::MTLDrawable>> = (&drawable).into();
            cb.presentDrawable(&drawable);
            cb.commit();
        });
    }
}

// 視窗座標轉成內容區（標題列以下）座標；在標題列上時回傳 None
fn content_point(p: Point) -> Option<Point> {
    (p.y >= titlebar::HEIGHT).then(|| Point::new(p.x, p.y - titlebar::HEIGHT))
}

fn create_gpu(event_loop: &ActiveEventLoop) -> Result<Gpu, String> {
    let attrs = Window::default_attributes()
        .with_title("OSView 系統監看")
        .with_inner_size(LogicalSize::new(1280.0, 800.0))
        .with_min_inner_size(LogicalSize::new(1240.0, 760.0))
        .with_titlebar_transparent(true)
        .with_title_hidden(true)
        .with_fullsize_content_view(true);
    let window = event_loop.create_window(attrs).map_err(|e| e.to_string())?;

    let device = MTLCreateSystemDefaultDevice().ok_or("找不到 Metal 裝置")?;
    let layer = CAMetalLayer::new();
    layer.setDevice(Some(&device));
    layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
    layer.setPresentsWithTransaction(false);
    layer.setFramebufferOnly(false);
    // 明確標成 sRGB，讓 theme 的色碼在任何螢幕上都照 sRGB 解讀，跟 Windows 版的顏色一致
    if let Some(srgb) = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })) {
        layer.setColorspace(Some(&srgb));
    }
    layer.setContentsScale(window.scale_factor());
    let size = window.inner_size();
    layer.setDrawableSize(CGSize::new(size.width as f64, size.height as f64));

    let RawWindowHandle::AppKit(handle) = window.window_handle().map_err(|e| e.to_string())?.as_raw() else {
        return Err("不是 AppKit 視窗".into());
    };
    let view = unsafe { (handle.ns_view.as_ptr() as *mut NSView).as_ref() }.ok_or("取不到 NSView")?;
    view.setWantsLayer(true);
    view.setLayer(Some(&layer.clone().into_super()));

    let queue = device.newCommandQueue().ok_or("建不出 Metal 指令佇列")?;
    let backend = unsafe {
        mtl::BackendContext::new(Retained::as_ptr(&device) as mtl::Handle, Retained::as_ptr(&queue) as mtl::Handle)
    };
    let mut skia = gpu::direct_contexts::make_metal(&backend, None).ok_or("建不出 Skia 的 Metal 繪圖環境")?;
    // 預設上限 256 MB 對這個畫面太大：會動的光暈每格都產生新的模糊遮罩，會一路堆到上限
    skia.set_resource_cache_limit(CACHE_LIMIT);
    Ok(Gpu { window, layer, queue, skia })
}

/// 【行為】把內嵌的圖示設成 Dock 圖示。從 OSView.app 開時 Info.plist 已經指定圖示，這裡是給
///   直接執行程式檔（cargo run、命令列）時用，否則 Dock 上是空白圖示。必須在主執行緒呼叫，否則什麼都不做。
fn set_dock_icon() {
    const ICON: &[u8] = include_bytes!("../assets/icon_1024.png");
    let Some(mtm) = MainThreadMarker::new() else { return };
    let data = NSData::with_bytes(ICON);
    if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
        unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&image)) };
    }
}

/// 【行為】把系統的紅黃綠按鈕往下移，讓它們在高 titlebar::HEIGHT 的自畫標題列裡垂直置中。
///   AppKit 在視窗縮放、進出全螢幕時會把按鈕放回原位，所以每次 Resized 都要再呼叫一次；重複呼叫無害。
fn center_traffic_lights(window: &Window) {
    let Ok(handle) = window.window_handle() else { return };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else { return };
    let Some(view) = (unsafe { (h.ns_view.as_ptr() as *mut NSView).as_ref() }) else { return };
    let Some(ns_window) = view.window() else { return };
    for kind in [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton] {
        let Some(button) = ns_window.standardWindowButton(kind) else { continue };
        let Some(parent) = (unsafe { button.superview() }) else { continue };
        let f = button.frame();
        let center_from_top = titlebar::HEIGHT as f64 / 2.0;
        let y = if parent.isFlipped() {
            center_from_top - f.size.height / 2.0
        } else {
            parent.frame().size.height - center_from_top - f.size.height / 2.0
        };
        button.setFrameOrigin(NSPoint::new(f.origin.x, y));
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 Metal 接法照 skia-safe 0.158 的 examples/metal-window：CAMetalLayer 掛在 winit 的 NSView 上，
//   每一格用 nextDrawable 的 texture 包成 Skia 的 backend render target。framebufferOnly 要關，Skia 的混色模式才正常。
// 2026-12-10 Windows 版用獨立繪圖執行緒是為了躲 Win32 拖曳縮放時的強制迴圈；Mac 在 Resized 事件裡直接重畫就好，
//   所以這裡在主執行緒上畫。
// 2026-12-10 試過加空的 NSToolbar（UnifiedCompact）把標題列撐高讓紅黃綠按鈕置中，但工具列會吃掉標題列上的滑鼠點擊，
//   更新頻率／曲線速度選鈕全部點不到（用 CGEvent 模擬點擊實測）。改成直接移動按鈕位置。別再加回工具列。
// 2026-12-10 Skia 快取預設上限 256 MB 時，會動的模糊光暈（儀表弧、大數字）每格產生新遮罩，GPU 記憶體堆到 480 MB 以上、
//   CPU 也被快取管理拖高；設 48 MB 上限＋每秒 perform_deferred_cleanup 後足跡約 150～240 MB。
// 2026-12-10 效能實測（CPU 頁、1280×800、Retina 2 倍）：每格 CPU 2.5～4.8 ms（浮動原因未驗證，猜是排到不同種核心），
//   能耗指標約 35，WindowServer 因 60 fps 全窗重畫多約 25。關掉光暈、模糊、文字或改 1 倍解析度都只省一點，
//   成本分散在幾百個繪圖動作上。OSVIEW_PROFILE=1 會每 5 秒印出耗時。
//   能耗指標（top 的 POWER）：60 fps 時本程式約 33、WindowServer 約 31；30 fps 時約 17、22；沒開時 WindowServer 約 10。
//   Jesse 看了這組數字後決定加「畫面更新」選鈕（後來又加 20／15／10）、預設 30（不是 Windows 版的固定 60）。別改回固定 60。
// 2026-12-14 光暈開關實測（M4 Mac mini、20 格/秒、開／關交替各兩輪、top 的 POWER 每輪 6 筆平均）：
//   本程式 15.2 → 12.6（約省 17%），每格 3.9 ms 對 5.0 ms，Skia 快取 28 → 13.5 MB；WindowServer 兩者都約 46，沒變。
//   Jesse 看了決定做成標題列「光暈」選鈕、預設開（設定檔 Glow）。省電主要還是靠降畫面更新率。
// 2026-12-10 用 screencapture 截圖驗顏色時，PNG 的數值是「螢幕色彩空間」的，直接讀會以為顏色被沖淡
//   （#3fd0ff 讀成 #91cbfa）；要先用 PNG 內附的 ICC 描述檔轉回 sRGB 再比。畫面本身是對的。
// #endregion
