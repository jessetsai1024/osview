//! OSView Mac 版的取樣層：從 macOS 讀 CPU、記憶體、磁碟、網路、GPU、Neural Engine、功耗與溫度、電池、記憶體頻寬、各 App 用量、連接埠、藍牙裝置、螢幕、媒體引擎，組成不可變的 Snapshot。
//! 不碰畫面；畫面端（osview-render）只讀 osview-model 的型別。對外只有 Sampler 與 osview-model 的型別。

mod avuse;
mod battery;
mod bluetooth;
mod disks;
mod displays;
mod engine;
mod ffi;
mod gpu;
mod ioreport;
mod netproc;
mod nics;
mod pmp;
mod ports;
mod procs;
mod sampler;
mod sensors;
mod sleep;
mod smart;
mod smc;
mod static_info;
mod sys;
mod timemachine;
mod wifi;

pub use osview_model::*;
pub use sampler::Sampler;
