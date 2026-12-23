//! 悬浮球窗口 —— 纯 Win32 分层窗口，逐像素自绘。

use crate::gdi;
use crate::taskwin;
use std::cell::Cell;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const BALL_SIZE: i32 = 100;
const TIMER_BREATH: usize = 1;

// 悬浮球状态只在创建窗口的 UI 线程访问，用线程局部 Cell 保存指针（避免静态可变全局引用的未定义行为）。
thread_local! {
    static BALL: Cell<*mut BallState> = const { Cell::new(std::ptr::null_mut()) };
}

fn ball_ptr() -> *mut BallState {
    BALL.with(|c| c.get())
}

fn set_ball_ptr(ptr: *mut BallState) {
    BALL.with(|c| c.set(ptr));
}

/// 显示悬浮球（从托盘菜单调用）。
pub unsafe fn show_ball() {
    let ptr = ball_ptr();
    if !ptr.is_null() {
        let st = &*ptr;
        let _ = ShowWindow(st.hwnd, SW_SHOW);
        let _ = SetWindowPos(
            st.hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        SetTimer(st.hwnd, TIMER_BREATH, 50, None);
    }
}

/// 隐藏悬浮球并停掉呼吸定时器（从托盘菜单调用）。
pub unsafe fn hide_ball() {
    let ptr = ball_ptr();
    if !ptr.is_null() {
        let st = &*ptr;
        let _ = KillTimer(st.hwnd, TIMER_BREATH);
        let _ = ShowWindow(st.hwnd, SW_HIDE);
    }
}

/// 悬浮球当前是否可见。
pub unsafe fn is_visible() -> bool {
    let ptr = ball_ptr();
    !ptr.is_null() && IsWindowVisible((*ptr).hwnd).as_bool()
}

pub struct BallState {
    pub hwnd: HWND,
    pub dragging: bool,
    pub offset: POINT,
    pub start_pos: POINT,
    pub breath: f32,
    pub breath_dir: f32,
    pub anim_scale: f32,
    pub anim_target: f32,
    /// 当前显示器 DPI、缩放比例与物理像素尺寸（逻辑尺寸恒为 BALL_SIZE）。
    pub dpi: u32,
    pub scale: f32,
    pub size_px: i32,
    /// 复用的离屏位图与内存 DC：每帧只重写像素，不再反复创建 / 销毁 DIB。
    pub mem_dc: HDC,
    pub dib_bits: *mut core::ffi::c_void,
    /// 位图句柄（仅保活，像素通过 dib_bits 访问）。
    pub _dib_bmp: HBITMAP,
}

impl BallState {
    /// 把当前呼吸 / 缩放状态渲染进复用 DIB 并推送到分层窗口。
    pub unsafe fn render_frame(&self) {
        if self.dib_bits.is_null() {
            return;
        }
        gdi::render_ball_into(
            self.dib_bits as *mut u32,
            self.size_px,
            self.breath,
            self.anim_scale,
        );
        gdi::push_layered_mem(self.hwnd, self.mem_dc, self.size_px, self.size_px);
    }

    /// 按新 DPI 重建离屏位图：像素尺寸随缩放变化，渲染函数按 size/100 等比放大。
    unsafe fn rebuild_for_dpi(&mut self, dpi: u32) {
        let dpi = if dpi == 0 { 96 } else { dpi };
        let scale = dpi as f32 / 96.0;
        let size_px = (BALL_SIZE as f32 * scale).ceil() as i32;
        let screen = GetDC(None);
        let pair = gdi::make_dib_pair(screen, size_px, size_px);
        let _ = ReleaseDC(None, screen);
        let Some((bmp, bits)) = pair else {
            return;
        };
        let _ = SelectObject(self.mem_dc, bmp);
        if !self._dib_bmp.is_invalid() {
            let _ = DeleteObject(self._dib_bmp);
        }
        self._dib_bmp = bmp;
        self.dib_bits = bits;
        self.dpi = dpi;
        self.scale = scale;
        self.size_px = size_px;
    }

    pub fn create() {
        let class = w!("FloatDoBallClass");
        unsafe {
            let Ok(hinst) = GetModuleHandleW(None) else {
                return;
            };
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(ball_wndproc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
                hbrBackground: HBRUSH(std::ptr::null_mut()),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassExW(&wc);

            // 按系统 DPI 估算物理尺寸，用于还原保存的位置
            let sys_dpi = GetDpiForSystem().max(96);
            let scale0 = sys_dpi as f32 / 96.0;
            let init_size = (BALL_SIZE as f32 * scale0).ceil() as i32;
            // 还原上次记住的位置；坐标失效时回退默认 (100, 100)
            let (ball_x, ball_y) = crate::settings::ball_pos()
                .and_then(|p| crate::settings::valid_pos(p, init_size, init_size))
                .unwrap_or((100, 100));

            let Ok(hwnd) = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class,
                w!("FloatDo"),
                WS_POPUP,
                ball_x,
                ball_y,
                init_size,
                init_size,
                None,
                None,
                hinst,
                None,
            ) else {
                return;
            };

            let screen = GetDC(None);
            let mem_dc = CreateCompatibleDC(screen);
            let _ = ReleaseDC(None, screen);

            let st_ptr = Box::into_raw(Box::new(BallState {
                hwnd,
                dragging: false,
                offset: POINT::default(),
                start_pos: POINT::default(),
                breath: 0.0,
                breath_dir: 1.0,
                anim_scale: 1.0,
                anim_target: 1.0,
                dpi: 96,
                scale: 1.0,
                size_px: init_size,
                mem_dc,
                dib_bits: std::ptr::null_mut(),
                _dib_bmp: HBITMAP::default(),
            }));
            set_ball_ptr(st_ptr);
            let st = &mut *st_ptr;

            // 只创建一次离屏位图，供后续每一帧复用；尺寸按窗口实际 DPI 缩放
            let dpi = {
                let d = GetDpiForWindow(hwnd);
                if d == 0 {
                    sys_dpi
                } else {
                    d
                }
            };
            st.rebuild_for_dpi(dpi);
            if st.size_px != init_size {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    st.size_px,
                    st.size_px,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }

            // 只保留呼吸定时器；不再挂一个 16ms 什么也不做的空转定时器
            let _ = SetTimer(hwnd, TIMER_BREATH, 50, None);
            let _ = ShowWindow(hwnd, SW_SHOW);
            // 立即画首帧，避免定时器首次触发前显示空白
            st.render_frame();
        }
    }
}

unsafe extern "system" fn ball_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = ball_ptr();
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    match msg {
        // 悬浮球被拖到不同缩放比例的显示器：按新 DPI 重建位图并跟随系统建议位置
        WM_DPICHANGED => {
            let st = &mut *ptr;
            let dpi = (wparam.0 & 0xFFFF) as u32;
            let suggested = lparam.0 as *const RECT;
            st.rebuild_for_dpi(dpi);
            let sz = st.size_px;
            let (x, y) = if suggested.is_null() {
                (0, 0)
            } else {
                let rc = *suggested;
                (rc.left, rc.top)
            };
            let flags = if suggested.is_null() {
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE
            } else {
                SWP_NOZORDER | SWP_NOACTIVATE
            };
            let _ = SetWindowPos(hwnd, None, x, y, sz, sz, flags);
            st.render_frame();
            LRESULT(0)
        }
        WM_TIMER => {
            let st = &mut *ptr;
            if wparam.0 == TIMER_BREATH {
                st.breath += 0.05 * st.breath_dir;
                if st.breath >= 1.0 {
                    st.breath = 1.0;
                    st.breath_dir = -1.0;
                } else if st.breath <= 0.0 {
                    st.breath = 0.0;
                    st.breath_dir = 1.0;
                }
                let d = st.anim_target - st.anim_scale;
                if d.abs() > 0.01 {
                    st.anim_scale += d * 0.3;
                } else {
                    st.anim_scale = st.anim_target;
                }
                st.render_frame();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let st = &mut *ptr;
            st.dragging = true;
            st.offset = point_from_lparam(lparam);
            st.start_pos = cursor_pos();
            st.anim_target = 0.9;
            SetCapture(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let st = &mut *ptr;
            if st.dragging {
                let gp = cursor_pos();
                let nx = gp.x - st.offset.x;
                let ny = gp.y - st.offset.y;
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    nx,
                    ny,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let st = &mut *ptr;
            st.dragging = false;
            let _ = ReleaseCapture();
            let end = cursor_pos();
            let dist = (end.x - st.start_pos.x).abs() + (end.y - st.start_pos.y).abs();
            if dist < 5 {
                st.anim_target = 1.1;
                taskwin::show_current();
            } else {
                st.anim_target = 1.0;
                snap_to_edge(hwnd);
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let pt = cursor_pos();
            show_ball_menu(hwnd, pt);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => LRESULT(0),
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn point_from_lparam(lp: LPARAM) -> POINT {
    let v = lp.0;
    POINT {
        x: (v & 0xFFFF) as i16 as i32,
        y: ((v >> 16) & 0xFFFF) as i16 as i32,
    }
}

unsafe fn cursor_pos() -> POINT {
    let mut p = POINT::default();
    let _ = GetCursorPos(&mut p);
    p
}

unsafe fn snap_to_edge(hwnd: HWND) {
    let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = GetMonitorInfoW(mon, &mut mi);
    let work = mi.rcWork;

    let mut rc = RECT::default();
    let _ = GetWindowRect(hwnd, &mut rc);
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    let x = rc.left;
    let y = rc.top;

    let dist_left = x - work.left;
    let dist_right = work.right - (x + w);
    let target_x = if dist_left < dist_right {
        work.left
    } else {
        work.right - w
    };
    let target_y = y.max(work.top).min(work.bottom - h);
    let _ = SetWindowPos(
        hwnd,
        None,
        target_x,
        target_y,
        0,
        0,
        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
    );
    // 贴边结束即记住位置
    crate::settings::set_ball_pos([target_x, target_y]);
}

unsafe fn show_ball_menu(hwnd: HWND, pt: POINT) {
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let _ = AppendMenuW(menu, MF_STRING, 1, w!("隐藏悬浮球"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, 2, w!("退出程序"));
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_NONOTIFY,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    )
    .0 as u32;
    let _ = DestroyMenu(menu);
    match cmd {
        1 => hide_ball(),
        2 => PostQuitMessage(0),
        _ => {}
    }
}
