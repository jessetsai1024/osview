//! SMC（系統管理控制器）：Mac 上管溫度、風扇、電源的小晶片。用四個字元的鍵名讀值，例如 "F0Ac" 是 0 號風扇目前轉速。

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
#[derive(Clone, Copy, Default)]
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

/// 一個 SMC 鍵的讀值。
#[derive(Debug, Clone)]
pub struct Value {
    /// 四字元鍵名。
    pub key: String,
    /// 四字元型別名，例如 "flt "、"ui8 "。
    pub kind: String,
    /// 原始位元組（長度等於該鍵的資料大小）。
    pub bytes: Vec<u8>,
}

impl Value {
    /// 【行為】依型別把原始位元組換成數字；"flt " 是小端 f32，"ui8 /ui16/ui32" 是大端整數，"sp78" 是有號 8.8 定點，
    ///   "fpe2" 是無號 14.2 定點。其他型別回 None。
    pub fn as_f64(&self) -> Option<f64> {
        let b = &self.bytes;
        match self.kind.as_str() {
            "flt " if b.len() >= 4 => Some(f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64),
            "ui8 " if !b.is_empty() => Some(b[0] as f64),
            "ui16" if b.len() >= 2 => Some(u16::from_be_bytes([b[0], b[1]]) as f64),
            "ui32" if b.len() >= 4 => Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f64),
            "sp78" if b.len() >= 2 => Some(i16::from_be_bytes([b[0], b[1]]) as f64 / 256.0),
            "fpe2" if b.len() >= 2 => Some(u16::from_be_bytes([b[0], b[1]]) as f64 / 4.0),
            _ => None,
        }
    }
}

/// 【職責】開著的 SMC 連線。
/// 【生命週期】open 成功後可重複讀；Drop 時關閉連線。不需要管理員權限。
pub struct Smc {
    conn: io_object_t,
}

fn fourcc(s: &str) -> u32 {
    s.bytes().fold(0u32, |acc, b| (acc << 8) | b as u32)
}

fn fourcc_str(v: u32) -> String {
    v.to_be_bytes().iter().map(|&b| b as char).collect()
}

impl Smc {
    /// 【行為】連上 SMC。Apple 晶片上優先找名為 AppleSMCKeysEndpoint 的 service，找不到就用第一個 AppleSMC。
    ///   連不上回 None。
    pub fn open() -> Option<Self> {
        let mut chosen: Option<io_object_t> = None;
        let mut fallback: Option<io_object_t> = None;
        for_each_service("AppleSMC", |name, e| {
            let mut conn = 0;
            if chosen.is_some() {
                return;
            }
            if unsafe { IOServiceOpen(e, task_self(), 0, &mut conn) } != 0 {
                return;
            }
            if name == "AppleSMCKeysEndpoint" {
                chosen = Some(conn);
            } else if fallback.is_none() {
                fallback = Some(conn);
            } else {
                unsafe { IOServiceClose(conn) };
            }
        });
        if let (Some(_), Some(f)) = (chosen, fallback) {
            unsafe { IOServiceClose(f) };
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

    /// 【行為】讀一個鍵；鍵不存在或讀失敗回 None。
    pub fn read(&self, key: &str) -> Option<Value> {
        let k = fourcc(key);
        let info = self.call(&KeyData { key: k, data8: CMD_KEY_INFO, ..Default::default() })?.key_info;
        let out = self.call(&KeyData { key: k, data8: CMD_READ, key_info: info, ..Default::default() })?;
        let n = (info.data_size as usize).min(32);
        Some(Value { key: key.to_string(), kind: fourcc_str(info.data_type), bytes: out.bytes[..n].to_vec() })
    }

    /// 【行為】列出 SMC 裡所有鍵名（依 "#KEY" 給的數量逐一問）。
    pub fn keys(&self) -> Vec<String> {
        let count = self.read("#KEY").and_then(|v| v.as_f64()).unwrap_or(0.0) as u32;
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
// #endregion
