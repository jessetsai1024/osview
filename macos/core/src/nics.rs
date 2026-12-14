//! 網路介面：每次取樣用 sysctl NET_RT_IFLIST2 讀 64 位元的收送位元組累計值；
//! 介面清單（顯示名稱、種類、IP、MAC）每 10 秒用 getifaddrs 與 SystemConfiguration 重新整理一次。

use std::collections::HashMap;
use std::ffi::CStr;
use std::time::{Duration, Instant};

use core_foundation::base::TCFType;
use core_foundation::string::CFString;
use core_foundation_sys::array::CFArrayRef;
use core_foundation_sys::base::CFTypeRef;

use crate::ffi::*;
use osview_model::{NicErrors, NicKind, NicSample};

/// 介面清單多久重新整理一次。
const REFRESH: Duration = Duration::from_secs(10);
/// 錯誤計數在這段時間內變多過，就算「最近有錯誤」。
const ERRORS_RECENT: Duration = Duration::from_secs(60);

/// 一張網卡的累計值（來自 if_data64）。
#[derive(Clone, Copy, Default)]
struct Counters {
    ibytes: u64,
    obytes: u64,
    baudrate: u64,
    /// 收到的壞封包、送不出去的封包、收進來就被丟掉的封包、碰撞次數（介面啟用以來的累計）。
    errors: NicErrors,
}

struct Nic {
    key: String,
    index: u32,
    name: String,
    kind: NicKind,
    ipv4: Option<String>,
    ipv6: Option<String>,
    mac: String,
    prev: Option<(Counters, Instant)>,
    last: (f64, f64),
    /// 錯誤計數最近一次變多的時刻。
    errors_grew_at: Option<Instant>,
}

/// 【職責】追蹤「實體、已連線、有 IP」的網路介面與各自上一次的累計值，產生每次取樣的 NicSample。
/// 【生命週期】Engine 持有一個；第一次 sample 時列舉介面，之後每 10 秒重新列舉（同一個 BSD 名稱保留上一次累計值）。
/// 【執行緒】只在取樣執行緒上用。
pub(crate) struct NicTracker {
    nics: Vec<Nic>,
    refreshed: Option<Instant>,
    buf: Vec<u8>,
}

impl NicTracker {
    /// 建立空的追蹤器；第一次 sample 才列舉介面。
    pub fn new() -> NicTracker {
        NicTracker { nics: Vec::new(), refreshed: None, buf: Vec::new() }
    }

    /// 【行為】讀所有介面的 64 位元累計值，跟上一次相減，回傳依 BSD 名稱排序的 NicSample。
    ///   錯誤封包給累計數，並標出最近 ERRORS_RECENT 內有沒有變多。
    ///   介面第一次出現時速率給 0；連線速度取 ifi_baudrate（位元/秒，不明時 0）。
    pub fn sample(&mut self) -> Vec<NicSample> {
        if self.refreshed.is_none_or(|t| t.elapsed() >= REFRESH) {
            self.refresh();
        }
        let counters = read_counters(&mut self.buf);
        let now = Instant::now();
        let mut out = Vec::with_capacity(self.nics.len());
        for n in &mut self.nics {
            let cur = counters.get(&n.index).copied();
            if let (Some(c), Some((p, _))) = (cur, n.prev)
                && c.errors.total() > p.errors.total()
            {
                n.errors_grew_at = Some(now);
            }
            let (send, recv) = match (cur, n.prev) {
                (Some(c), Some((p, t0))) => {
                    let secs = now.duration_since(t0).as_secs_f64();
                    if secs > 0.0 {
                        n.last = (c.obytes.saturating_sub(p.obytes) as f64 / secs, c.ibytes.saturating_sub(p.ibytes) as f64 / secs);
                    }
                    n.last
                }
                _ => (0.0, 0.0),
            };
            if let Some(c) = cur {
                n.prev = Some((c, now));
            }
            out.push(NicSample {
                key: n.key.clone(),
                name: n.name.clone(),
                kind: n.kind,
                wifi: None, // engine 用感測器執行緒讀的 Wi-Fi 狀態補上
                send_bps: send,
                recv_bps: recv,
                ipv4: n.ipv4.clone(),
                ipv6: n.ipv6.clone(),
                link_speed: cur.map_or(0, |c| c.baudrate),
                mac: n.mac.clone(),
                errors: cur.map(|c| c.errors).unwrap_or_default(),
                errors_recent: n.errors_grew_at.is_some_and(|t| now.duration_since(t) < ERRORS_RECENT),
            });
        }
        out
    }

    /// 重新列舉介面：getifaddrs 取旗標、IP、MAC，SystemConfiguration 取顯示名稱與種類。
    fn refresh(&mut self) {
        self.refreshed = Some(Instant::now());
        let addrs = interface_addresses();
        let sc = sc_interfaces();
        let mut old: Vec<Nic> = std::mem::take(&mut self.nics);
        let mut fresh = Vec::new();
        for (key, a) in addrs {
            if !is_candidate(&key) || a.flags & (libc::IFF_UP as u32) == 0 || a.flags & (libc::IFF_RUNNING as u32) == 0 {
                continue;
            }
            if a.ipv4.is_none() && a.ipv6_global.is_none() {
                continue;
            }
            let index = {
                let c = std::ffi::CString::new(key.clone()).unwrap_or_default();
                unsafe { libc::if_nametoindex(c.as_ptr()) }
            };
            if index == 0 {
                continue;
            }
            let sc_info = sc.get(&key).cloned();
            let (name, kind) = sc_info.as_ref().map_or_else(|| (key.clone(), NicKind::Other), |i| (i.name.clone(), i.kind));
            // getifaddrs 對一般行程給的是遮蔽過的 02:00:00:00:00:00，優先用 SystemConfiguration 的硬體位址
            let mac = sc_info.map(|i| i.mac).filter(|m| !m.is_empty()).unwrap_or(a.mac);
            let prev = old.iter().position(|n| n.key == key && n.index == index).map(|i| old.swap_remove(i));
            fresh.push(Nic {
                key,
                index,
                name,
                kind,
                ipv4: a.ipv4,
                ipv6: a.ipv6_global.or(a.ipv6_link),
                mac,
                prev: prev.as_ref().and_then(|p| p.prev),
                errors_grew_at: prev.as_ref().and_then(|p| p.errors_grew_at),
                last: prev.map_or((0.0, 0.0), |p| p.last),
            });
        }
        fresh.sort_by_key(|n| natural_key(&n.key));
        self.nics = fresh;
    }
}

/// 名稱是不是可能的實體網卡：en 開頭，且不是已知的虛擬介面前綴。
fn is_candidate(name: &str) -> bool {
    const EXCLUDED: [&str; 9] = ["lo", "utun", "awdl", "llw", "bridge", "anpi", "ap", "gif", "stf"];
    name.starts_with("en") && !EXCLUDED.iter().any(|p| name.starts_with(p))
}

/// 排序用：字母部分、數字部分分開比，讓 en2 排在 en10 前面。
fn natural_key(name: &str) -> (String, u32) {
    let digits = name.trim_start_matches(|c: char| !c.is_ascii_digit());
    (name[..name.len() - digits.len()].to_string(), digits.parse().unwrap_or(0))
}

#[derive(Default)]
struct Addr {
    flags: u32,
    ipv4: Option<String>,
    ipv6_global: Option<String>,
    ipv6_link: Option<String>,
    mac: String,
}

/// getifaddrs：每個介面的旗標、第一個 IPv4、IPv6（分 link-local 與其他）、MAC。
fn interface_addresses() -> HashMap<String, Addr> {
    let mut out: HashMap<String, Addr> = HashMap::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return out;
    }
    let mut p = head;
    while !p.is_null() {
        let ifa = unsafe { &*p };
        p = ifa.ifa_next;
        let name = unsafe { CStr::from_ptr(ifa.ifa_name) }.to_string_lossy().into_owned();
        let e = out.entry(name).or_default();
        e.flags = ifa.ifa_flags;
        if ifa.ifa_addr.is_null() {
            continue;
        }
        let family = unsafe { (*ifa.ifa_addr).sa_family } as i32;
        match family {
            libc::AF_INET => {
                let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
                let ip = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                e.ipv4.get_or_insert(ip.to_string());
            }
            libc::AF_INET6 => {
                let sin6 = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in6) };
                let ip = std::net::Ipv6Addr::from(sin6.sin6_addr.s6_addr);
                if ip.segments()[0] & 0xffc0 == 0xfe80 {
                    e.ipv6_link.get_or_insert(ip.to_string());
                } else {
                    e.ipv6_global.get_or_insert(ip.to_string());
                }
            }
            libc::AF_LINK => {
                let sdl = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_dl) };
                let (nlen, alen) = (sdl.sdl_nlen as usize, sdl.sdl_alen as usize);
                if alen == 6 {
                    // sdl_data 宣告只有 12 位元組，實際長度看 sdl_len；用原始指標讀
                    let base = sdl.sdl_data.as_ptr() as *const u8;
                    let bytes = unsafe { std::slice::from_raw_parts(base.add(nlen), alen) };
                    e.mac = bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":");
                }
            }
            _ => {}
        }
    }
    unsafe { libc::freeifaddrs(head) };
    out
}

/// SystemConfiguration 對一張介面的描述。
#[derive(Clone)]
struct ScInfo {
    name: String,
    kind: NicKind,
    mac: String,
}

/// SystemConfiguration：BSD 名稱 → 顯示名稱、種類、硬體位址。
fn sc_interfaces() -> HashMap<String, ScInfo> {
    let mut out = HashMap::new();
    let all = CfOwned(unsafe { SCNetworkInterfaceCopyAll() } as CFTypeRef);
    let wifi = unsafe { CFString::wrap_under_get_rule(kSCNetworkInterfaceTypeIEEE80211) }.to_string();
    let ether = unsafe { CFString::wrap_under_get_rule(kSCNetworkInterfaceTypeEthernet) }.to_string();
    array_for_each(all.get() as CFArrayRef, |iface| {
        let bsd = cf_to_string(unsafe { SCNetworkInterfaceGetBSDName(iface) });
        if bsd.is_empty() {
            return;
        }
        let name = cf_to_string(unsafe { SCNetworkInterfaceGetLocalizedDisplayName(iface) });
        let ty = cf_to_string(unsafe { SCNetworkInterfaceGetInterfaceType(iface) });
        // iPhone／iPad 的 USB 網路共享在 SystemConfiguration 裡是乙太網路，名稱是「iPhone USB」「iPad USB」
        let hotspot = name.starts_with("iPhone") || name.starts_with("iPad");
        let kind = if ty == wifi {
            NicKind::WiFi
        } else if ty == ether && hotspot {
            NicKind::Hotspot
        } else if ty == ether {
            NicKind::Ethernet
        } else {
            NicKind::Other
        };
        let mac = cf_to_string(unsafe { SCNetworkInterfaceGetHardwareAddressString(iface) }).to_lowercase();
        out.insert(bsd.clone(), ScInfo { name: if name.is_empty() { bsd } else { name }, kind, mac });
    });
    out
}

/// sysctl NET_RT_IFLIST2：介面編號 → 64 位元累計值。buf 重複使用，避免每次配置。
fn read_counters(buf: &mut Vec<u8>) -> HashMap<u32, Counters> {
    let mut out = HashMap::new();
    let mut mib = [libc::CTL_NET, libc::PF_ROUTE, 0, 0, libc::NET_RT_IFLIST2, 0];
    let mut len: usize = 0;
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 6, std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0) } != 0 {
        return out;
    }
    // 兩次呼叫之間介面可能變多，多留一點空間
    len += len / 8;
    if buf.len() < len {
        buf.resize(len, 0);
    }
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 6, buf.as_mut_ptr() as *mut _, &mut len, std::ptr::null_mut(), 0) } != 0 {
        return out;
    }
    let mut off = 0usize;
    let hdr = size_of::<libc::if_msghdr2>();
    while off + 4 <= len {
        let msglen = u16::from_ne_bytes([buf[off], buf[off + 1]]) as usize;
        if msglen == 0 {
            break;
        }
        let ty = buf[off + 3] as i32;
        if ty == libc::RTM_IFINFO2 && off + hdr <= len {
            let m: libc::if_msghdr2 = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(off) as *const libc::if_msghdr2) };
            let d = m.ifm_data;
            let errors = NicErrors { in_errors: d.ifi_ierrors, out_errors: d.ifi_oerrors, in_drops: d.ifi_iqdrops, collisions: d.ifi_collisions };
            out.insert(m.ifm_index as u32, Counters { ibytes: d.ifi_ibytes, obytes: d.ifi_obytes, baudrate: d.ifi_baudrate, errors });
        }
        off += msglen;
    }
    out
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 不用 getifaddrs 的 if_data 算速率：那是 32 位元計數器，4 GB 就溢位。累計值一律走 NET_RT_IFLIST2 的 if_data64。
// 2026-12-10 這台 en5、en6、en8、Thunderbolt 的 en2～en4 都是 UP、RUNNING 但沒連線，旗標分不出來，
//   所以「已連線」用「有 IPv4 或非 link-local 的 IPv6」判斷。if_msghdr2 是 packed(4)，一律 read_unaligned。
// 2026-12-10 getifaddrs 的 AF_LINK 對非 root 行程回遮蔽過的 MAC（02:00:00:00:00:00），SCNetworkInterfaceGetHardwareAddressString 才是真的。
// 2026-12-10 GetLocalizedDisplayName 依「本行程的 bundle 語系」翻譯；沒有 Info.plist／.lproj 的命令列程式拿到的是英文 "Ethernet"。
// #endregion
