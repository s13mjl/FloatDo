//! FloatDo 纯 Win32 原生版 —— 内存占用极小。
//! 无 Python / Qt / 任何 GUI 框架，直接 Win32 API + GDI 自绘。

#![windows_subsystem = "windows"]

mod ball;
mod emoji;
mod gdi;
mod settings;
mod startup;
mod store;
mod taskwin;
mod tray;
mod tsf;

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// 单实例互斥量名称（Local\ 作用域：同一登录会话内唯一）。
const SINGLE_INSTANCE_MUTEX: PCWSTR = w!("Local\\FloatDo_SingleInstance");
/// 第二个实例用来唤醒首实例任务窗口的自定义消息。
pub const WM_FLOATDO_SHOW: u32 = WM_APP + 1;

/// 托盘窗口句柄与图标句柄：Explorer 重启后需要用它们重新登记托盘图标。
static TRAY_HWND: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());
static TRAY_ICON: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());
/// RegisterWindowMessageW("TaskbarCreated") 的动态消息号（0 表示尚未注册）。
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

fn crash_log_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_default();
    base.join("FloatDo").join("crash.log")
}

/// 安装 panic 钩子：记录时间、位置与信息到 %LOCALAPPDATA%\FloatDo\crash.log，
/// 并弹窗告知用户。release 下 panic = "abort" 且没有控制台，没有这段兜底就是静默消失。
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "未知位置".to_string());
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "未知错误".to_string());
        let path = crash_log_path();
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "[{}] panic at {}: {}", ts, location, msg);
        }
        let text: Vec<u16> = format!(
            "程序遇到错误，即将退出。\n\n{}\n\n错误日志：{}",
            msg,
            path.display()
        )
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
        let title: Vec<u16> = "FloatDo 出错"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            MessageBoxW(
                HWND::default(),
                PCWSTR(text.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
    }));
}

/// 组装托盘图标数据（启动、Explorer 重启后重建都复用这一份）。
fn tray_nid() -> NOTIFYICONDATAW {
    let mut tip_buf = [0u16; 128];
    let tip: Vec<u16> = "FloatDo 待办".encode_utf16().collect();
    tip_buf[..tip.len()].copy_from_slice(&tip);
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(TRAY_HWND.load(Ordering::Relaxed)),
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_APP,
        hIcon: HICON(TRAY_ICON.load(Ordering::Relaxed)),
        szTip: tip_buf,
        ..Default::default()
    }
}

/// 登记托盘图标并启用 v4 通知格式；Explorer 重启后再次调用即可恢复图标。
unsafe fn add_tray_icon() {
    let nid = tray_nid();
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    let mut version_nid = nid;
    version_nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    let _ = Shell_NotifyIconW(NIM_SETVERSION, &version_nid);
}

/// 专用于接收托盘回调消息的隐藏窗口。
/// 必须和悬浮球窗口分开，否则托盘右键消息会被悬浮球的 WM_RBUTTONUP 拦截。
unsafe extern "system" fn tray_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Explorer 崩溃 / 重启后托盘区被清空，收到 TaskbarCreated 广播要重新登记图标
    let taskbar_created = TASKBAR_CREATED.load(Ordering::Relaxed);
    if taskbar_created != 0 && msg == taskbar_created {
        add_tray_icon();
        return LRESULT(0);
    }
    if msg == WM_APP {
        let event = (lparam.0 & 0xFFFF) as u32;
        match event {
            // v4 通知格式下左键单击回调的是 NIN_SELECT，旧格式是 WM_LBUTTONUP
            x if x == WM_LBUTTONUP || x == NIN_SELECT => {
                taskwin::show_current();
            }
            x if x == WM_RBUTTONUP || x == WM_RBUTTONDOWN || x == WM_CONTEXTMENU => {
                let should_quit = tray::show_menu(hwnd);
                if should_quit {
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
    install_panic_hook();
    unsafe {
        taskwin::cleanup_ime_log();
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
        ball::BallState::create();

        // 创建独立的隐藏窗口接收托盘消息
        let tray_class = w!("FloatDoTrayClass");
        let Ok(hinst) = GetModuleHandleW(None) else {
            return;
        };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: WNDCLASS_STYLES::default(),
            lpfnWndProc: Some(tray_wndproc),
            hInstance: hinst.into(),
            lpszClassName: tray_class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let Ok(tray_hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            tray_class,
            w!("FloatDoTray"),
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        // 托盘图标
        TRAY_HWND.store(tray_hwnd.0, Ordering::Relaxed);
        let tray_icon_ptr = gdi::make_tray_icon().map_or(std::ptr::null_mut(), |h| h.0);
        TRAY_ICON.store(tray_icon_ptr, Ordering::Relaxed);
        TASKBAR_CREATED.store(
            RegisterWindowMessageW(w!("TaskbarCreated")),
            Ordering::Relaxed,
        );
        add_tray_icon();

        // 消息循环
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }

        // 清理托盘图标与图标句柄
        let nid = tray_nid();
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        let icon_ptr = TRAY_ICON.swap(std::ptr::null_mut(), Ordering::Relaxed);
        if !icon_ptr.is_null() {
            let _ = DestroyIcon(HICON(icon_ptr));
        }
    }
}
