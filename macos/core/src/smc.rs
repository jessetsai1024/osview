//! SMC（系統管理控制器）：Mac 上管溫度、風扇、電源的小晶片。用四個字元的鍵名讀值，例如 "F0Ac" 是 0 號風扇目前轉速。
//! 從 probe/src/smc.rs 移植，多了「先查好鍵的型別、之後只讀值」的快速路徑，給每秒讀幾十個鍵的感測器執行緒用。

use std::ffi::c_void;

use crate::ffi::*;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct KeyInfo {
    data_size: u32,
    data_type: u32,
    data_attributes: u8,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct KeyData {
    key: u32,
    vers: [u8; 6],
    plimit: [u8; 16],
    key_info: KeyInfo,
    result: u8,
    status: u8,
    data8: u8,
    data32: u32,
    bytes: [u8; 32],
}

const CMD_READ: u8 = 5;
const CMD_KEY_AT_INDEX: u8 = 8;
const CMD_KEY_INFO: u8 = 9;

/// 【職責】一個已查過型別與大小的 SMC 鍵；之後讀值只要一次呼叫（read_key），不用每次再問型別。
#[derive(Clone, Copy)]
pub(crate) struct Key {
    code: u32,
    info: KeyInfo,
}

impl Key {
    /// 四字元型別名，例如 "flt "、"ui8 "。
    pub fn kind(&self) -> String {
        fourcc_str(self.info.data_type)
    }
}

/// 【行為】依型別把原始位元組換成數字；"flt " 是小端 f32，"ui8 /ui16/ui32" 是大端整數，"sp78" 是有號 8.8 定點，
///   "fpe2" 是無號 14.2 定點。其他型別或長度不夠回 None。
fn decode(kind: u32, b: &[u8]) -> Option<f64> {
    match &kind.to_be_bytes() {
        b"flt " if b.len() >= 4 => Some(f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64),
        b"ui8 " if !b.is_empty() => Some(b[0] as f64),
        b"ui16" if b.len() >= 2 => Some(u16::from_be_bytes([b[0], b[1]]) as f64),
        b"ui32" if b.len() >= 4 => Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f64),
        b"sp78" if b.len() >= 2 => Some(i16::from_be_bytes([b[0], b[1]]) as f64 / 256.0),
        b"fpe2" if b.len() >= 2 => Some(u16::from_be_bytes([b[0], b[1]]) as f64 / 4.0),
        _ => None,
    }
}

/// 【職責】開著的 SMC 連線。
/// 【生命週期】open 成功後可重複讀；Drop 時關閉連線。不需要管理員權限。
/// 【執行緒】只由感測器執行緒（或 load_everything_now 的呼叫端，在感測器執行緒啟動前）使用。
pub(crate) struct Smc {
    conn: io_object_t,
}

// SAFETY：連線代號是 Mach port，IOConnectCallStructMethod 可從任何執行緒呼叫；Smc 不可複製，同一時間只有一個擁有者。
unsafe impl Send for Smc {}

fn fourcc(s: &str) -> u32 {
    s.bytes().fold(0u32, |acc, b| (acc << 8) | b as u32)
}

fn fourcc_str(v: u32) -> String {
    v.to_be_bytes().iter().map(|&b| b as char).collect()
}

impl Smc {
    /// 【行為】連上 SMC。Apple 晶片上優先找名為 AppleSMCKeysEndpoint 的 service，找不到就用第一個開得起來的 AppleSMC。
    ///   連不上回 None。
    pub fn open() -> Option<Self> {
        let mut chosen: Option<io_object_t> = None;
        let mut fallback: Option<io_object_t> = None;
        for e in services("AppleSMC") {
            if chosen.is_some() {
                break;
            }
            let mut conn = 0;
            if unsafe { IOServiceOpen(e.raw(), task_self(), 0, &mut conn) } != 0 {
                continue;
            }
            if entry_name(&e) == "AppleSMCKeysEndpoint" {
                chosen = Some(conn);
            } else if fallback.is_none() {
                fallback = Some(conn);
            } else {
                unsafe { IOServiceClose(conn) };
            }
        }
        if let (Some(_), Some(f)) = (chosen, fallback) {
            unsafe { IOServiceClose(f) };
            return chosen.map(|conn| Self { conn });
        }
        chosen.or(fallback).map(|conn| Self { conn })
    }

    fn call(&self, input: &KeyData) -> Option<KeyData> {
        let mut out = KeyData::default();
        let mut size = size_of::<KeyData>();
        let kr = unsafe {
            IOConnectCallStructMethod(
                self.conn,
                2,
                input as *const KeyData as *const c_void,
                size_of::<KeyData>(),
                &mut out as *mut KeyData as *mut c_void,
                &mut size,
            )
        };
        (kr == 0 && out.result == 0).then_some(out)
    }

    /// 【行為】查一個鍵的型別與大小；鍵不存在回 None。
    pub fn key(&self, name: &str) -> Option<Key> {
        let code = fourcc(name);
        let info = self.call(&KeyData { key: code, data8: CMD_KEY_INFO, ..Default::default() })?.key_info;
        Some(Key { code, info })
    }

    /// 【行為】讀一個已查過的鍵，換成數字（規則見 decode）；讀失敗或型別不認得回 None。
    pub fn read_key(&self, k: &Key) -> Option<f64> {
        let out = self.call(&KeyData { key: k.code, data8: CMD_READ, key_info: k.info, ..Default::default() })?;
        let n = (k.info.data_size as usize).min(32);
        decode(k.info.data_type, &out.bytes[..n])
    }

    /// 【行為】查型別再讀值的便利版；鍵不存在或讀不到回 None。
    pub fn read(&self, name: &str) -> Option<f64> {
        let k = self.key(name)?;
        self.read_key(&k)
    }

    /// 【行為】列出 SMC 裡所有鍵名（依 "#KEY" 給的數量逐一問）。幾千個鍵，約需數十毫秒，只在開啟時做一次。
    pub fn keys(&self) -> Vec<String> {
        let count = self.read("#KEY").unwrap_or(0.0) as u32;
        (0..count)
            .filter_map(|i| self.call(&KeyData { data8: CMD_KEY_AT_INDEX, data32: i, ..Default::default() }))
            .map(|o| fourcc_str(o.key))
            .collect()
    }
}

impl Drop for Smc {
    fn drop(&mut self) {
        unsafe { IOServiceClose(self.conn) };
    }
}

// #region AI-NOTES
// AI-NOTES：agent 專用備忘。當時為真、非契約、非指令；改到相關程式碼時重驗，錯了就刪。
// 2026-12-10 KeyData 必須是 80 位元組（C 版 SMCKeyData_t 的排列）；selector 2 是 kSMCHandleYPCEvent。
//   Apple 晶片的 "flt " 是小端，Intel Mac 時代的 sp78/fpe2 是大端，兩種都留著解。
// 2026-12-10 M4 Mac mini 的 F0Ac 實測可能比 F0Mn 略低（999 對 1000），是正常讀值不是錯誤，別拿 F0Mn 去截。
// #endregion
