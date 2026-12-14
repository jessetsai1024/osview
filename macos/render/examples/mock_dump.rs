//! 用假資料把每一頁畫成 PNG，給還沒接上取樣層時檢查版面用。數字取自設計稿簡報（這台 Mac mini M4 的實測值）。
//! 用法：cargo run -p osview-render --example mock_dump -- [資料夾] [寬] [高] [倍率]
//! 環境變數 MOCK_THERMAL=fair／serious／critical 把系統熱狀態改成偏熱／嚴重／危急、並假裝正在降頻，看 CPU 頁與側欄的警示（預設正常、不降頻）。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use osview_model::*;
use osview_render::{dashboard, Dashboard};
use skia_safe::{surfaces, EncodedImageFormat, Size};

// 固定種子的亂數，曲線每次都一樣
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % 10_000) as f32 / 10_000.0
    }
}

fn series(rng: &mut Rng, n: usize, base: f32, noise: f32, spike: f32) -> Arc<[f32]> {
    let mut v = Vec::with_capacity(n);
    let mut cur = base;
    for _ in 0..n {
        cur = cur * 0.7 + base * 0.3 + (rng.next() - 0.5) * noise;
        let s = if rng.next() > 0.97 { spike * rng.next() } else { 0.0 };
        v.push((cur + s).max(0.0));
    }
    Arc::from(v)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::PathBuf::from(args.first().cloned().unwrap_or_else(|| "mock-dump".into()));
    let width: f32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1280.0);
    let height: f32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(760.0);
    let scale: f32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(1.0);
    std::fs::create_dir_all(&dir).unwrap();

    let gb = 1024u64 * 1024 * 1024;
    let cores: Vec<CoreInfo> = (0..10).map(|i| CoreInfo { index: i, is_performance: i >= 6, cluster_index: if i >= 6 { i - 6 } else { i } }).collect();
    let si = Arc::new(StaticInfo {
        cpu: CpuTopology {
            name: "Apple M4".into(), cores, p_l1d: 128 * 1024, p_l2: 16 * 1024 * 1024, e_l1d: 64 * 1024, e_l2: 4 * 1024 * 1024,
            p_max_mhz: Some(4464.0), e_max_mhz: Some(2892.0),
        },
        model_name: "Mac mini".into(), model_id: "Mac16,10".into(), os_version: "27.2.1".into(),
        memory_total: 24 * gb, gpu_cores: Some(10), gpu_max_mhz: Some(1578.0),
    });
    let rate = 2;
    let n = history_length_for(rate);
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let per_core = [52.0, 39.0, 30.0, 20.0, 13.0, 8.0, 9.0, 3.0, 1.0, 1.0];
    let mhz = [2100.0, 2080.0, 2070.0, 2060.0, 2020.0, 1970.0, 1850.0, 1980.0, 1970.0, 2310.0];
    let mut h: HashMap<String, Arc<[f32]>> = HashMap::new();
    for (i, u) in per_core.iter().enumerate() { h.insert(keys::cpu_core(i), series(&mut rng, n, *u, 12.0, 40.0)); }
    h.insert(keys::CPU_TOTAL.into(), series(&mut rng, n, 18.0, 6.0, 25.0));
    h.insert(keys::MEMORY_PERCENT.into(), series(&mut rng, n, 75.0, 0.5, 0.0));
    h.insert(keys::MEMORY_PRESSURE.into(), series(&mut rng, n, 37.0, 0.5, 0.0));
    h.insert(keys::disk_active(0), series(&mut rng, n, 3.0, 3.0, 30.0));
    h.insert(keys::disk_read(0), series(&mut rng, n, 1.2e6, 1.0e6, 2.0e7));
    h.insert(keys::disk_write(0), series(&mut rng, n, 3.4e5, 3.0e5, 8.0e6));
    h.insert(keys::nic_recv("en0"), series(&mut rng, n, 48_000.0, 30_000.0, 400_000.0));
    h.insert(keys::nic_send("en0"), series(&mut rng, n, 44_500.0, 30_000.0, 200_000.0));
    h.insert(keys::GPU_USAGE.into(), series(&mut rng, n, 27.0, 8.0, 30.0));
    h.insert(keys::GPU_RENDERER.into(), series(&mut rng, n, 27.0, 8.0, 30.0));
    h.insert(keys::GPU_TILER.into(), series(&mut rng, n, 3.0, 2.0, 10.0));
    h.insert(keys::GPU_FREQ.into(), series(&mut rng, n, 763.0, 120.0, 600.0));
    h.insert(keys::GPU_MEMORY.into(), series(&mut rng, n, 0.8e9, 0.05e9, 0.0));
    h.insert(keys::ANE_ACTIVITY.into(), series(&mut rng, n, 0.0, 0.0, 900.0));
    h.insert(keys::POWER_SYSTEM.into(), series(&mut rng, n, 6.6, 1.0, 10.0));
    h.insert(keys::POWER_CPU.into(), series(&mut rng, n, 2.2, 0.8, 9.0));
    h.insert(keys::POWER_GPU.into(), series(&mut rng, n, 0.42, 0.2, 1.0));
    h.insert(keys::TEMP_P.into(), series(&mut rng, n, 58.6, 1.5, 8.0));
    h.insert(keys::TEMP_E.into(), series(&mut rng, n, 54.6, 1.0, 4.0));
    h.insert(keys::TEMP_GPU.into(), series(&mut rng, n, 50.5, 0.6, 2.0));
    h.insert(keys::FAN.into(), series(&mut rng, n, 1000.0, 0.0, 0.0));
    h.insert(keys::BATTERY_PERCENT.into(), series(&mut rng, n, 62.0, 0.3, 0.0));
    h.insert(keys::BATTERY_CHARGE.into(), series(&mut rng, n, 24.0, 3.0, 6.0));
    h.insert(keys::BATTERY_DRAIN.into(), Arc::from(vec![0.0f32; n]));
    h.insert(keys::BW_TOTAL.into(), series(&mut rng, n, 18.0, 3.0, 10.0));
    h.insert(keys::APPS_ENERGY.into(), series(&mut rng, n, 0.9, 0.2, 2.0));
    h.insert(keys::PORTS_OUT.into(), series(&mut rng, n, 6.5, 0.3, 1.0));
    h.insert(keys::MEMORY_COMPRESS.into(), series(&mut rng, n, 3.2e6, 1.5e6, 2.0e7));
    h.insert(keys::MEMORY_DECOMPRESS.into(), series(&mut rng, n, 1.1e6, 0.8e6, 8.0e6));
    h.insert(keys::MEMORY_SWAPOUT.into(), Arc::from(vec![0.0f32; n]));
    h.insert(keys::MEMORY_SWAPIN.into(), Arc::from(vec![0.0f32; n]));
    h.insert(keys::MEDIA_DECODE.into(), series(&mut rng, n, 46.0, 6.0, 10.0));
    h.insert(keys::MEDIA_SCALER.into(), series(&mut rng, n, 47.0, 6.0, 10.0));
    h.insert(keys::MEDIA_ENCODE.into(), Arc::from(vec![0.0f32; n]));
    h.insert(keys::BW_READ.into(), series(&mut rng, n, 11.0, 2.0, 6.0));
    h.insert(keys::BW_WRITE.into(), series(&mut rng, n, 7.5, 1.5, 4.0));
    h.insert(keys::bw_unit("EACC0"), series(&mut rng, n, 4.8, 0.8, 4.0));
    h.insert(keys::bw_unit("PACC0"), series(&mut rng, n, 6.2, 1.5, 10.0));
    h.insert(keys::bw_unit("AGX"), series(&mut rng, n, 3.1, 0.8, 6.0));
    h.insert(keys::bw_unit("ANE0"), series(&mut rng, n, 0.0, 0.0, 3.0));

    let snap = Arc::new(Snapshot {
        window_seconds: MAX_WINDOW_SECONDS as f64,
        samples_per_second: rate,
        time: Instant::now(),
        static_info: si,
        cpu: CpuSample {
            total: 18.0, per_core: per_core.to_vec(), core_mhz: Some(mhz.to_vec()), p_cluster_mhz: Some(1900.0), e_cluster_mhz: Some(2060.0),
            processes: 1041, threads: Some(5301), load_avg: [2.97, 2.87, 2.59], uptime: Duration::from_secs(3 * 86400 + 21 * 3600 + 34 * 60),
            p_temp: Some(TempPair { avg: 58.6, max: 62.2 }), e_temp: Some(TempPair { avg: 54.6, max: 59.8 }), power_w: Some(2.2), power_key: Some("PHPS"),
            // MOCK_THERMAL 有設時順便假裝正在降頻（上限的 91%）
            throttle: std::env::var("MOCK_THERMAL").ok().map(|_| 0.91),
        },
        memory: MemorySample {
            total: 24 * gb, app: (9.7 * gb as f64) as u64, wired: (3.7 * gb as f64) as u64, compressed: (4.7 * gb as f64) as u64,
            cached_files: (4.9 * gb as f64) as u64, free: gb, swap_used: 0, swap_total: 0, pressure: MemoryPressure::Normal,
            compress_bps: 3.2e6, decompress_bps: 1.1e6, swapout_bps: 0.0, swapin_bps: 0.0,
        },
        disks: vec![DiskSample {
            index: 0, model: "APPLE SSD AP0512Z".into(), active: 3.0, avg_response_ms: 0.4, read_bps: 1.31e7, write_bps: 4.67e5,
            capacity: 494_384_795_648, volume_used: Some(13_000_000_000), volume_free: Some(217_000_000_000), internal: true, temp: Some(43.8),
            smart: Some(SmartInfo { critical_warning: 0, temp_c: Some(31.0), available_spare: 100, spare_threshold: 99, percent_used: 1,
                bytes_read: 12_400_000_000_000, bytes_written: 6_800_000_000_000, power_cycles: 412, power_on_hours: 1830, unsafe_shutdowns: 4,
                media_errors: 0, error_log_entries: 0 }),
        }],
        nics: vec![NicSample {
            key: "en0".into(), name: "乙太網路".into(), kind: NicKind::Ethernet, send_bps: 44_500.0, recv_bps: 48_000.0,
            ipv4: Some("192.168.1.23".into()), ipv6: Some("2001:db8::1c2".into()), link_speed: 1_000_000_000, mac: "a1:b2:c3:d4:e5:f6".into(), wifi: None,
            errors: NicErrors { in_errors: 3, out_errors: 0, in_drops: 0, collisions: 0 }, errors_recent: true,
        }],
        gpu: Some(GpuSample {
            usage: 27.0, renderer: 27.0, tiler: 3.0, memory_used: 805_076_992, memory_alloc: 4_239_343_616, mhz: Some(763.0),
            power_w: Some(0.42), temp: Some(TempPair { avg: 50.5, max: 53.3 }),
        }),
        ane: Some(AneSample { activity: 0.0, source: AneSource::ActiveTime, interrupts_per_sec: Some(0.0) }),
        power: PowerSample {
            system_w: Some(6.6), fan_rpm: Some(1000.0), fan_min: Some(1000.0), fan_max: Some(4900.0),
            memory_temp: Some(TempPair { avg: 44.9, max: 48.5 }), thermal: match std::env::var("MOCK_THERMAL").as_deref() {
                Ok("fair") => ThermalState::Fair,
                Ok("serious") => ThermalState::Serious,
                Ok("critical") => ThermalState::Critical,
                _ => ThermalState::Nominal,
            },
        },
        battery: Some(BatterySample {
            percent: 62.0, state: ChargeState::Charging, external: true, voltage: 12.61, amperage_ma: 1900.0,
            remaining_mah: Some(2911), full_mah: Some(4696), design_mah: Some(4629), cycle_count: Some(4), design_cycles: Some(1000),
            minutes_to_empty: None, minutes_to_full: Some(74), temp: Some(31.2),
            adapter_name: Some("96W USB-C Power Adapter".into()), adapter_watts: Some(96.0), adapter_input_w: Some(38.4),
            system_load_w: Some(14.4), adapter_loss_w: Some(2.1),
            ports: vec![
                PortPower { index: 1, watts: 4.6, volts: 9.0, amps: 0.51, limit_w: Some(15.0), devices: Vec::new() },
                PortPower { index: 2, watts: 1.87, volts: 5.0, amps: 0.364, limit_w: Some(15.0), devices: vec!["iPhone".into()] },
            ],
        }),
        idle_seconds: Some(754.0),
        time_machine: Some(TimeMachineInfo { running: true, phase: Some("Copying".into()), percent: Some(42.0), remaining_secs: Some(540.0), copied_bytes: Some(460_000_000),
            last_backup: Some(std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 3600)), destination: Some("/Volumes/TimeMachine".into()), disk_index: Some(0) }),
        av: Some(AvUsage { mic_apps: vec!["FaceTime".into()], playing_apps: vec!["FaceTime".into(), "Music".into()], cameras: vec![("FaceTime HD 相機".into(), true)] }),
        sleep_blockers: vec![SleepBlocker { app: "Music".into(), pid: 812, kind: "阻止系統睡眠".into(), reason: "Playing audio".into(), seconds: Some(1520.0) }],
        apps: Some(AppsSample {
            apps: vec![
                AppUsage { name: "Visual Studio Code".into(), processes: 14, cpu_known: true, cpu_percent: 23.4, gpu_percent: 6.2, energy_w: 0.62, memory: 1_900_000_000, disk_read_bps: 0.0, disk_write_bps: 41_000.0, net_in_bps: 15_600.0, net_out_bps: 2_100.0 },
                AppUsage { name: "Safari".into(), processes: 9, cpu_known: true, cpu_percent: 12.1, gpu_percent: 11.8, energy_w: 0.31, memory: 2_400_000_000, disk_read_bps: 120_000.0, disk_write_bps: 8_000.0, net_in_bps: 12_900_000.0, net_out_bps: 356_000.0 },
                AppUsage { name: "OSView".into(), processes: 1, cpu_known: true, cpu_percent: 14.0, gpu_percent: 3.1, energy_w: 0.019, memory: 245_000_000, disk_read_bps: 0.0, disk_write_bps: 0.0, net_in_bps: 0.0, net_out_bps: 0.0 },
                AppUsage { name: "Music".into(), processes: 2, cpu_known: true, cpu_percent: 1.2, gpu_percent: 0.0, energy_w: 0.008, memory: 310_000_000, disk_read_bps: 0.0, disk_write_bps: 0.0, net_in_bps: 0.0, net_out_bps: 0.0 },
                AppUsage { name: "Finder".into(), processes: 1, cpu_known: true, cpu_percent: 0.3, gpu_percent: 0.0, energy_w: 0.002, memory: 180_000_000, disk_read_bps: 0.0, disk_write_bps: 0.0, net_in_bps: 0.0, net_out_bps: 0.0 },
                AppUsage { name: "WindowServer".into(), processes: 1, cpu_known: false, cpu_percent: 0.0, gpu_percent: 18.5, energy_w: 0.0, memory: 0, disk_read_bps: 0.0, disk_write_bps: 0.0, net_in_bps: 0.0, net_out_bps: 0.0 },
                AppUsage { name: "mDNSResponder".into(), processes: 1, cpu_known: false, cpu_percent: 0.0, gpu_percent: 0.0, energy_w: 0.0, memory: 0, disk_read_bps: 0.0, disk_write_bps: 0.0, net_in_bps: 31_000.0, net_out_bps: 12_000.0 },
            ],
            readable: 614, total: 939, others_cpu_percent: Some(9.6), energy_total_w: 0.98,
        }),
        ports: vec![
            PortInfo { id: "Port-MagSafe 3@1".into(), kind: "MagSafe 3".into(), number: 1, connected: true, transports: vec![],
                supported: vec![], power_in: Some(PowerContract { watts: 96.0, volts: 20.0, amps: 4.8 }), devices: vec![], displays: vec![] },
            PortInfo { id: "Port-USB-C@1".into(), kind: "USB-C".into(), number: 1, connected: true, transports: vec!["USB3".into(), "DisplayPort".into()],
                supported: vec!["USB2".into(), "USB3".into(), "CIO".into(), "DisplayPort".into()], power_in: None,
                devices: vec![UsbDevice { name: "USB3.1 Hub 上的 SD 讀卡機".into(), vendor: "Realtek".into(), speed_bps: 5_000_000_000 }],
                displays: vec![PortDisplay { name: "LG HDR 4K".into(), link: "5.4 Gbps (HBR2)".into(), lanes: 4 }] },
            PortInfo { id: "Port-USB-C@2".into(), kind: "USB-C".into(), number: 2, connected: true, transports: vec!["USB2".into()],
                supported: vec!["USB2".into(), "USB3".into(), "CIO".into(), "DisplayPort".into()], power_in: None,
                devices: vec![UsbDevice { name: "iPhone".into(), vendor: "Apple Inc.".into(), speed_bps: 480_000_000 }], displays: vec![] },
        ],
        media: Some(MediaSample { encode: 0.0, decode: 46.0, scaler: 47.0, jpeg: Some(0.0) }),
        displays: vec![DisplayInfo { id: 1, name: "Color LCD".into(), kind: "內建 Liquid Retina".into(), builtin: true, main: true,
            resolution: Some((1470, 956)), pixels: Some((2940, 1912)), refresh_hz: Some(60.0), brightness: Some(52.0) }],
        bluetooth: Some(vec![
            BluetoothDevice { name: "AirPods Pro".into(), kind: "耳機".into(), batteries: vec![
                BluetoothBattery { part: "左耳".into(), percent: 100.0 },
                BluetoothBattery { part: "右耳".into(), percent: 96.0 },
                BluetoothBattery { part: "充電盒".into(), percent: 18.0 },
            ] },
            BluetoothDevice { name: "Magic Mouse".into(), kind: "滑鼠".into(), batteries: vec![BluetoothBattery { part: "電量".into(), percent: 64.0 }] },
        ]),
        bandwidth: Some(BandwidthSample {
            total_gbps: 18.4, read_gbps: Some(11.6), write_gbps: Some(7.9), total_clipped: false,
            units: vec![
                BandwidthUnit { name: "EACC0".into(), gbps: 4.81, clipped: false },
                BandwidthUnit { name: "PACC0".into(), gbps: 6.24, clipped: false },
                BandwidthUnit { name: "AGX".into(), gbps: 3.12, clipped: false },
                BandwidthUnit { name: "ANE0".into(), gbps: 0.0, clipped: false },
                BandwidthUnit { name: "DISP".into(), gbps: 0.6, clipped: false },
                BandwidthUnit { name: "ANS".into(), gbps: 0.12, clipped: false },
            ],
        }),
        history: Arc::new(h),
    });

    let mut dash = Dashboard::new();
    for page in dashboard::page_list(&snap) {
        let mut surface = surfaces::raster_n32_premul(((width * scale) as i32, (height * scale) as i32)).unwrap();
        let canvas = surface.canvas();
        canvas.scale((scale, scale));
        dash.selected = page.clone();
        dash.draw(canvas, Size::new(width, height), Some(&snap), snap.time);
        let data = surface.image_snapshot().encode(None, EncodedImageFormat::PNG, 100).unwrap();
        let name = format!("{:?}{}.png", page.kind, page.id);
        std::fs::write(dir.join(name), data.as_bytes()).unwrap();
    }

    // 電池頁的另外兩種狀態：用電池（低電量、放電中）與接著電源但未充電；以及沒有電池的機型不列電池頁
    let mut drain_hist = (*snap.history).clone();
    drain_hist.insert(keys::BATTERY_PERCENT.into(), series(&mut rng, n, 15.0, 0.3, 0.0));
    drain_hist.insert(keys::BATTERY_CHARGE.into(), Arc::from(vec![0.0f32; n]));
    drain_hist.insert(keys::BATTERY_DRAIN.into(), series(&mut rng, n, 9.0, 2.0, 12.0));
    let base = snap.battery.clone().unwrap();
    let variants = [
        ("BatteryDischarging", BatterySample {
            percent: 15.0, state: ChargeState::Discharging, external: false, amperage_ma: -720.0, minutes_to_full: None, minutes_to_empty: Some(95),
            adapter_name: None, adapter_watts: None, adapter_input_w: None, adapter_loss_w: None, system_load_w: Some(9.1), ports: Vec::new(),
            ..base.clone()
        }, drain_hist),
        ("BatteryNotCharging", BatterySample {
            percent: 90.0, state: ChargeState::NotCharging, amperage_ma: 0.0, minutes_to_full: None, adapter_name: Some("40W Pwr Adapter 60W Max".into()),
            adapter_watts: Some(60.0), adapter_input_w: Some(21.7), system_load_w: Some(21.7), adapter_loss_w: Some(1.7),
            ports: vec![PortPower { index: 2, watts: 1.87, volts: 5.0, amps: 0.364, limit_w: Some(15.0), devices: Vec::new() }], ..base.clone()
        }, (*snap.history).clone()),
    ];
    for (name, b, hist) in variants {
        let v = Arc::new(Snapshot { battery: Some(b), history: Arc::new(hist), ..(*snap).clone() });
        let mut surface = surfaces::raster_n32_premul(((width * scale) as i32, (height * scale) as i32)).unwrap();
        let canvas = surface.canvas();
        canvas.scale((scale, scale));
        let mut dash = Dashboard::new();
        dash.selected = dashboard::PageRef::new(dashboard::PageKind::Battery, "");
        dash.draw(canvas, Size::new(width, height), Some(&v), v.time);
        let data = surface.image_snapshot().encode(None, EncodedImageFormat::PNG, 100).unwrap();
        std::fs::write(dir.join(format!("{name}.png")), data.as_bytes()).unwrap();
    }
    // 記憶體頻寬：CPU 效能核心與總量碰到刻度上限
    let mut clip_hist = (*snap.history).clone();
    clip_hist.insert(keys::BW_TOTAL.into(), series(&mut rng, n, 118.0, 6.0, 0.0));
    clip_hist.insert(keys::bw_unit("PACC0"), Arc::from(vec![32.0f32; n]));
    clip_hist.insert(keys::BW_READ.into(), series(&mut rng, n, 65.0, 4.0, 0.0));
    clip_hist.insert(keys::BW_WRITE.into(), series(&mut rng, n, 53.0, 4.0, 0.0));
    let clipped = BandwidthSample {
        total_gbps: 128.0, read_gbps: Some(70.0), write_gbps: Some(58.0), total_clipped: true,
        units: vec![
            BandwidthUnit { name: "PACC0".into(), gbps: 32.0, clipped: true },
            BandwidthUnit { name: "EACC0".into(), gbps: 1.7, clipped: false },
            BandwidthUnit { name: "AGX".into(), gbps: 0.4, clipped: false },
        ],
    };
    let v = Arc::new(Snapshot { bandwidth: Some(clipped), history: Arc::new(clip_hist), ..(*snap).clone() });
    let mut surface = surfaces::raster_n32_premul(((width * scale) as i32, (height * scale) as i32)).unwrap();
    surface.canvas().scale((scale, scale));
    let mut dash = Dashboard::new();
    dash.selected = dashboard::PageRef::new(dashboard::PageKind::Bandwidth, "");
    dash.draw(surface.canvas(), Size::new(width, height), Some(&v), v.time);
    let data = surface.image_snapshot().encode(None, EncodedImageFormat::PNG, 100).unwrap();
    std::fs::write(dir.join("BandwidthClipped.png"), data.as_bytes()).unwrap();

    // App 排行：還沒有任何 App（清單空的）
    let empty = Arc::new(Snapshot { apps: Some(AppsSample { apps: Vec::new(), readable: 0, total: 0, others_cpu_percent: None, energy_total_w: 0.0 }), ..(*snap).clone() });
    let mut surface = surfaces::raster_n32_premul(((width * scale) as i32, (height * scale) as i32)).unwrap();
    surface.canvas().scale((scale, scale));
    let mut dash = Dashboard::new();
    dash.selected = dashboard::PageRef::new(dashboard::PageKind::Apps, "");
    dash.draw(surface.canvas(), Size::new(width, height), Some(&empty), empty.time);
    let data = surface.image_snapshot().encode(None, EncodedImageFormat::PNG, 100).unwrap();
    std::fs::write(dir.join("AppsEmpty.png"), data.as_bytes()).unwrap();

    // 側欄項目太多（再加三張網卡、一顆外接磁碟）時，最小視窗高度（內容區 720）下要全部塞得進去
    let mut crowded = (*snap).clone();
    for k in ["en5", "en7", "bridge0"] {
        crowded.nics.push(NicSample { key: k.into(), ..snap.nics[0].clone() });
    }
    crowded.disks.push(DiskSample { index: 4, internal: false, model: "Samsung T7".into(), ..snap.disks[0].clone() });
    let mut surface = surfaces::raster_n32_premul(((1240.0 * scale) as i32, (720.0 * scale) as i32)).unwrap();
    surface.canvas().scale((scale, scale));
    let mut dash = Dashboard::new();
    dash.draw(surface.canvas(), Size::new(1240.0, 720.0), Some(&Arc::new(crowded)), snap.time);
    let data = surface.image_snapshot().encode(None, EncodedImageFormat::PNG, 100).unwrap();
    std::fs::write(dir.join("SidebarCrowded.png"), data.as_bytes()).unwrap();

    let desktop = Snapshot { battery: None, bandwidth: None, apps: None, ports: Vec::new(), bluetooth: None, ..(*snap).clone() };
    let pages = dashboard::page_list(&desktop);
    assert!(pages.iter().all(|p| p.kind != dashboard::PageKind::Battery), "沒有電池時不該列電池頁");
    assert!(pages.iter().all(|p| p.kind != dashboard::PageKind::Bandwidth), "沒有 PMP 時不該列記憶體頻寬頁");
    assert!(pages.iter().all(|p| p.kind != dashboard::PageKind::Ports), "讀不到連接埠時不該列連接埠頁");
}
