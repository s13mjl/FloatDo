//! 托盘图标右键菜单（共享模块，供 main.rs tray_wndproc 调用）。

use crate::{ball, startup};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

const CMD_TOGGLE_BALL: u32 = 1;
const CMD_QUIT: u32 = 2;
const CMD_AUTOSTART: u32 = 3;

/// 弹出托盘右键菜单，返回 true 表示用户选择了「退出」。
pub unsafe fn show_menu(hwnd: HWND) -> bool {
    let Ok(menu) = CreatePopupMenu() else {
        return false;
    };

    // 勾选状态以实际状态为准：悬浮球是否可见、注册表 Run 项是否存在
    let ball_flags = if ball::is_visible() {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING
    };
    let _ = AppendMenuW(menu, ball_flags, CMD_TOGGLE_BALL as usize, w!("显示悬浮球"));
    let startup_flags = if startup::is_enabled() {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING
    };
    let _ = AppendMenuW(menu, startup_flags, CMD_AUTOSTART as usize, w!("开机自启"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT as usize, w!("退出"));

    // 经典 Win32 坑：托盘菜单前必须 SetForegroundWindow，否则点击菜单外区域不关闭
    let _ = SetForegroundWindow(hwnd);

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);

    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_NONOTIFY,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    );

    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);

    match cmd.0 as u32 {
        CMD_TOGGLE_BALL => {
            if ball::is_visible() {
                ball::hide_ball();
            } else {
                ball::show_ball();
            }
            false
        }
        CMD_AUTOSTART => {
            if !startup::set_enabled(!startup::is_enabled()) {
                MessageBoxW(
                    hwnd,
                    w!("写入开机自启设置失败"),
                    w!("FloatDo"),
                    MB_OK | MB_ICONWARNING,
                );
            }
            false
        }
        CMD_QUIT => true,
        _ => false,
    }
}
