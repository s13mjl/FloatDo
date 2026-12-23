//! FloatDo 纯 Win32 原生版 —— 内存占用极小。
//! 无 Python / Qt / 任何 GUI 框架，直接 Win32 API + GDI 自绘。

#![windows_subsystem = "windows"]
#![allow(unused_must_use)]
#![allow(unused_variables)]

mod ball;
mod emoji;
mod gdi;
mod settings;
mod store;
mod taskwin;
mod tray;
mod tsf;

use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

/// 单实例互斥量名称（Local\ 作用域：同一登录会话内唯一）。
const SINGLE_INSTANCE_MUTEX: windows::core::PCWSTR = w!("Local\\FloatDo_SingleInstance");
/// 第二个实例用来唤醒首实例任务窗口的自定义消息。
pub const WM_FLOATDO_SHOW: u32 = WM_APP + 1;

/// 专用于接收托盘回调消息的隐藏窗口。
/// 必须和悬浮球窗口分开，否则托盘右键消息会被悬浮球的 WM_RBUTTONUP 拦截。
unsafe extern "system" fn tray_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_APP {
        let event = (lparam.0 & 0xFFFF) as u32;
        match event {
            x if x == WM_LBUTTONUP => {
                taskwin::show_current();
            }
            x if x == WM_RBUTTONUP || x == WM_RBUTTONDOWN || x == WM_CONTEXTMENU => {
                if tray::show_menu(hwnd) {
                    PostQuitMessage(0);
                }
            }
            _ => {}
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn main() {
    unsafe {
        // 单实例互斥：每个实例都会把整张任务表读进内存再整表写回，
        // 双开必然互相覆盖数据，所以第二个实例只负责唤醒首实例然后退出。
        let mutex = CreateMutexW(None, false, SINGLE_INSTANCE_MUTEX);
        let already_running = match &mutex {
            Ok(_) => GetLastError() == ERROR_ALREADY_EXISTS,
            Err(_) => false,
        };
        if already_running {
            // 隐藏的顶层窗口也能被 FindWindowW 找到，唤醒首实例的任务窗口
            if let Ok(hwnd) = FindWindowW(w!("FloatDoTaskClass"), None) {
                let _ = PostMessageW(hwnd, WM_FLOATDO_SHOW, WPARAM(0), LPARAM(0));
            }
            return;
        }
        // 互斥量句柄保持到进程退出（进程结束时由系统回收）
        let _instance_guard = mutex.ok();

        let store = Arc::new(Mutex::new(store::TaskStore::new()));

        // 创建任务窗口 + 悬浮球
        taskwin::create(store);
        let ball = ball::BallState::create();

        // 创建独立的隐藏窗口接收托盘消息
        let tray_class = w!("FloatDoTrayClass");
        let hinst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: WNDCLASS_STYLES::default(),
            lpfnWndProc: Some(tray_wndproc),
            hInstance: hinst.into(),
            lpszClassName: tray_class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let tray_hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            tray_class,
            w!("FloatDoTray"),
            WINDOW_STYLE::default(),
            0, 0, 0, 0,
            None, None,
            hinst,
            None,
        ).unwrap();

        // 托盘图标
        let tray_icon = gdi::make_tray_icon();
        let mut tip_buf = [0u16; 128];
        let tip: Vec<u16> = "FloatDo 待办".encode_utf16().collect();
        tip_buf[..tip.len()].copy_from_slice(&tip);

        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: tray_hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_APP,
            hIcon: tray_icon,
            szTip: tip_buf,
            ..Default::default()
        };
        Shell_NotifyIconW(NIM_ADD, &nid);

        // 消息循环
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // 清理
        Shell_NotifyIconW(NIM_DELETE, &nid);
        let _ = DestroyIcon(tray_icon);
    }
}
