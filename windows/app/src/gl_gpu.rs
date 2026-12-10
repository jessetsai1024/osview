//! OpenGL（WGL）繪圖面：Skia 的 GL 後端畫在視窗的預設 framebuffer 上，SwapBuffers 送出。只在繪圖執行緒上建立與使用。

use skia_safe::gpu::gl::{FramebufferInfo, Interface};
use skia_safe::gpu::{self, DirectContext, Protected, SurfaceOrigin};
use skia_safe::{ColorType, Surface};
use windows::core::s;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{GetDC, ReleaseDC, HDC};
use windows::Win32::Graphics::OpenGL::{
    wglCreateContext, wglDeleteContext, wglGetProcAddress, wglMakeCurrent, ChoosePixelFormat, SetPixelFormat, SwapBuffers, HGLRC,
    PFD_DOUBLEBUFFER, PFD_DRAW_TO_WINDOW, PFD_MAIN_PLANE, PFD_SUPPORT_OPENGL, PFD_TYPE_RGBA, PIXELFORMATDESCRIPTOR,
};

const GL_RGBA8: u32 = 0x8058;
// 與 D3D 版相同的 GPU 資源快取上限
const GPU_CACHE_BYTES: usize = 48 * 1024 * 1024;

/// 【職責】一個視窗的 WGL 繪圖環境與 Skia GL Surface；負責換尺寸與送出畫面。
/// 【生命週期】繪圖執行緒建一個，視窗關閉時丟掉；丟掉時會刪除 GL 環境並歸還 DC。
/// 【執行緒】GL 環境綁在建立它的執行緒上，只能在那條執行緒使用。
pub struct GlGpu {
    // 欄位順序就是釋放順序：Surface 要比 DirectContext 先放掉，兩者都要在 GL 環境刪除前放掉
    surface: Option<Surface>,
    context: Option<DirectContext>,
    hwnd: HWND,
    hdc: HDC,
    hglrc: HGLRC,
    width: u32,
    height: u32,
}

impl GlGpu {
    /// 【行為】在 hwnd 上建立雙緩衝 RGBA 的 WGL 環境、開啟垂直同步，並建 Skia 的 GL 繪圖面；寬高單位是實體像素。
    /// 【會失敗】像素格式、GL 環境或 Skia GL 介面建不起來時回傳 Err（字串說明哪一步）。失敗時已建的資源會釋放，
    ///   但視窗的像素格式一經設定就不能改（Windows 的限制）。
    pub fn new(hwnd: HWND, width: u32, height: u32) -> Result<GlGpu, String> {
        unsafe {
            let hdc = GetDC(Some(hwnd));
            let pfd = PIXELFORMATDESCRIPTOR {
                nSize: size_of::<PIXELFORMATDESCRIPTOR>() as u16,
                nVersion: 1,
                dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
                iPixelType: PFD_TYPE_RGBA,
                cColorBits: 32,
                cAlphaBits: 8,
                cStencilBits: 8,
                iLayerType: PFD_MAIN_PLANE.0 as u8,
                ..Default::default()
            };
            let fmt = ChoosePixelFormat(hdc, &pfd);
            if fmt == 0 || SetPixelFormat(hdc, fmt, &pfd).is_err() {
                ReleaseDC(Some(hwnd), hdc);
                return Err("設定 OpenGL 像素格式失敗".into());
            }
            let hglrc = match wglCreateContext(hdc) {
                Ok(c) => c,
                Err(e) => { ReleaseDC(Some(hwnd), hdc); return Err(format!("wglCreateContext：{e}")); }
            };
            let mut gpu = GlGpu { surface: None, context: None, hwnd, hdc, hglrc, width: width.max(1), height: height.max(1) };
            wglMakeCurrent(hdc, hglrc).map_err(|e| format!("wglMakeCurrent：{e}"))?;
            set_swap_interval(1);

            let interface = Interface::new_native().ok_or("Skia 建不出 GL 介面")?;
            let mut context = gpu::direct_contexts::make_gl(interface, None).ok_or("Skia 建不出 GL 繪圖環境")?;
            context.set_resource_cache_limit(GPU_CACHE_BYTES);
            gpu.context = Some(context);
            gpu.make_surface()?;
            Ok(gpu)
        }
    }

    /// 【行為】換成新尺寸（實體像素，0 會當成 1）；尺寸沒變時什麼都不做。只重建 Skia 的繪圖面，預設 framebuffer 由 Windows 跟著視窗變。
    /// 【會失敗】重建繪圖面失敗時回傳 Err。
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), String> {
        let (w, h) = (width.max(1), height.max(1));
        if (w, h) == (self.width, self.height) && self.surface.is_some() { return Ok(()); }
        self.width = w;
        self.height = h;
        self.surface = None;
        self.make_surface()
    }

    /// 【行為】取得這一格要畫的 Surface，畫完要呼叫 present。
    pub fn surface(&mut self) -> &mut Surface { self.surface.as_mut().expect("GL 繪圖面尚未建立") }

    /// 【行為】把這一格送出：Skia 把指令交給 GPU，再 SwapBuffers（已開垂直同步）。vsync 參數為 false 時這一格改成不等垂直同步。
    /// 【會失敗】SwapBuffers 失敗時回傳 Err。
    pub fn present(&mut self, vsync: bool) -> Result<(), String> {
        if let Some(ctx) = self.context.as_mut() { let _ = ctx.flush_and_submit(); }
        unsafe {
            if !vsync { set_swap_interval(0); }
            let r = SwapBuffers(self.hdc).map_err(|e| format!("SwapBuffers：{e}"));
            if !vsync { set_swap_interval(1); }
            r
        }
    }

    fn make_surface(&mut self) -> Result<(), String> {
        let info = FramebufferInfo { fboid: 0, format: GL_RGBA8, protected: Protected::No };
        let target = gpu::backend_render_targets::make_gl((self.width as i32, self.height as i32), 0, 8, info);
        let ctx = self.context.as_mut().ok_or("GL 繪圖環境不存在")?;
        // GL 的預設 framebuffer 原點在左下角
        let surface = gpu::surfaces::wrap_backend_render_target(ctx, &target, SurfaceOrigin::BottomLeft, ColorType::RGBA8888, None, None)
            .ok_or("Skia 包裝 GL framebuffer 失敗")?;
        self.surface = Some(surface);
        Ok(())
    }
}

impl Drop for GlGpu {
    fn drop(&mut self) {
        self.surface = None;
        if let Some(mut ctx) = self.context.take() { ctx.abandon(); }
        unsafe {
            let _ = wglMakeCurrent(HDC::default(), HGLRC::default());
            let _ = wglDeleteContext(self.hglrc);
            ReleaseDC(Some(self.hwnd), self.hdc);
        }
    }
}

// wglSwapIntervalEXT 是擴充函式，要在 GL 環境建好後用 wglGetProcAddress 取得；取不到就不設（維持驅動預設）
unsafe fn set_swap_interval(interval: i32) {
    let Some(f) = (unsafe { wglGetProcAddress(s!("wglSwapIntervalEXT")) }) else { return };
    let f: extern "system" fn(i32) -> i32 = unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, _>(f) };
    f(interval);
}

