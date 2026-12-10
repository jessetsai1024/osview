//! OSView 的取樣層：從 Windows 讀 CPU、記憶體、磁碟、網路、GPU、NPU 與溫度，組成不可變的 Snapshot。
//! 不碰畫面；畫面端（osview-render）只讀 Snapshot。對應 C# 版的 Sampling/、Native/、Diagnostics/Probe.cs。

mod engine;
mod nics;
mod nvml;
mod pawnio;
mod pdh;
mod probe;
pub mod sampler;
mod sensors;
pub mod snapshot;
mod static_info;
mod topology;
mod wmi;

pub use sampler::{cpu_temp_status, probe, Sampler, TempStatus};
pub use snapshot::*;
