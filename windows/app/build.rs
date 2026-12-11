// 嵌入 Windows manifest：每螢幕 DPI v2；Release 要求系統管理員權限（讀 CPU 溫度要用），Debug 不要求，
// 方便在未提權的終端機裡測試。與 C# 版 app.manifest／app.debug.manifest 的分法相同。
use embed_manifest::manifest::{DpiAwareness, ExecutionLevel};
use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        // OSVIEW_AS_INVOKER=1 時一律不要求管理員（量測與自動化測試用）
        let release = std::env::var("PROFILE").as_deref() == Ok("release") && std::env::var_os("OSVIEW_AS_INVOKER").is_none();
        let level = if release { ExecutionLevel::RequireAdministrator } else { ExecutionLevel::AsInvoker };
        let manifest = new_manifest("OSView.Rust").dpi_awareness(DpiAwareness::PerMonitorV2).requested_execution_level(level);
        embed_manifest(manifest).expect("無法嵌入 manifest");
        // 應用程式圖示；找不到資源編譯器（rc.exe）時照常建置，只是沒有圖示
        embed_resource::compile("osview.rc", embed_resource::NONE).manifest_optional().expect("無法嵌入圖示");
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=osview.rc");
    println!("cargo:rerun-if-changed=assets/OSView.ico");
    println!("cargo:rerun-if-env-changed=OSVIEW_AS_INVOKER");
}
