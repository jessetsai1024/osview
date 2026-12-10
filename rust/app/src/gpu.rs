//! GPU 繪圖面：預設用 OpenGL（gl_gpu.rs），建不起來時退回 D3D12 交換鏈。只在繪圖執行緒上建立與使用。

use skia_safe::gpu::d3d::{BackendContext, TextureResourceInfo};
use skia_safe::gpu::{self, BackendRenderTarget, DirectContext, FlushInfo, Protected, SurfaceOrigin};
use skia_safe::{ColorType, Surface};
use windows::core::Interface;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::{
    D3D12CreateDevice, ID3D12CommandQueue, ID3D12Device, ID3D12Resource, D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC,
    D3D12_RESOURCE_STATE_PRESENT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, IDXGIAdapter1, IDXGIFactory4, IDXGISwapChain3, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS,
    DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

const BUFFER_COUNT: u32 = 2;
// GPU 資源快取上限；C# 版 GL 後端曾因快取無上限讓記憶體一路漲，這裡沿用同樣的上限
const GPU_CACHE_BYTES: usize = 48 * 1024 * 1024;

/// 【職責】（D3D12 版）一個視窗的 D3D12 裝置、交換鏈與每個後緩衝對應的 Skia Surface；負責換尺寸與送出畫面。
/// 【生命週期】繪圖執行緒建一個，視窗關閉時丟掉。
/// 【執行緒】只在建立它的執行緒上使用（D3D12 物件本身可跨執行緒，但 Skia 的 DirectContext 不行）。
pub struct D3dGpu {
    // 欄位順序就是釋放順序：Surface 要比 DirectContext 先放掉
    surfaces: Vec<Surface>,
    context: DirectContext,
    swap_chain: IDXGISwapChain3,
    _queue: ID3D12CommandQueue,
    _device: ID3D12Device,
    width: u32,
    height: u32,
}

impl D3dGpu {
    /// 【行為】在第一張硬體介面卡上建 D3D12 裝置與 hwnd 的翻轉式交換鏈（兩個後緩衝），寬高單位是實體像素。
    /// 【會失敗】沒有支援 D3D12 的硬體、或 Skia 建不出 D3D 繪圖環境時回傳 Err（字串說明哪一步失敗）。
    pub fn new(hwnd: HWND, width: u32, height: u32) -> Result<D3dGpu, String> {
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(|e| format!("CreateDXGIFactory2：{e}"))?;
            let (adapter, device) = pick_adapter(&factory)?;
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .map_err(|e| format!("CreateCommandQueue：{e}"))?;

            let backend = BackendContext { adapter, device: device.clone(), queue: queue.clone(), memory_allocator: None, protected_context: Protected::No };
            let mut context = gpu::direct_contexts::make_d3d(&backend, None).ok_or("Skia 建不出 D3D 繪圖環境")?;
            context.set_resource_cache_limit(GPU_CACHE_BYTES);

            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width.max(1),
                Height: height.max(1),
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: BUFFER_COUNT,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };
            let swap_chain: IDXGISwapChain3 = factory
                .CreateSwapChainForHwnd(&queue, hwnd, &desc, None, None)
                .map_err(|e| format!("CreateSwapChainForHwnd：{e}"))?
                .cast()
                .map_err(|e| format!("IDXGISwapChain3：{e}"))?;
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);

            let mut gpu = D3dGpu { surfaces: Vec::new(), context, swap_chain, _queue: queue, _device: device, width: width.max(1), height: height.max(1) };
            gpu.wrap_buffers()?;
            Ok(gpu)
        }
    }

    /// 【行為】把交換鏈換成新尺寸（實體像素，0 會當成 1）；尺寸沒變時什麼都不做。會先等 GPU 做完手上的工作。
    /// 【會失敗】ResizeBuffers 或重新包裝後緩衝失敗時回傳 Err。
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), String> {
        let (w, h) = (width.max(1), height.max(1));
        if (w, h) == (self.width, self.height) { return Ok(()); }
        self.surfaces.clear();
        let _ = self.context.flush_submit_and_sync_cpu();
        unsafe {
            self.swap_chain
                .ResizeBuffers(BUFFER_COUNT, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))
                .map_err(|e| format!("ResizeBuffers：{e}"))?;
        }
        self.width = w;
        self.height = h;
        self.wrap_buffers()
    }

    /// 【行為】取得目前這一格要畫的 Surface（對應交換鏈目前的後緩衝），畫完要呼叫 present。
    pub fn surface(&mut self) -> &mut Surface {
        let i = unsafe { self.swap_chain.GetCurrentBackBufferIndex() } as usize;
        &mut self.surfaces[i]
    }

    /// 【行為】把這一格送出：Skia 把指令交給 GPU 並轉成可顯示狀態，再 Present。vsync 為 true 時等垂直同步（Present(1)）。
    /// 【會失敗】Present 失敗（例如裝置被移除）時回傳 Err。
    pub fn present(&mut self, vsync: bool) -> Result<(), String> {
        let i = unsafe { self.swap_chain.GetCurrentBackBufferIndex() } as usize;
        let surface = &mut self.surfaces[i];
        let _ = self.context.flush_surface_with_access(surface, skia_safe::surface::BackendSurfaceAccess::Present, &FlushInfo::default());
        self.context.submit(None);
        unsafe { self.swap_chain.Present(if vsync { 1 } else { 0 }, DXGI_PRESENT(0)).ok().map_err(|e| format!("Present：{e}")) }
    }

    fn wrap_buffers(&mut self) -> Result<(), String> {
        for i in 0..BUFFER_COUNT {
            let resource: ID3D12Resource = unsafe { self.swap_chain.GetBuffer(i) }.map_err(|e| format!("GetBuffer：{e}"))?;
            let info = TextureResourceInfo {
                resource,
                alloc: None,
                resource_state: D3D12_RESOURCE_STATE_PRESENT,
                format: DXGI_FORMAT_R8G8B8A8_UNORM,
                sample_count: 1,
                level_count: 1,
                sample_quality_pattern: 0,
                protected: Protected::No,
            };
            let target: BackendRenderTarget = gpu::backend_render_targets::make_d3d((self.width as i32, self.height as i32), &info);
            let surface = gpu::surfaces::wrap_backend_render_target(&mut self.context, &target, SurfaceOrigin::TopLeft, ColorType::RGBA8888, None, None)
                .ok_or("Skia 包裝後緩衝失敗")?;
            self.surfaces.push(surface);
        }
        Ok(())
    }
}

use crate::gl_gpu::GlGpu;

/// 【職責】繪圖執行緒用的 GPU 繪圖面，背後是 OpenGL 或 D3D12 其中一種；對外只有建立、換尺寸、取 Surface、送出四件事。
/// 【生命週期】繪圖執行緒建一個，視窗關閉時丟掉。
/// 【執行緒】只在建立它的執行緒上使用。
/// 【設計備註】預設 OpenGL：2026-12-10 實測同一畫面 Skia 的 D3D12 後端約多花一倍 CPU（見檔尾 AI-NOTES）。
///   環境變數 OSVIEW_BACKEND=d3d 可強制用 D3D12（對照量測用）。
pub enum Gpu {
    /// OpenGL（WGL）。
    Gl(GlGpu),
    /// D3D12 交換鏈。
    D3d(D3dGpu),
}

impl Gpu {
    /// 【行為】先試 OpenGL，失敗再試 D3D12；OSVIEW_BACKEND=d3d 時直接用 D3D12。寬高單位是實體像素。
    /// 【會失敗】兩種都建不起來時回傳 Err（字串含兩邊的失敗原因）。
    pub fn new(hwnd: HWND, width: u32, height: u32) -> Result<Gpu, String> {
        if std::env::var("OSVIEW_BACKEND").as_deref() == Ok("d3d") {
            return D3dGpu::new(hwnd, width, height).map(Gpu::D3d);
        }
        match GlGpu::new(hwnd, width, height) {
            Ok(g) => Ok(Gpu::Gl(g)),
            Err(gl_err) => D3dGpu::new(hwnd, width, height).map(Gpu::D3d).map_err(|d3d_err| format!("OpenGL：{gl_err}；D3D12：{d3d_err}")),
        }
    }

    /// 【行為】換成新尺寸（實體像素）；尺寸沒變時什麼都不做。
    /// 【會失敗】底層重建繪圖面失敗時回傳 Err。
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), String> {
        match self { Gpu::Gl(g) => g.resize(width, height), Gpu::D3d(g) => g.resize(width, height) }
    }

    /// 【行為】取得這一格要畫的 Surface，畫完要呼叫 present。
    pub fn surface(&mut self) -> &mut Surface {
        match self { Gpu::Gl(g) => g.surface(), Gpu::D3d(g) => g.surface() }
    }

    /// 【行為】把這一格送出；vsync 為 true 時等垂直同步。
    /// 【會失敗】送出失敗（例如裝置被移除）時回傳 Err。
    pub fn present(&mut self, vsync: bool) -> Result<(), String> {
        match self { Gpu::Gl(g) => g.present(vsync), Gpu::D3d(g) => g.present(vsync) }
    }
}
// 挑第一張能建 D3D12 裝置的硬體介面卡（跳過軟體轉譯器）
unsafe fn pick_adapter(factory: &IDXGIFactory4) -> Result<(IDXGIAdapter1, ID3D12Device), String> {
    let mut i = 0;
    loop {
        let adapter = unsafe { factory.EnumAdapters1(i) }.map_err(|_| "找不到支援 D3D12 的顯示卡".to_string())?;
        i += 1;
        let desc = unsafe { adapter.GetDesc1() }.map_err(|e| e.to_string())?;
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 { continue; }
        let mut device: Option<ID3D12Device> = None;
        if unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device) }.is_ok()
            && let Some(d) = device { return Ok((adapter, d)); }
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 skia-safe 0.158 的 d3d 型別來自 windows 0.62；workspace 的 windows 版本必須跟它一樣，否則 ID3D12Device 等型別對不上。
//   skia-safe 0.158 + d3d 有預先編好的 Skia 可下載，第一次建置約 24 秒，不必自己編 Skia。
// 2026-12-10 改成預設 OpenGL 的原因（Release、1280×840、CPU 頁、60 fps、輪流量測，當時機器整體負載 76～131%）：
//   2 次/秒：C# 25%、Rust GL 19%、Rust D3D12 38% 單核；30 次/秒：81% / 65% / 115%。工作集 280 / 126 / 162 MB。
//   拆解（D3D12、2 次/秒）：只清畫面 1.5%、取樣 0.9%、Skia 畫圖約 36%；同畫面改 CPU 點陣約 58%。D3D12 後端的 CPU 負擔明顯大於 GL。
//   量測腳本思路：settings.json 寫入頻率與速度 → 啟動 → 暖機 15 秒 → 量 45 秒 TotalProcessorTime；用 OSVIEW_BACKEND=d3d 切後端。
// 2026-12-10 後緩衝的資源狀態要宣告成 PRESENT，送出時用 flush_surface_with_access(Present) 讓 Skia 轉回可顯示狀態再 Present。
// #endregion