//! 網路介面卡列舉（取代 C# 版的 System.Net.NetworkInformation.NetworkInterface）：
//! 用 GetAdaptersAddresses 取得名稱、描述、類型、狀態、連線速度與 IP，並提供 PDH 執行個體名稱的對應規則。

use std::net::{Ipv4Addr, Ipv6Addr};

use windows::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_INCLUDE_ALL_INTERFACES, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
    GAA_FLAG_SKIP_MULTICAST, GET_ADAPTERS_ADDRESSES_FLAGS, IP_ADAPTER_ADDRESSES_LH,
};

use crate::snapshot::NicKind;

/// 作業系統回報的一張網路介面卡（含虛擬與篩選器子介面）。
#[derive(Clone, Debug)]
pub(crate) struct AdapterInfo {
    /// 介面名稱（FriendlyName，例如「乙太網路」）。
    pub name: String,
    /// 介面卡描述（例如「Realtek PCIe 2.5GbE Family Controller」）。
    pub description: String,
    /// IANA ifType 數值（6 乙太網路、71 無線等）。
    pub if_type: u32,
    /// IF_OPER_STATUS 數值（1 是 Up）。
    pub oper_status: i32,
    /// 接收方向連線速度（位元/秒）；系統回報「不明」（全 1）時是 u64::MAX。
    pub receive_link_speed: u64,
    /// 所有單播位址的文字（IPv4、IPv6 依系統順序；IPv6 帶區域編號，與 .NET 的寫法一致）。
    pub addresses: Vec<String>,
    /// 第一個 IPv4 位址。
    pub ipv4: Option<String>,
    /// 第一個 IPv6 位址（不論是否 link-local，與 C# 版實際行為一致）。
    pub ipv6: Option<String>,
}

impl AdapterInfo {
    /// 是否處於 Up 狀態。
    pub fn is_up(&self) -> bool {
        self.oper_status == 1
    }

    /// 依 ifType 分成畫面用的種類：無線 → WiFi；乙太網路、Gigabit、FastEthernetT → Ethernet；其餘 Other。
    pub fn kind(&self) -> NicKind {
        match self.if_type {
            71 => NicKind::WiFi,
            6 | 117 | 62 => NicKind::Ethernet,
            _ => NicKind::Other,
        }
    }

    /// 連線速度（位元/秒）；不明時回傳 0。
    pub fn link_speed(&self) -> u64 {
        if self.receive_link_speed == u64::MAX { 0 } else { self.receive_link_speed }
    }

    /// PDH「Network Interface」執行個體名稱：把描述裡的 ( ) # / \ 換成 [ ] _ _ _。
    pub fn pdh_name(&self) -> String {
        self.description
            .chars()
            .map(|c| match c {
                '(' => '[',
                ')' => ']',
                '#' | '/' | '\\' => '_',
                other => other,
            })
            .collect()
    }

    /// .NET 風格的介面類型名稱（探測輸出用）；沒列到的類型顯示數字。
    pub fn type_name(&self) -> String {
        match self.if_type {
            6 => "Ethernet".into(),
            71 => "Wireless80211".into(),
            24 => "Loopback".into(),
            131 => "Tunnel".into(),
            23 => "Ppp".into(),
            117 => "GigabitEthernet".into(),
            62 => "FastEthernetT".into(),
            other => format!("ifType{other}"),
        }
    }

    /// .NET 風格的狀態名稱（探測輸出用）。
    pub fn status_name(&self) -> &'static str {
        match self.oper_status {
            1 => "Up",
            2 => "Down",
            3 => "Testing",
            4 => "Unknown",
            5 => "Dormant",
            6 => "NotPresent",
            7 => "LowerLayerDown",
            _ => "Unknown",
        }
    }
}

/// 【行為】列舉所有介面卡（含篩選器子介面與未連線者）；呼叫失敗回傳空清單。
pub(crate) fn list_adapters() -> Vec<AdapterInfo> {
    let flags = GET_ADAPTERS_ADDRESSES_FLAGS(
        GAA_FLAG_INCLUDE_ALL_INTERFACES.0 | GAA_FLAG_SKIP_ANYCAST.0 | GAA_FLAG_SKIP_MULTICAST.0 | GAA_FLAG_SKIP_DNS_SERVER.0,
    );
    let mut size = 16 * 1024u32;
    // 介面卡數量會變，ERROR_BUFFER_OVERFLOW（111）時依回報大小重配再試，最多幾輪
    for _ in 0..4 {
        let mut storage = vec![0u64; (size as usize).div_ceil(8)];
        let first = storage.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
        let rc = unsafe { GetAdaptersAddresses(0, flags, None, Some(first), &mut size) };
        if rc == 111 {
            continue;
        }
        if rc != 0 {
            return Vec::new();
        }
        let mut list = Vec::new();
        let mut cur = first as *const IP_ADAPTER_ADDRESSES_LH;
        while !cur.is_null() {
            let a = unsafe { &*cur };
            list.push(read_adapter(a));
            cur = a.Next;
        }
        return list;
    }
    Vec::new()
}

fn read_adapter(a: &IP_ADAPTER_ADDRESSES_LH) -> AdapterInfo {
    let text = |p: windows::core::PWSTR| if p.is_null() { String::new() } else { unsafe { p.to_string() }.unwrap_or_default() };
    let mut addresses = Vec::new();
    let (mut ipv4, mut ipv6) = (None, None);
    let mut u = a.FirstUnicastAddress;
    while !u.is_null() {
        let ua = unsafe { &*u };
        let sa = ua.Address.lpSockaddr as *const u8;
        if !sa.is_null() {
            let family = unsafe { u16::from_le_bytes([*sa, *sa.add(1)]) };
            let bytes = |from: usize, n: usize| unsafe { std::slice::from_raw_parts(sa.add(from), n) };
            if family == 2 {
                let b = bytes(4, 4);
                let s = Ipv4Addr::new(b[0], b[1], b[2], b[3]).to_string();
                ipv4.get_or_insert_with(|| s.clone());
                addresses.push(s);
            } else if family == 23 {
                let b: [u8; 16] = bytes(8, 16).try_into().unwrap();
                let scope = u32::from_le_bytes(bytes(24, 4).try_into().unwrap());
                let mut s = Ipv6Addr::from(b).to_string();
                if scope != 0 {
                    s = format!("{s}%{scope}");
                }
                ipv6.get_or_insert_with(|| s.clone());
                addresses.push(s);
            }
        }
        u = ua.Next;
    }
    AdapterInfo {
        name: text(a.FriendlyName),
        description: text(a.Description),
        if_type: a.IfType,
        oper_status: a.OperStatus.0,
        receive_link_speed: a.ReceiveLinkSpeed,
        addresses,
        ipv4,
        ipv6,
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 PDH 的 Network Interface 執行個體名稱是介面卡「描述」把 ( ) # / \ 換成 [ ] _ _ _；多個介面卡同描述時以第一個為準（C# 版 TryAdd）。
//   本機實測 PDH 只有 2 個執行個體（Realtek PCIe 2.5GbE、Realtek 8812AU 無線），其餘 vEthernet、篩選器子介面都不在 PDH 裡。
// 2026-12-10 要加 GAA_FLAG_INCLUDE_ALL_INTERFACES 才會列出「…-WFP Native MAC Layer LightWeight Filter-0000」這類子介面，與 C# 探測輸出一致（無此旗標只有主介面）。
// 2026-12-10 C# 版 IPv6 的選取邏輯寫了「優先非 link-local」，但兩個分支都是 v6 ??=，實際行為是取第一個 IPv6；這裡照實際行為（ipv6 = 第一個）。
// 2026-12-10 速度：.NET 的 NetworkInterface.Speed 取 ReceiveLinkSpeed，不明時為 -1；snapshot 的 link_speed 不明時是 0。
// #endregion
