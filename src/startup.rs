//! 开机自启：读写 HKCU\Software\Microsoft\Windows\CurrentVersion\Run 下的 FloatDo 值。

use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ,
};

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "FloatDo";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 当前是否已开启开机自启（以注册表 Run 项的实际内容为准）。
pub fn is_enabled() -> bool {
    let subkey = wide(RUN_KEY);
    let name = wide(VALUE_NAME);
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        ) == ERROR_SUCCESS
    }
}

/// 开启 / 关闭开机自启，成功返回 true。
pub fn set_enabled(enabled: bool) -> bool {
    let subkey = wide(RUN_KEY);
    let name = wide(VALUE_NAME);
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        ) != ERROR_SUCCESS
        {
            return false;
        }
        let result = if enabled {
            match std::env::current_exe() {
                Ok(exe) => {
                    let value = wide(&format!("\"{}\"", exe.display()));
                    let bytes = std::slice::from_raw_parts(
                        value.as_ptr() as *const u8,
                        value.len() * std::mem::size_of::<u16>(),
                    );
                    RegSetValueExW(hkey, PCWSTR(name.as_ptr()), 0, REG_SZ, Some(bytes))
                        == ERROR_SUCCESS
                }
                Err(_) => false,
            }
        } else {
            let status = RegDeleteValueW(hkey, PCWSTR(name.as_ptr()));
            status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND
        };
        let _ = RegCloseKey(hkey);
        result
    }
}
