//! 应用设置与数据目录：任务数据放在 %APPDATA%\FloatDo，窗口位置记在 settings.json。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONULL,
};

/// 数据目录：%APPDATA%\FloatDo；拿不到 APPDATA 时退回 exe 同目录。
pub fn data_dir() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        if !appdata.is_empty() {
            return PathBuf::from(appdata).join("FloatDo");
        }
    }
    let exe = std::env::current_exe().unwrap_or_default();
    exe.parent().map(|p| p.to_path_buf()).unwrap_or_default()
}

/// 需要跨会话记住的窗口位置（屏幕物理像素坐标）。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Settings {
    #[serde(default)]
    pub ball_pos: Option<[i32; 2]>,
    #[serde(default)]
    pub taskwin_pos: Option<[i32; 2]>,
}

impl Settings {
    fn path() -> PathBuf {
        data_dir().join("settings.json")
    }

    pub fn load() -> Self {
        let Ok(text) = fs::read_to_string(Self::path()) else {
            return Self::default();
        };
        serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = data_dir();
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(&dir).map_err(|e| format!("创建数据目录失败：{}", e))?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = dir.join("settings.json.tmp");
        fs::write(&tmp, text).map_err(|e| format!("写入设置失败：{}", e))?;
        fs::rename(&tmp, Self::path()).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("保存设置失败：{}", e)
        })
    }
}

pub fn ball_pos() -> Option<[i32; 2]> {
    Settings::load().ball_pos
}

pub fn taskwin_pos() -> Option<[i32; 2]> {
    Settings::load().taskwin_pos
}

pub fn set_ball_pos(pos: [i32; 2]) {
    let mut settings = Settings::load();
    settings.ball_pos = Some(pos);
    let _ = settings.save();
}

pub fn set_taskwin_pos(pos: [i32; 2]) {
    let mut settings = Settings::load();
    settings.taskwin_pos = Some(pos);
    let _ = settings.save();
}

/// 校验并修正记住的窗口左上角坐标：窗口必须仍与某台显示器的工作区相交，
/// 外接屏拔掉或分辨率变化后不会丢到屏幕外；返回夹取到工作区内的坐标。
pub unsafe fn valid_pos(pos: [i32; 2], w: i32, h: i32) -> Option<(i32, i32)> {
    let rc = RECT {
        left: pos[0],
        top: pos[1],
        right: pos[0].saturating_add(w),
        bottom: pos[1].saturating_add(h),
    };
    let mon = MonitorFromRect(&rc, MONITOR_DEFAULTTONULL);
    if mon.is_invalid() {
        return None;
    }
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(mon, &mut mi).as_bool() {
        return None;
    }
    let work = mi.rcWork;
    // 只有窗口与工作区有实际交集才算可见位置
    if rc.right <= work.left
        || rc.left >= work.right
        || rc.bottom <= work.top
        || rc.top >= work.bottom
    {
        return None;
    }
    let x = pos[0].clamp(work.left, (work.right - w).max(work.left));
    let y = pos[1].clamp(work.top, (work.bottom - h).max(work.top));
    Some((x, y))
}
