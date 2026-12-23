//! 任务窗口 —— 纯 Win32 自绘（无 Edit/ListBox 控件，内存占用最低）。

use crate::gdi::{self, rgb};
use crate::store::{short_date, today, TaskStore};
use chrono::{Datelike, Local, NaiveDate};
use std::cell::Cell;
use std::sync::{Arc, Mutex, MutexGuard};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::Ime::{
    ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow, CFS_POINT,
    COMPOSITIONFORM, GCS_COMPSTR, GCS_RESULTSTR, HIMC, IME_COMPOSITION_STRING,
    ISC_SHOWUICOMPOSITIONWINDOW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_A, VK_BACK, VK_C, VK_CONTROL,
    VK_DELETE, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RIGHT, VK_SHIFT, VK_V, VK_X, VK_Y, VK_Z,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WIN_W: i32 = 380;
pub const WIN_H: i32 = 550;

const TITLE_H: i32 = 40;
const HEADER_H: i32 = 56;
const INPUT_H: i32 = 50;
const CARD_H: i32 = 60;
const CARD_GAP: i32 = 8;
const MARGIN_X: i32 = 15;
const CORNER_R: i32 = 16;
const TIMER_CARET: usize = 1;

// 任务列表滚动条
const SB_W: i32 = 6;
const SB_RIGHT: i32 = 4;
const SB_MIN_H: i32 = 24;

// 输入框内的日期胶囊
const DATE_CHIP_W: i32 = 84;
const DATE_CHIP_H: i32 = 26;

// 日期选择弹层（全自绘）
const CAL_W: i32 = 262;
const CAL_PAD: i32 = 12;
const CAL_HDR_Y: i32 = 10;
const CAL_HDR_H: i32 = 34;
const CAL_WEEK_H: i32 = 24;
const CAL_CELL: i32 = 34;
const CAL_ROWS: i32 = 6;
const CAL_GRID_Y: i32 = CAL_HDR_Y + CAL_HDR_H + CAL_WEEK_H;
const CAL_GRID_H: i32 = CAL_CELL * CAL_ROWS;
const CAL_FOOT_Y: i32 = CAL_GRID_Y + CAL_GRID_H + 6;
const CAL_FOOT_H: i32 = 30;
const CAL_H: i32 = CAL_FOOT_Y + CAL_FOOT_H + 10;
const CAL_HIT_NONE: i32 = -1;
const CAL_HIT_PREV: i32 = 100;
const CAL_HIT_NEXT: i32 = 101;
const CAL_HIT_TODAY: i32 = 102;
const CAL_HIT_CLEAR: i32 = 103;

const C_PURPLE: (u8, u8, u8) = (108, 92, 231);
const C_WHITE: (u8, u8, u8) = (255, 255, 255);
const C_BORDER: (u8, u8, u8) = (222, 226, 230);
const C_TEXT: (u8, u8, u8) = (45, 52, 54);
const C_MUTED: (u8, u8, u8) = (99, 110, 114);
const C_CARD: (u8, u8, u8) = (248, 249, 250);
const C_CARD_DONE: (u8, u8, u8) = (233, 236, 239);
const C_CHK_BORDER: (u8, u8, u8) = (178, 190, 195);
const C_DEL: (u8, u8, u8) = (178, 190, 195);
const C_HOVER: (u8, u8, u8) = (238, 237, 250);
const C_WEEKEND: (u8, u8, u8) = (168, 176, 180);
const C_PRIO_1: (u8, u8, u8) = (226, 164, 8);
const C_PRIO_1_BG: (u8, u8, u8) = (250, 238, 205);
const C_PRIO_2: (u8, u8, u8) = (224, 60, 60);
const C_PRIO_2_BG: (u8, u8, u8) = (250, 222, 222);

pub struct TaskWinState {
    pub hwnd: HWND,
    pub store: Arc<Mutex<TaskStore>>,
    pub input_visible: bool,
    pub input_buffer: String,
    /// 新建任务时选择的日期（YYYY-MM-DD），None 表示不设定日期。
    pub input_date: Option<String>,
    /// 插入光标在 input_buffer 中的字符位置（0 表示行首）。
    pub input_caret: usize,
    /// 选区起点（字符位置）；与 input_caret 不同时表示存在选区。
    pub sel_anchor: Option<usize>,
    /// 是否正在用鼠标拖动选择文本。
    pub text_dragging: bool,
    /// 是否正在拖动列表滚动条。
    pub sb_dragging: bool,
    /// 拖动滚动条时鼠标相对滑块顶部的偏移。
    pub sb_grab: i32,
    /// 新增或编辑任务时设置的重要性：0 默认、1 重要、2 非常重要。
    pub input_priority: u8,
    /// 输入法正在组字（拼音未上屏）。
    pub composing: bool,
    /// 输入法当前组合串（拼音字母），组字期间内嵌绘制在输入框内。
    pub comp_str: String,
    /// 正在编辑的任务 id；None 表示输入框用于新建任务。
    pub editing_id: Option<String>,
    /// 输入缓冲每个字符边界的累计宽度（逻辑像素，长度 = 字符数 + 1）。
    /// 只在文本变化时重算一次，绘制、命中与 IME 定位全部复用。
    pub input_widths: Vec<i32>,
    /// 输入框水平滚动偏移（逻辑像素）。
    pub input_scroll_x: i32,
    /// 输入缓冲撤销 / 重做栈：(文本, 光标位置)。
    pub input_undo: Vec<(String, usize)>,
    pub input_redo: Vec<(String, usize)>,
    /// 双击选词用的上一次点击时间与位置。
    pub last_click_at: Option<std::time::Instant>,
    pub last_click_pt: POINT,
    pub drag_off: POINT,
    pub dragging: bool,
    pub font_title: HFONT,
    pub font_header: HFONT,
    pub font_item: HFONT,
    pub font_item_done: HFONT,
    pub font_btn: HFONT,
    pub font_date: HFONT,
    pub scroll_y: i32,
    /// 滚轮余量（单位：delta × 像素），用于累积触控板的细碎滚动量。
    pub wheel_accum: i32,
    pub caret_on: bool,
    /// 当前窗口 DPI 与缩放比例（96 DPI 为 1.0）；布局始终使用 96 DPI 逻辑坐标。
    pub dpi: u32,
    pub scale: f32,
    /// 复用的离屏位图内存 DC（物理像素尺寸 = 逻辑尺寸 × scale）。
    pub mem_dc: HDC,
    pub dib_bits: *mut core::ffi::c_void,
    /// 主位图句柄（仅保活；DPI 变化时重建后需要删除旧句柄）。
    pub _dib_bmp: HBITMAP,
    /// 静态层缓存：列表 / 标题等不变内容的成品像素，打字时整块复用。
    pub cache_bits: *mut core::ffi::c_void,
    /// 缓存位图句柄（仅保活，像素通过 cache_bits 访问）。
    pub _cache_bmp: HBITMAP,
    pub cache_valid: bool,
}

impl TaskWinState {
    /// 物理绘制缓冲宽度（覆盖整个逻辑窗口，向上取整）。
    fn phys_w(&self) -> i32 {
        phys_px(WIN_W, self.scale)
    }

    fn phys_h(&self) -> i32 {
        phys_px(WIN_H, self.scale)
    }
}

/// 逻辑像素 → 物理像素（向上取整，保证缓冲完全覆盖逻辑区域）。
fn phys_px(logical: i32, scale: f32) -> i32 {
    (logical as f32 * scale).ceil() as i32
}

/// 鼠标消息里的物理坐标 → 布局使用的逻辑坐标。
fn to_logical(p: POINT, scale: f32) -> POINT {
    if scale <= 0.0 {
        return p;
    }
    POINT {
        x: (p.x as f32 / scale).floor() as i32,
        y: (p.y as f32 / scale).floor() as i32,
    }
}

/// 日期选择弹层状态。
struct CalState {
    hwnd: HWND,
    view_year: i32,
    view_month: u32,
    hover: i32,
    font_hdr: HFONT,
    font_day: HFONT,
    font_week: HFONT,
    scale: f32,
}

// 窗口状态只在 UI 线程访问：用线程局部 Cell 保存指针，避免静态可变全局引用的未定义行为。
thread_local! {
    static TASKWIN: Cell<*mut TaskWinState> = const { Cell::new(std::ptr::null_mut()) };
    static CAL: Cell<*mut CalState> = const { Cell::new(std::ptr::null_mut()) };
    static CAL_HIDE_AT: Cell<Option<std::time::Instant>> = const { Cell::new(None) };
}

fn taskwin_ptr() -> *mut TaskWinState {
    TASKWIN.with(|c| c.get())
}

fn set_taskwin_ptr(ptr: *mut TaskWinState) {
    TASKWIN.with(|c| c.set(ptr));
}

fn cal_ptr() -> *mut CalState {
    CAL.with(|c| c.get())
}

fn set_cal_ptr(ptr: *mut CalState) {
    CAL.with(|c| c.set(ptr));
}

fn cal_hide_at() -> Option<std::time::Instant> {
    CAL_HIDE_AT.with(|c| c.get())
}

fn set_cal_hide_at(v: Option<std::time::Instant>) {
    CAL_HIDE_AT.with(|c| c.set(v));
}

/// 任务存储锁：即使某次持锁 panic 导致锁中毒，也继续使用内部数据而不是再次崩溃。
fn lock_store(s: &TaskWinState) -> MutexGuard<'_, TaskStore> {
    s.store.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn create(store: Arc<Mutex<TaskStore>>) {
    let class = w!("FloatDoTaskClass");
    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else {
            return;
        };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(task_wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);

        // 初始按系统 DPI 估算物理窗口尺寸；创建后再用窗口实际 DPI 校准
        let sys_dpi = GetDpiForSystem().max(96);
        let scale0 = sys_dpi as f32 / 96.0;
        let init_w = phys_px(WIN_W, scale0);
        let init_h = phys_px(WIN_H, scale0);

        // 还原上次记住的窗口位置；位置失效（如外接屏已拔掉）时回退系统默认位置
        let saved_pos = crate::settings::taskwin_pos()
            .and_then(|p| crate::settings::valid_pos(p, init_w, init_h));
        let (win_x, win_y) = match saved_pos {
            Some((x, y)) => (x, y),
            None => (CW_USEDEFAULT, CW_USEDEFAULT),
        };

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            class,
            w!("待办事项"),
            WS_POPUP,
            win_x,
            win_y,
            init_w,
            init_h,
            None,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        let font_title = gdi::make_font(-20, true, false);
        let font_header = gdi::make_font(-13, true, false);
        let font_item = gdi::make_font(-15, false, false);
        let font_item_done = gdi::make_font(-15, false, true);
        let font_btn = gdi::make_font(-18, true, false);
        let font_date = gdi::make_font(-13, false, false);

        let screen = GetDC(None);
        let mem_dc = CreateCompatibleDC(screen);
        let _ = ReleaseDC(None, screen);

        let dpi = {
            let d = GetDpiForWindow(hwnd);
            if d == 0 {
                sys_dpi
            } else {
                d
            }
        };

        let st_ptr = Box::into_raw(Box::new(TaskWinState {
            hwnd,
            store,
            input_visible: false,
            input_buffer: String::new(),
            input_date: None,
            input_caret: 0,
            sel_anchor: None,
            text_dragging: false,
            sb_dragging: false,
            sb_grab: 0,
            input_priority: 0,
            composing: false,
            comp_str: String::new(),
            editing_id: None,
            input_widths: vec![0],
            input_scroll_x: 0,
            input_undo: Vec::new(),
            input_redo: Vec::new(),
            last_click_at: None,
            last_click_pt: POINT::default(),
            drag_off: POINT::default(),
            dragging: false,
            font_title,
            font_header,
            font_item,
            font_item_done,
            font_btn,
            font_date,
            scroll_y: 0,
            wheel_accum: 0,
            caret_on: false,
            dpi: 96,
            scale: 1.0,
            mem_dc,
            dib_bits: std::ptr::null_mut(),
            _dib_bmp: HBITMAP::default(),
            cache_bits: std::ptr::null_mut(),
            _cache_bmp: HBITMAP::default(),
            cache_valid: false,
        }));
        set_taskwin_ptr(st_ptr);
        let st = &mut *st_ptr;
        rebuild_task_buffers(st, dpi);

        // 窗口实际物理尺寸与创建时估算不一致时校准（跨 DPI 显示器启动）
        let pw = st.phys_w();
        let ph = st.phys_h();
        if pw != init_w || ph != init_h {
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                pw,
                ph,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }

        // 接入 TSF：输入法进入 UI-less 模式，组合串由输入框内嵌绘制
        crate::tsf::init(hwnd);

        // 日期选择弹层：预先创建，点日期胶囊时按需显示
        let cal_class = w!("FloatDoCalClass");
        let cal_wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(cal_wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            lpszClassName: cal_class,
            ..Default::default()
        };
        RegisterClassExW(&cal_wc);

        let Ok(cal_hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            cal_class,
            w!("选择日期"),
            WS_POPUP,
            0,
            0,
            CAL_W,
            CAL_H,
            hwnd,
            None,
            hinst,
            None,
        ) else {
            return;
        };
        let cal_dpi = {
            let d = GetDpiForWindow(cal_hwnd);
            if d == 0 {
                dpi
            } else {
                d
            }
        };
        let cal_scale = cal_dpi as f32 / 96.0;
        let _ = SetWindowPos(
            cal_hwnd,
            None,
            0,
            0,
            phys_px(CAL_W, cal_scale),
            phys_px(CAL_H, cal_scale),
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );

        let now = Local::now();
        set_cal_ptr(Box::into_raw(Box::new(CalState {
            hwnd: cal_hwnd,
            view_year: now.year(),
            view_month: now.month(),
            hover: CAL_HIT_NONE,
            font_hdr: gdi::make_font(-15, true, false),
            font_day: gdi::make_font(-14, false, false),
            font_week: gdi::make_font(-12, false, false),
            scale: cal_scale,
        })));
    }
}

/// 给内存 DC 设置 DPI 映射：之后所有 GDI 调用继续使用 96 DPI 逻辑坐标，
/// 由映射模式放大到物理像素，文字与矢量图形按物理分辨率清晰渲染。
unsafe fn apply_dc_mapping(mem_dc: HDC, dpi: u32) {
    let scale = dpi as f32 / 96.0;
    let _ = SetMapMode(mem_dc, MM_ANISOTROPIC);
    let _ = SetWindowExtEx(mem_dc, WIN_W, WIN_H, None);
    let _ = SetViewportExtEx(mem_dc, phys_px(WIN_W, scale), phys_px(WIN_H, scale), None);
    let _ = SetViewportOrgEx(mem_dc, 0, 0, None);
}

/// 按新 DPI 重建任务窗口的主位图与静态缓存位图，并更新 DC 映射。
unsafe fn rebuild_task_buffers(s: &mut TaskWinState, dpi: u32) {
    let dpi = if dpi == 0 { 96 } else { dpi };
    let scale = dpi as f32 / 96.0;
    let pw = phys_px(WIN_W, scale);
    let ph = phys_px(WIN_H, scale);
    let screen = GetDC(None);
    let dib = gdi::make_dib_pair(screen, pw, ph);
    let cache = gdi::make_dib_pair(screen, pw, ph);
    ReleaseDC(None, screen);
    let (Some((dib_bmp, dib_bits)), Some((cache_bmp, cache_bits))) = (dib, cache) else {
        return;
    };
    s.dpi = dpi;
    s.scale = scale;
    SelectObject(s.mem_dc, dib_bmp);
    if !s._dib_bmp.is_invalid() {
        let _ = DeleteObject(s._dib_bmp);
    }
    if !s._cache_bmp.is_invalid() {
        let _ = DeleteObject(s._cache_bmp);
    }
    s._dib_bmp = dib_bmp;
    s.dib_bits = dib_bits;
    s._cache_bmp = cache_bmp;
    s.cache_bits = cache_bits;
    s.cache_valid = false;
    apply_dc_mapping(s.mem_dc, dpi);
}

pub fn show_current() {
    unsafe {
        let ptr = taskwin_ptr();
        if !ptr.is_null() {
            let st = &mut *ptr;
            let _ = ShowWindow(st.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(st.hwnd);
            let _ = SetFocus(st.hwnd);
            reset_caret(st.hwnd, st);
            let _ = InvalidateRect(st.hwnd, None, false);
            // 同步画出首帧，避免分层窗口在 UpdateLayeredWindow 之前呈现为透明
            let _ = UpdateWindow(st.hwnd);
        }
    }
}

pub fn hide_current() {
    unsafe {
        let ptr = taskwin_ptr();
        if !ptr.is_null() {
            let st = &mut *ptr;
            let _ = KillTimer(st.hwnd, TIMER_CARET);
            st.caret_on = false;
            st.composing = false;
            st.comp_str.clear();
            hide_calendar();
            let _ = ShowWindow(st.hwnd, SW_HIDE);
        }
    }
}

/// 取当前任务窗口状态；仅在窗口已创建后调用。
unsafe fn st<'a>() -> &'a mut TaskWinState {
    &mut *taskwin_ptr()
}

fn list_top(s: &TaskWinState) -> i32 {
    TITLE_H + HEADER_H + if s.input_visible { INPUT_H } else { 0 }
}

fn scroll_max(content_len: usize, view_top: i32) -> i32 {
    let content_h = content_len as i32 * (CARD_H + CARD_GAP);
    let view_h = WIN_H - view_top;
    (content_h - view_h).max(0)
}

// ---------- 列表滚动条 ----------

struct SbMetrics {
    track: RECT,
    thumb_h: i32,
    maxs: i32,
    travel: i32,
}

impl SbMetrics {
    fn thumb(&self, scroll_y: i32) -> RECT {
        let pos = if self.maxs > 0 {
            (scroll_y as i64 * self.travel as i64 / self.maxs as i64) as i32
        } else {
            0
        };
        RECT {
            left: self.track.left,
            top: self.track.top + pos,
            right: self.track.right,
            bottom: self.track.top + pos + self.thumb_h,
        }
    }
}

/// 内容超出可视区时才返回滚动条几何信息。
fn sb_metrics_for(s: &TaskWinState, count: usize) -> Option<SbMetrics> {
    let track = RECT {
        left: WIN_W - SB_RIGHT - SB_W,
        top: list_top(s) + 2,
        right: WIN_W - SB_RIGHT,
        bottom: WIN_H - 4,
    };
    let track_h = track.bottom - track.top;
    let view_h = WIN_H - list_top(s);
    let content_h = count as i32 * (CARD_H + CARD_GAP);
    let maxs = (content_h - view_h).max(0);
    if maxs == 0 || track_h <= SB_MIN_H {
        return None;
    }
    let total = content_h.max(view_h);
    let thumb_h = ((track_h * view_h) / total).clamp(SB_MIN_H, track_h);
    Some(SbMetrics {
        track,
        thumb_h,
        maxs,
        travel: (track_h - thumb_h).max(0),
    })
}

fn sb_metrics(s: &TaskWinState) -> Option<SbMetrics> {
    sb_metrics_for(s, lock_store(s).count())
}

fn over_scrollbar(s: &TaskWinState, p: POINT) -> bool {
    sb_metrics(s).is_some_and(|m| in_rect(m.track, p))
}

/// 输入框右侧「日期」胶囊的矩形。
fn chip_rect(_s: &TaskWinState) -> RECT {
    let in_y = TITLE_H + HEADER_H;
    let cy = in_y + INPUT_H / 2;
    RECT {
        left: WIN_W - 20 - 8 - DATE_CHIP_W,
        top: cy - DATE_CHIP_H / 2,
        right: WIN_W - 20 - 8,
        bottom: cy + DATE_CHIP_H / 2,
    }
}

fn in_rect(rc: RECT, p: POINT) -> bool {
    p.x >= rc.left && p.x < rc.right && p.y >= rc.top && p.y < rc.bottom
}

/// 输入框内「重要性」小按钮（位于日期胶囊左侧，点击循环切换 0→1→2）。
fn prio_chip_rect(s: &TaskWinState) -> RECT {
    let chip = chip_rect(s);
    RECT {
        left: chip.left - 6 - 32,
        top: chip.top,
        right: chip.left - 6,
        bottom: chip.bottom,
    }
}

// ---------- 输入框文本编辑（按字符位置，兼容中文） ----------

fn buf_char_count(buf: &str) -> usize {
    buf.chars().count()
}

fn buf_byte_index(buf: &str, char_idx: usize) -> usize {
    buf.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(buf.len())
}

fn buf_insert(buf: &mut String, char_idx: usize, ch: char) {
    let at = buf_byte_index(buf, char_idx);
    buf.insert(at, ch);
}

fn buf_remove_before(buf: &mut String, char_idx: usize) {
    if char_idx == 0 {
        return;
    }
    let start = buf_byte_index(buf, char_idx - 1);
    let end = buf_byte_index(buf, char_idx);
    buf.replace_range(start..end, "");
}

fn buf_remove_at(buf: &mut String, char_idx: usize) {
    if char_idx >= buf_char_count(buf) {
        return;
    }
    let start = buf_byte_index(buf, char_idx);
    let end = buf_byte_index(buf, char_idx + 1);
    buf.replace_range(start..end, "");
}

/// 当前选区（已归一化为 start..end）；无选区返回 None。
fn sel_range(s: &TaskWinState) -> Option<(usize, usize)> {
    let anchor = s.sel_anchor?;
    if anchor == s.input_caret {
        None
    } else {
        Some((anchor.min(s.input_caret), anchor.max(s.input_caret)))
    }
}

/// 输入框文本区矩形（逻辑坐标，与绘制 / 命中共用同一份布局）。
fn input_text_rect(s: &TaskWinState) -> RECT {
    let in_y = TITLE_H + HEADER_H;
    let prio = prio_chip_rect(s);
    RECT {
        left: 20 + 12,
        top: in_y + 5,
        right: prio.left - 8,
        bottom: in_y + INPUT_H - 5,
    }
}

/// 测量输入缓冲每个字符边界的前缀宽度（逻辑像素），返回长度 = 字符数 + 1 的数组。
/// 仅在文本变化时调用一次，O(n) 次 GDI 测量；拖选 / 光标定位 / 绘制都查表。
unsafe fn measure_input_widths(s: &TaskWinState) -> Vec<i32> {
    let hdc = s.mem_dc;
    let old = SelectObject(hdc, s.font_item);
    let mut widths = Vec::with_capacity(s.input_buffer.chars().count() + 1);
    widths.push(0);
    let mut prefix = String::new();
    for ch in s.input_buffer.chars() {
        prefix.push(ch);
        let mut sz = SIZE::default();
        let wide: Vec<u16> = prefix.encode_utf16().collect();
        let _ = GetTextExtentPoint32W(hdc, &wide, &mut sz);
        widths.push(sz.cx.max(0));
    }
    SelectObject(hdc, old);
    widths
}

/// 文本变化后刷新前缀宽度缓存。
unsafe fn refresh_input_widths(s: &mut TaskWinState) {
    let widths = measure_input_widths(s);
    s.input_widths = widths;
}

/// 第 idx 个字符边界的前缀宽度（越界按文本总宽处理）。
fn width_at(s: &TaskWinState, idx: usize) -> i32 {
    let i = idx.min(buf_char_count(&s.input_buffer));
    s.input_widths.get(i).copied().unwrap_or(0)
}

/// 当前组字串宽度（未组字时为 0）。
unsafe fn comp_width(s: &TaskWinState) -> i32 {
    if s.composing && !s.comp_str.is_empty() {
        text_w(s.mem_dc, s.font_item, &s.comp_str)
    } else {
        0
    }
}

/// 根据光标位置与当前滚动偏移计算新的水平滚动偏移（纯逻辑，便于单测）。
/// 保证 caret_x 落在 [scroll, scroll + visible - 2] 内，且滚动不超过文本末尾。
fn compute_input_scroll(caret_x: i32, total: i32, visible: i32, current: i32) -> i32 {
    let visible = visible.max(1);
    let max_scroll = (total - visible + 2).max(0);
    let mut scroll = current.clamp(0, max_scroll);
    if caret_x - scroll > visible - 2 {
        scroll = caret_x - visible + 2;
    }
    if caret_x - scroll < 0 {
        scroll = caret_x;
    }
    scroll.clamp(0, max_scroll)
}

/// 根据光标位置调整水平滚动偏移，保证光标（含组字串末尾）始终落在可见文本区内。
fn update_input_scroll(s: &mut TaskWinState) {
    let txt = input_text_rect(s);
    let visible = (txt.right - txt.left).max(1);
    let comp_w = unsafe { comp_width(s) };
    let caret_x = width_at(s, s.input_caret) + comp_w;
    let total = width_at(s, buf_char_count(&s.input_buffer)) + comp_w;
    s.input_scroll_x = compute_input_scroll(caret_x, total, visible, s.input_scroll_x);
}

const MAX_INPUT_HISTORY: usize = 100;

/// 修改输入缓冲前记录快照，供输入框内 Ctrl+Z / Ctrl+Y 使用。
fn input_record(s: &mut TaskWinState) {
    s.input_undo.push((s.input_buffer.clone(), s.input_caret));
    if s.input_undo.len() > MAX_INPUT_HISTORY {
        s.input_undo.remove(0);
    }
    s.input_redo.clear();
}

fn input_clear_history(s: &mut TaskWinState) {
    s.input_undo.clear();
    s.input_redo.clear();
}

/// 输入框内撤销；返回是否恢复了快照。
unsafe fn input_undo_step(s: &mut TaskWinState) -> bool {
    if let Some((text, caret)) = s.input_undo.pop() {
        let current = std::mem::replace(&mut s.input_buffer, text);
        s.input_redo.push((current, s.input_caret));
        s.input_caret = caret.min(buf_char_count(&s.input_buffer));
        s.sel_anchor = None;
        s.composing = false;
        s.comp_str.clear();
        refresh_input_widths(s);
        return true;
    }
    false
}

/// 输入框内重做；返回是否恢复了快照。
unsafe fn input_redo_step(s: &mut TaskWinState) -> bool {
    if let Some((text, caret)) = s.input_redo.pop() {
        let current = std::mem::replace(&mut s.input_buffer, text);
        s.input_undo.push((current, s.input_caret));
        s.input_caret = caret.min(buf_char_count(&s.input_buffer));
        s.sel_anchor = None;
        s.composing = false;
        s.comp_str.clear();
        refresh_input_widths(s);
        return true;
    }
    false
}

/// Ctrl+Backspace 按词删除时，光标前一个词的起始字符位置。
fn word_boundary_before(buf: &str, char_idx: usize) -> usize {
    let chars: Vec<char> = buf.chars().take(char_idx).collect();
    let mut i = chars.len();
    while i > 0 && chars[i - 1].is_whitespace() {
        i -= 1;
    }
    while i > 0 && !chars[i - 1].is_whitespace() {
        i -= 1;
    }
    i
}

/// 双击选词：返回 char_idx 所在单词（字母数字 / 下划线 / 汉字连续段）的字符范围。
fn word_range_at(buf: &str, char_idx: usize) -> (usize, usize) {
    let chars: Vec<char> = buf.chars().collect();
    if chars.is_empty() {
        return (0, 0);
    }
    if char_idx >= chars.len() {
        return (chars.len(), chars.len());
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    if !is_word(chars[char_idx]) {
        return (char_idx, char_idx + 1);
    }
    let mut a = char_idx;
    while a > 0 && is_word(chars[a - 1]) {
        a -= 1;
    }
    let mut b = char_idx + 1;
    while b < chars.len() && is_word(chars[b]) {
        b += 1;
    }
    (a, b)
}

/// 有选区时删除选区内容（光标落到选区起点）。
unsafe fn delete_selection(s: &mut TaskWinState) -> bool {
    if let Some((a, b)) = sel_range(s) {
        let start = buf_byte_index(&s.input_buffer, a);
        let end = buf_byte_index(&s.input_buffer, b);
        s.input_buffer.replace_range(start..end, "");
        s.input_caret = a;
        s.sel_anchor = None;
        refresh_input_widths(s);
        return true;
    }
    false
}

/// 在字符前缀宽度表上做二分查找，返回最接近 local（逻辑像素）的字符边界。
fn caret_from_widths(widths: &[i32], local: i32) -> usize {
    let n = widths.len().saturating_sub(1);
    if n == 0 || local <= 0 {
        return 0;
    }
    if local >= widths[n] {
        return n;
    }
    // 找到最后一个宽度 <= local 的字符边界
    let mut lo = 0usize;
    let mut hi = n;
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if widths[mid] <= local {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo < n {
        let left_w = widths[lo];
        let right_w = widths[lo + 1];
        if local - left_w > right_w - local {
            return lo + 1;
        }
    }
    lo
}

/// 把输入框内的鼠标 x 坐标（逻辑像素）换算成最接近的字符位置。
/// 使用缓存的字符宽度表做二分查找，拖选时 O(log n)，不再每次鼠标事件都 O(n²) 量文本。
unsafe fn caret_from_x(s: &TaskWinState, x: i32) -> usize {
    let txt = input_text_rect(s);
    let local = x - txt.left + s.input_scroll_x;
    let n = buf_char_count(&s.input_buffer);
    let fallback;
    let widths: &[i32] = if s.input_widths.len() == n + 1 {
        &s.input_widths
    } else {
        fallback = measure_input_widths(s);
        &fallback
    };
    caret_from_widths(widths, local)
}

/// 剪切板文本格式（CF_UNICODETEXT）。
const CF_UNICODETEXT: u32 = 13;

/// 读取剪贴板中的文本（UTF-16）。
unsafe fn clipboard_get_text() -> Option<String> {
    if OpenClipboard(None).is_err() {
        return None;
    }
    let mut result = None;
    if let Ok(handle) = GetClipboardData(CF_UNICODETEXT) {
        if !handle.is_invalid() {
            let hmem = HGLOBAL(handle.0);
            let ptr = GlobalLock(hmem) as *const u16;
            if !ptr.is_null() {
                let mut len = 0usize;
                while *ptr.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr, len);
                result = Some(String::from_utf16_lossy(slice));
                let _ = GlobalUnlock(hmem);
            }
        }
    }
    let _ = CloseClipboard();
    result
}

/// 把文本写入剪贴板（UTF-16），成功返回 true。
unsafe fn clipboard_set_text(text: &str) -> bool {
    if OpenClipboard(None).is_err() {
        return false;
    }
    let mut ok = false;
    if EmptyClipboard().is_ok() {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let ptr = GlobalLock(hmem) as *mut u16;
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                let _ = GlobalUnlock(hmem);
                // 成功后内存归系统所有，不能释放
                if SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)).is_ok() {
                    ok = true;
                } else {
                    let _ = GlobalFree(hmem);
                }
            } else {
                let _ = GlobalFree(hmem);
            }
        }
    }
    let _ = CloseClipboard();
    ok
}

// ---------- 文本度量与输入法 ----------

/// 输入法诊断日志：仅 debug 构建且设置环境变量 FLOATDO_IME_LOG=1 时启用。
/// 只记录事件类型与长度，绝不写入用户输入文本；release 构建下宏展开为空，连格式化都不执行。
#[cfg(debug_assertions)]
pub(crate) fn ime_log_write(msg: &str) {
    use std::io::Write;
    if std::env::var_os("FLOATDO_IME_LOG").is_none() {
        return;
    }
    let path = std::env::temp_dir().join("floatdo_ime.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{}", msg);
    }
}

#[cfg(debug_assertions)]
macro_rules! ime_log {
    ($($arg:tt)*) => { $crate::taskwin::ime_log_write(&format!($($arg)*)) };
}

/// release 构建下日志宏编译为空，不产生任何代码或字符串。
#[cfg(not(debug_assertions))]
macro_rules! ime_log {
    ($($arg:tt)*) => {};
}

pub(crate) use ime_log;

/// 启动时清掉旧版本遗留的输入法调试日志（其中可能含有明文任务标题）。
pub fn cleanup_ime_log() {
    let _ = std::fs::remove_file(std::env::temp_dir().join("floatdo_ime.log"));
}

/// 用指定字体度量文本宽高；空串返回行高（宽为 0）。
unsafe fn text_extent(hdc: HDC, font: HFONT, text: &str) -> (i32, i32) {
    let old = SelectObject(hdc, font);
    let mut sz = SIZE::default();
    if text.is_empty() {
        let sample: Vec<u16> = "Ag".encode_utf16().collect();
        let _ = GetTextExtentPoint32W(hdc, &sample, &mut sz);
        SelectObject(hdc, old);
        (0, if sz.cy > 0 { sz.cy } else { 20 })
    } else {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let _ = GetTextExtentPoint32W(hdc, &wide, &mut sz);
        SelectObject(hdc, old);
        (sz.cx, if sz.cy > 0 { sz.cy } else { 20 })
    }
}

unsafe fn text_w(hdc: HDC, font: HFONT, text: &str) -> i32 {
    text_extent(hdc, font, text).0
}

/// 从输入法上下文读取组合串 / 结果串。
unsafe fn ime_string(himc: HIMC, kind: IME_COMPOSITION_STRING) -> Option<String> {
    let bytes = ImmGetCompositionStringW(himc, kind, None, 0);
    if bytes <= 0 {
        return None;
    }
    let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
    let got = ImmGetCompositionStringW(
        himc,
        kind,
        Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
        bytes as u32,
    );
    if got <= 0 {
        return None;
    }
    let n = ((got as usize) / 2).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// 把输入法的组合窗口定位到输入框光标处（候选框跟随其后）。
unsafe fn position_ime_window(hwnd: HWND, s: &TaskWinState) {
    let himc = ImmGetContext(hwnd);
    if himc.is_invalid() {
        return;
    }
    let comp_w = text_w(s.mem_dc, s.font_item, &s.comp_str);
    let caret_x = width_at(s, s.input_caret) - s.input_scroll_x + comp_w;
    let x = (20 + 12) as f32 * s.scale + caret_x as f32 * s.scale;
    let y = (TITLE_H + HEADER_H + INPUT_H - 12) as f32 * s.scale;
    let cf = COMPOSITIONFORM {
        dwStyle: CFS_POINT,
        ptCurrentPos: POINT {
            x: x.round() as i32,
            y: y.round() as i32,
        },
        rcArea: RECT::default(),
    };
    let _ = ImmSetCompositionWindow(himc, &cf);
    let _ = ImmReleaseContext(hwnd, himc);
}

// ---------- TSF 回调（由 tsf.rs 调用） ----------

/// 输入框光标的屏幕矩形，供输入法定位候选框。
pub fn tsf_caret_rect() -> RECT {
    unsafe {
        if taskwin_ptr().is_null() {
            return RECT {
                left: 0,
                top: 0,
                right: 1,
                bottom: 1,
            };
        }
        let s = st();
        let comp_w = if s.comp_str.is_empty() {
            0
        } else {
            text_w(s.mem_dc, s.font_item, &s.comp_str)
        };
        let x = 20 + 12 + width_at(s, s.input_caret) - s.input_scroll_x + comp_w;
        let (_, h) = text_extent(s.mem_dc, s.font_item, "");
        // 逻辑坐标 → 物理客户区坐标，再换算到屏幕
        let mut p = POINT {
            x: (x as f32 * s.scale).round() as i32,
            y: ((TITLE_H + HEADER_H + (INPUT_H - h) / 2) as f32 * s.scale).round() as i32,
        };
        let _ = ClientToScreen(s.hwnd, &mut p);
        let h_phys = (h as f32 * s.scale).round().max(1.0) as i32;
        RECT {
            left: p.x,
            top: p.y,
            right: p.x + (2.0 * s.scale).round().max(1.0) as i32,
            bottom: p.y + h_phys,
        }
    }
}

/// 输入框的屏幕矩形。
pub fn tsf_input_rect() -> RECT {
    unsafe {
        if taskwin_ptr().is_null() {
            return RECT::default();
        }
        let s = st();
        let mut tl = POINT {
            x: (20.0 * s.scale).round() as i32,
            y: ((TITLE_H + HEADER_H + 5) as f32 * s.scale).round() as i32,
        };
        let mut br = POINT {
            x: ((WIN_W - 20) as f32 * s.scale).round() as i32,
            y: ((TITLE_H + HEADER_H + INPUT_H - 5) as f32 * s.scale).round() as i32,
        };
        let _ = ClientToScreen(s.hwnd, &mut tl);
        let _ = ClientToScreen(s.hwnd, &mut br);
        RECT {
            left: tl.x,
            top: tl.y,
            right: br.x,
            bottom: br.y,
        }
    }
}

pub fn tsf_begin_composition() {
    unsafe {
        if taskwin_ptr().is_null() {
            return;
        }
        let s = st();
        s.composing = true;
        s.comp_str.clear();
        // 组字开始就用拼音替换选中的文本，避免旧文字与新拼音叠在一起
        if sel_range(s).is_some() {
            input_record(s);
        }
        delete_selection(s);
        let hwnd = s.hwnd;
        invalidate_input(hwnd);
        let _ = UpdateWindow(hwnd);
    }
}

pub fn tsf_update_composition(text: String) {
    unsafe {
        if taskwin_ptr().is_null() {
            return;
        }
        let s = st();
        s.composing = !text.is_empty();
        s.comp_str = text;
        let hwnd = s.hwnd;
        invalidate_input(hwnd);
        reset_caret(hwnd, s);
        let _ = UpdateWindow(hwnd);
    }
}

pub fn tsf_end_composition(committed: Option<String>) {
    unsafe {
        if taskwin_ptr().is_null() {
            return;
        }
        let s = st();
        s.composing = false;
        s.comp_str.clear();
        if let Some(text) = committed {
            input_record(s);
            delete_selection(s);
            for ch in text.chars() {
                if ch.is_control() {
                    continue;
                }
                buf_insert(&mut s.input_buffer, s.input_caret, ch);
                s.input_caret += 1;
            }
            s.sel_anchor = None;
            refresh_input_widths(s);
        }
        let hwnd = s.hwnd;
        invalidate_input(hwnd);
        reset_caret(hwnd, s);
        let _ = UpdateWindow(hwnd);
    }
}

/// 数据落盘失败时弹窗提示，避免出现「界面显示成功、重启后任务消失」的静默失败。
fn show_save_error(hwnd: HWND, err: &str) {
    let text: Vec<u16> = format!(
        "保存任务失败：{}\n\n请检查数据目录是否可写、磁盘是否已满。",
        err
    )
    .encode_utf16()
    .chain(std::iter::once(0))
    .collect();
    let title: Vec<u16> = "FloatDo".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(
            hwnd,
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONWARNING,
        );
    }
}

/// 退出编辑/新建状态并清空输入框。
fn clear_input(s: &mut TaskWinState) {
    ime_log!(
        "CLEAR_INPUT buf_len={} comp_len={}",
        s.input_buffer.chars().count(),
        s.comp_str.chars().count()
    );
    s.input_buffer.clear();
    s.input_widths = vec![0];
    s.input_scroll_x = 0;
    input_clear_history(s);
    s.last_click_at = None;
    s.input_date = None;
    s.input_caret = 0;
    s.sel_anchor = None;
    s.text_dragging = false;
    s.input_priority = 0;
    s.composing = false;
    s.comp_str.clear();
    s.editing_id = None;
    s.input_visible = false;
}

/// 进入编辑状态：把已设定任务的标题、日期与重要性载入输入框。
unsafe fn begin_edit(task: &crate::store::Task) {
    let s = st();
    s.input_visible = true;
    s.editing_id = Some(task.id.clone());
    s.input_buffer = task.title.clone();
    s.input_date = task.due_date.clone();
    s.input_caret = buf_char_count(&s.input_buffer);
    s.input_scroll_x = 0;
    input_clear_history(s);
    refresh_input_widths(s);
    s.sel_anchor = None;
    s.text_dragging = false;
    s.input_priority = task.level();
    s.composing = false;
    s.comp_str.clear();
    let hwnd = s.hwnd;
    let _ = SetFocus(hwnd);
    reset_caret(hwnd, s);
    let _ = InvalidateRect(hwnd, None, false);
}

// ---------- 日期选择弹层（全自绘） ----------

fn cal_prev_rect() -> RECT {
    RECT {
        left: CAL_PAD,
        top: CAL_HDR_Y,
        right: CAL_PAD + 28,
        bottom: CAL_HDR_Y + CAL_HDR_H,
    }
}

fn cal_next_rect() -> RECT {
    RECT {
        left: CAL_W - CAL_PAD - 28,
        top: CAL_HDR_Y,
        right: CAL_W - CAL_PAD,
        bottom: CAL_HDR_Y + CAL_HDR_H,
    }
}

fn cal_day_rect(idx: i32) -> RECT {
    let col = idx % 7;
    let row = idx / 7;
    RECT {
        left: CAL_PAD + col * CAL_CELL,
        top: CAL_GRID_Y + row * CAL_CELL,
        right: CAL_PAD + col * CAL_CELL + CAL_CELL,
        bottom: CAL_GRID_Y + row * CAL_CELL + CAL_CELL,
    }
}

fn cal_footer_rect(i: i32) -> RECT {
    let w = (CAL_W - CAL_PAD * 2 - 8) / 2;
    let left = CAL_PAD + i * (w + 8);
    RECT {
        left,
        top: CAL_FOOT_Y,
        right: left + w,
        bottom: CAL_FOOT_Y + CAL_FOOT_H,
    }
}

fn cal_first_weekday(year: i32, month: u32) -> i32 {
    NaiveDate::from_ymd_opt(year, month, 1)
        .map(|d| d.weekday().num_days_from_sunday() as i32)
        .unwrap_or(0)
}

fn cal_days_in_month(year: i32, month: u32) -> i32 {
    let (ny, nm) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    match (
        NaiveDate::from_ymd_opt(year, month, 1),
        NaiveDate::from_ymd_opt(ny, nm, 1),
    ) {
        (Some(a), Some(b)) => (b - a).num_days() as i32,
        _ => 30,
    }
}

/// 网格位置对应的日期（不在本月的格子返回 None）。
fn cal_day_at_index(year: i32, month: u32, idx: i32) -> Option<u32> {
    let day = idx - cal_first_weekday(year, month) + 1;
    if (1..=cal_days_in_month(year, month)).contains(&day) {
        Some(day as u32)
    } else {
        None
    }
}

fn cal_day_at(cal: &CalState, idx: i32) -> Option<u32> {
    cal_day_at_index(cal.view_year, cal.view_month, idx)
}

fn cal_hit(cal: &CalState, p: POINT) -> i32 {
    if in_rect(cal_prev_rect(), p) {
        return CAL_HIT_PREV;
    }
    if in_rect(cal_next_rect(), p) {
        return CAL_HIT_NEXT;
    }
    if in_rect(cal_footer_rect(0), p) {
        return CAL_HIT_TODAY;
    }
    if in_rect(cal_footer_rect(1), p) {
        return CAL_HIT_CLEAR;
    }
    for idx in 0..CAL_ROWS * 7 {
        if cal_day_at(cal, idx).is_some() && in_rect(cal_day_rect(idx), p) {
            return idx;
        }
    }
    CAL_HIT_NONE
}

unsafe fn hide_calendar() {
    let ptr = cal_ptr();
    if !ptr.is_null() {
        let _ = ShowWindow((*ptr).hwnd, SW_HIDE);
        set_cal_hide_at(Some(std::time::Instant::now()));
    }
}

unsafe fn toggle_calendar(main: HWND) {
    let ptr = cal_ptr();
    if ptr.is_null() {
        return;
    }
    if IsWindowVisible((*ptr).hwnd).as_bool() {
        hide_calendar();
        return;
    }
    // 弹层刚因点击别处而关闭时，不要被同一次点击立刻重新打开
    if let Some(t) = cal_hide_at() {
        if t.elapsed() < std::time::Duration::from_millis(150) {
            return;
        }
    }
    show_calendar(main);
}

/// 在日期胶囊下方（空间不足时上方）弹出日历。
unsafe fn show_calendar(main: HWND) {
    let cal = &mut *cal_ptr();
    let s = st();
    let base = s
        .input_date
        .as_deref()
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
        .unwrap_or_else(|| Local::now().date_naive());
    cal.view_year = base.year();
    cal.view_month = base.month();
    cal.hover = CAL_HIT_NONE;

    let chip = chip_rect(s);
    let scale = s.scale;
    cal.scale = scale;
    let cw = phys_px(CAL_W, scale);
    let ch = phys_px(CAL_H, scale);
    // 逻辑客户区坐标 → 物理像素，再换算到屏幕
    let mut below = POINT {
        x: (chip.left as f32 * scale).round() as i32,
        y: (chip.bottom as f32 * scale).round() as i32 + 6,
    };
    let mut above = POINT {
        x: (chip.left as f32 * scale).round() as i32,
        y: (chip.top as f32 * scale).round() as i32 - 6,
    };
    let _ = ClientToScreen(main, &mut below);
    let _ = ClientToScreen(main, &mut above);

    let mon = MonitorFromWindow(main, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = GetMonitorInfoW(mon, &mut mi);
    let work = mi.rcWork;

    let x = below.x.clamp(work.left, (work.right - cw).max(work.left));
    let y = if below.y + ch <= work.bottom {
        below.y
    } else {
        (above.y - ch).max(work.top)
    };

    let _ = SetWindowPos(cal.hwnd, HWND_TOPMOST, x, y, cw, ch, SWP_NOACTIVATE);
    let _ = ShowWindow(cal.hwnd, SW_SHOW);
    let _ = SetForegroundWindow(cal.hwnd);
    let _ = SetFocus(cal.hwnd);
    let _ = InvalidateRect(cal.hwnd, None, false);
    // 分层窗口必须先 UpdateLayeredWindow 才有内容，强制立即画首帧
    let _ = UpdateWindow(cal.hwnd);
}

/// 选定日期（None 表示清除），关闭弹层并把焦点交回任务窗口。
unsafe fn apply_date(date: Option<String>) {
    let s = st();
    s.input_date = date;
    let main = s.hwnd;
    hide_calendar();
    let _ = InvalidateRect(main, None, false);
    let _ = SetForegroundWindow(main);
    let _ = SetFocus(main);
    reset_caret(main, s);
}

/// 鼠标是否位于某张任务卡片上（用于切换手形光标，卡片可点击编辑）。
fn over_card_action(s: &TaskWinState, x: i32, y: i32) -> bool {
    if !(MARGIN_X..=WIN_W - MARGIN_X).contains(&x) {
        return false;
    }
    let count = lock_store(s).count() as i32;
    let top = list_top(s) - s.scroll_y;
    for idx in 0..count {
        let y0 = top + idx * (CARD_H + CARD_GAP);
        if y >= y0 && y <= y0 + CARD_H {
            return true;
        }
    }
    false
}

/// 输入框是否处于「可显示插入光标」状态（打开且窗口持有焦点）。
unsafe fn caret_active(hwnd: HWND, s: &TaskWinState) -> bool {
    s.input_visible && GetFocus() == hwnd
}

/// 让插入光标立即可见并重启闪烁计时（打字时保持常亮）。
unsafe fn reset_caret(hwnd: HWND, s: &mut TaskWinState) {
    update_input_scroll(s);
    if !caret_active(hwnd, s) {
        stop_caret(hwnd, s);
        return;
    }
    s.caret_on = true;
    SetTimer(hwnd, TIMER_CARET, 530, None);
    invalidate_input(hwnd);
}

/// 停止闪烁并隐藏插入光标。
unsafe fn stop_caret(hwnd: HWND, s: &mut TaskWinState) {
    let _ = KillTimer(hwnd, TIMER_CARET);
    if s.caret_on {
        s.caret_on = false;
        invalidate_input(hwnd);
    }
}

unsafe extern "system" fn task_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if taskwin_ptr().is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    match msg {
        // 第二个实例启动时发来的唤醒消息：把已有任务窗口带到前台
        m if m == crate::WM_FLOATDO_SHOW => {
            show_current();
            LRESULT(0)
        }
        WM_PAINT => {
            paint(hwnd);
            LRESULT(0)
        }
        // 分层窗口只有 UpdateLayeredWindow 过才有内容，显示时必须整窗重绘一次
        WM_SHOWWINDOW => {
            if wparam.0 != 0 {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        // 窗口被拖到不同缩放比例的显示器：按新 DPI 重建位图并跟随系统建议矩形
        WM_DPICHANGED => {
            let s = st();
            let new_dpi = (wparam.0 & 0xFFFF) as u32;
            let suggested = lparam.0 as *const RECT;
            hide_calendar();
            rebuild_task_buffers(s, new_dpi);
            let pw = s.phys_w();
            let ph = s.phys_h();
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
            let _ = SetWindowPos(hwnd, None, x, y, pw, ph, flags);
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_SETFOCUS => {
            crate::tsf::set_focus(true);
            reset_caret(hwnd, st());
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            crate::tsf::set_focus(false);
            let s = st();
            s.composing = false;
            s.comp_str.clear();
            stop_caret(hwnd, s);
            LRESULT(0)
        }
        // 组合串由输入框内嵌绘制，隐藏系统自带的组合窗口（候选框仍正常显示）
        WM_IME_SETCONTEXT => {
            ime_log!("SETCONTEXT w={} l={:#x}", wparam.0, lparam.0 as u32);
            let lp = LPARAM((lparam.0 as usize & !(ISC_SHOWUICOMPOSITIONWINDOW as usize)) as isize);
            DefWindowProcW(hwnd, msg, wparam, lp)
        }
        WM_IME_STARTCOMPOSITION => {
            if crate::tsf::is_active() {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            let s = st();
            s.composing = true;
            // 组字开始就删除选中的文本（与普通编辑框一致）
            delete_selection(s);
            ime_log!(
                "START visible={} comp_len={}",
                s.input_visible,
                s.comp_str.chars().count()
            );
            if s.input_visible {
                invalidate_input(hwnd);
                let _ = UpdateWindow(hwnd);
            }
            // 不清空 comp_str、也不立即重绘：组字过程中输入法可能反复发此消息，
            // 清空并强制刷新会出现「拼音闪一下又变回占位文字」
            if s.input_visible {
                position_ime_window(hwnd, s);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_IME_COMPOSITION => {
            if crate::tsf::is_active() {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            let s = st();
            let flags = lparam.0 as u32;
            let mut handled = false; // 结果串已由我们插入
            let mut read_comp = false; // 成功读取到组合串
            if s.input_visible {
                let himc = ImmGetContext(hwnd);
                ime_log!(
                    "COMP flags={:#x} himc_invalid={} vis={}",
                    flags,
                    himc.is_invalid(),
                    s.input_visible
                );
                if !himc.is_invalid() {
                    if flags & GCS_RESULTSTR.0 != 0 {
                        if let Some(text) = ime_string(himc, GCS_RESULTSTR) {
                            ime_log!("COMP result_len={}", text.chars().count());
                            input_record(s);
                            delete_selection(s);
                            for ch in text.chars() {
                                if ch.is_control() {
                                    continue;
                                }
                                buf_insert(&mut s.input_buffer, s.input_caret, ch);
                                s.input_caret += 1;
                            }
                            s.sel_anchor = None;
                            s.comp_str.clear();
                            refresh_input_widths(s);
                            handled = true;
                        }
                    }
                    if flags & GCS_COMPSTR.0 != 0 && !handled {
                        if let Some(text) = ime_string(himc, GCS_COMPSTR) {
                            ime_log!("COMP comp_len={}", text.chars().count());
                            s.comp_str = text;
                            read_comp = true;
                        }
                    }
                    let _ = ImmReleaseContext(hwnd, himc);
                    s.composing = !s.comp_str.is_empty();
                    ime_log!(
                        "COMP after buf_len={} comp_len={} composing={}",
                        s.input_buffer.chars().count(),
                        s.comp_str.chars().count(),
                        s.composing
                    );
                    if s.input_visible {
                        position_ime_window(hwnd, s);
                        invalidate_input(hwnd);
                        reset_caret(hwnd, s);
                        let _ = UpdateWindow(hwnd);
                    }
                }
            }
            if handled {
                // 结果串已由我们插入，不能再交给 DefWindowProc，否则会重复生成 WM_CHAR
                LRESULT(0)
            } else {
                // 只有「完全没读到组合串」时才清状态（避免组字标记卡住）；
                // 读到组合串后不能清，否则内嵌拼音刚画出来就被抹掉
                if !read_comp {
                    s.composing = false;
                    s.comp_str.clear();
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_IME_ENDCOMPOSITION => {
            if crate::tsf::is_active() {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            let s = st();
            ime_log!(
                "END buf_len={} comp_len={}",
                s.input_buffer.chars().count(),
                s.comp_str.chars().count()
            );
            s.composing = false;
            s.comp_str.clear();
            if s.input_visible {
                invalidate_input(hwnd);
                reset_caret(hwnd, s);
                let _ = UpdateWindow(hwnd);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_CARET {
                let s = st();
                s.caret_on = !s.caret_on;
                invalidate_input(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let s = st();
            let p = to_logical(point_from_lparam(lparam), s.scale);
            if p.y < TITLE_H {
                if p.x <= 45 {
                    hide_current();
                    return LRESULT(0);
                }
                s.dragging = true;
                let mut gp = POINT::default();
                let _ = GetCursorPos(&mut gp);
                let mut rc = RECT::default();
                let _ = GetWindowRect(hwnd, &mut rc);
                s.drag_off = POINT {
                    x: gp.x - rc.left,
                    y: gp.y - rc.top,
                };
                SetCapture(hwnd);
                return LRESULT(0);
            }
            if p.y < TITLE_H + HEADER_H && p.x > WIN_W - 60 {
                let open = !s.input_visible;
                clear_input(s);
                s.input_visible = open;
                let _ = InvalidateRect(hwnd, None, false);
                reset_caret(hwnd, s);
                return LRESULT(0);
            }
            if s.input_visible && p.y >= TITLE_H + HEADER_H && p.y < TITLE_H + HEADER_H + INPUT_H {
                if in_rect(prio_chip_rect(s), p) {
                    s.input_priority = (s.input_priority + 1) % 3;
                    invalidate_input(hwnd);
                    reset_caret(hwnd, s);
                } else if in_rect(chip_rect(s), p) {
                    toggle_calendar(hwnd);
                } else {
                    let _ = SetFocus(hwnd);
                    let caret = caret_from_x(s, p.x);
                    let now = std::time::Instant::now();
                    let is_double = s.last_click_at.is_some_and(|t| {
                        now.duration_since(t) < std::time::Duration::from_millis(400)
                            && s.last_click_pt.x == p.x
                            && s.last_click_pt.y == p.y
                    });
                    if is_double && !s.input_buffer.is_empty() {
                        // 双击选词：选中点击位置所在的完整单词
                        let (a, b) = word_range_at(&s.input_buffer, caret);
                        s.input_caret = b;
                        s.sel_anchor = Some(a);
                        s.text_dragging = false;
                        s.last_click_at = None;
                    } else {
                        s.input_caret = caret;
                        s.sel_anchor = Some(caret);
                        s.text_dragging = true;
                        SetCapture(hwnd);
                        s.last_click_at = Some(now);
                        s.last_click_pt = p;
                    }
                    reset_caret(hwnd, s);
                }
                return LRESULT(0);
            }
            // 滚动条：拖滑块或点轨道翻页
            if let Some(m) = sb_metrics(s) {
                let thumb = m.thumb(s.scroll_y);
                if in_rect(thumb, p) {
                    s.sb_dragging = true;
                    s.sb_grab = p.y - thumb.top;
                    SetCapture(hwnd);
                    return LRESULT(0);
                }
                if in_rect(m.track, p) {
                    let page = (WIN_H - list_top(s)).max(CARD_H);
                    if p.y < thumb.top {
                        s.scroll_y = (s.scroll_y - page).clamp(0, m.maxs);
                    } else {
                        s.scroll_y = (s.scroll_y + page).clamp(0, m.maxs);
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                    return LRESULT(0);
                }
            }
            let top = list_top(s) - s.scroll_y;
            let tasks = lock_store(s).all();
            for (idx, task) in tasks.iter().enumerate() {
                let idx = idx as i32;
                let y0 = top + idx * (CARD_H + CARD_GAP);
                let y1 = y0 + CARD_H;
                if p.y >= y0 && p.y <= y1 {
                    if p.x >= MARGIN_X + 15 && p.x <= MARGIN_X + 15 + 22 {
                        let id = task.id.clone();
                        let result = lock_store(s).toggle(&id);
                        if let Err(e) = result {
                            show_save_error(hwnd, &e);
                        }
                        let _ = InvalidateRect(hwnd, None, false);
                        return LRESULT(0);
                    }
                    if p.x >= WIN_W - MARGIN_X - 24 - 12 && p.x <= WIN_W - MARGIN_X {
                        let id = task.id.clone();
                        let result = lock_store(s).delete(&id);
                        if let Err(e) = result {
                            show_save_error(hwnd, &e);
                        }
                        if s.editing_id.as_deref() == Some(id.as_str()) {
                            clear_input(s);
                        }
                        let _ = InvalidateRect(hwnd, None, false);
                        return LRESULT(0);
                    }
                    // 卡片其余区域 → 编辑该任务的文本与日期
                    if s.editing_id.as_deref() != Some(task.id.as_str()) {
                        let target = task.clone();
                        begin_edit(&target);
                    } else {
                        let _ = SetFocus(hwnd);
                        reset_caret(hwnd, s);
                    }
                    return LRESULT(0);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let s = st();
            if s.sb_dragging {
                let p = to_logical(point_from_lparam(lparam), s.scale);
                if let Some(m) = sb_metrics(s) {
                    let target = p.y - s.sb_grab - m.track.top;
                    let new_y = if m.travel > 0 {
                        ((target.clamp(0, m.travel) as f32 / m.travel as f32) * m.maxs as f32)
                            .round() as i32
                    } else {
                        0
                    };
                    // 位置没变就不重绘，避免拖动时每来一个鼠标事件都整窗重画
                    if new_y != s.scroll_y {
                        s.scroll_y = new_y;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            if s.text_dragging {
                let p = to_logical(point_from_lparam(lparam), s.scale);
                let caret = caret_from_x(s, p.x);
                if caret != s.input_caret {
                    s.input_caret = caret;
                    reset_caret(hwnd, s);
                }
            }
            if s.dragging {
                let mut gp = POINT::default();
                let _ = GetCursorPos(&mut gp);
                let nx = gp.x - s.drag_off.x;
                let ny = gp.y - s.drag_off.y;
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
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                let s = st();
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                let _ = ScreenToClient(hwnd, &mut p);
                let p = to_logical(p, s.scale);
                let icon = if p.y < TITLE_H {
                    if p.x <= 45 {
                        IDC_HAND
                    } else {
                        IDC_ARROW
                    }
                } else if p.y < TITLE_H + HEADER_H {
                    if p.x > WIN_W - 60 {
                        IDC_HAND
                    } else {
                        IDC_ARROW
                    }
                } else if s.input_visible && p.y < TITLE_H + HEADER_H + INPUT_H {
                    if in_rect(chip_rect(s), p) || in_rect(prio_chip_rect(s), p) {
                        IDC_HAND
                    } else {
                        IDC_IBEAM
                    }
                } else if over_card_action(s, p.x, p.y) || over_scrollbar(s, p) {
                    IDC_HAND
                } else {
                    IDC_ARROW
                };
                let _ = SetCursor(LoadCursorW(None, icon).unwrap_or_default());
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONUP => {
            let s = st();
            if s.sb_dragging {
                s.sb_dragging = false;
                let _ = ReleaseCapture();
                return LRESULT(0);
            }
            if s.text_dragging {
                s.text_dragging = false;
                if s.sel_anchor == Some(s.input_caret) {
                    s.sel_anchor = None;
                }
                let _ = ReleaseCapture();
                invalidate_input(hwnd);
                return LRESULT(0);
            }
            if s.dragging {
                // 拖动结束：把窗口位置写入 settings.json，下次启动还原
                let mut rc = RECT::default();
                if GetWindowRect(hwnd, &mut rc).is_ok() {
                    crate::settings::set_taskwin_pos([rc.left, rc.top]);
                }
            }
            s.dragging = false;
            let _ = ReleaseCapture();
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            let s = st();
            s.text_dragging = false;
            s.sb_dragging = false;
            s.dragging = false;
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let s = st();
            let delta = ((wparam.0 >> 16) as i16) as i32;
            let maxs = scroll_max(lock_store(s).count(), list_top(s));
            // 触控板平滑滚动每次只发很小的 delta（常远小于 120），
            // 直接 delta/120 会被整数除法截断成 0 导致几乎不动；
            // 这里把余量累积起来换算成像素位移，滚动手感才连续
            let unit = CARD_H + CARD_GAP;
            let acc = s.wheel_accum + delta * unit;
            let px = acc / 120;
            let target = s.scroll_y - px;
            let new_y = target.clamp(0, maxs);
            // 已到边界时丢掉余量，避免反向滚动时出现迟滞
            s.wheel_accum = if new_y == target { acc - px * 120 } else { 0 };
            if new_y != s.scroll_y {
                s.scroll_y = new_y;
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let mut handled = false;
            let s = st();
            let vk = wparam.0 as u16;
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            // Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z：输入框打开时作用于文本缓冲自身，否则撤销 / 重做任务
            if ctrl && (vk == VK_Z.0 || vk == VK_Y.0) {
                let is_undo = vk == VK_Z.0 && !shift;
                if s.input_visible {
                    let changed = if is_undo {
                        input_undo_step(s)
                    } else {
                        input_redo_step(s)
                    };
                    if changed {
                        invalidate_input(hwnd);
                        reset_caret(hwnd, s);
                    }
                    return LRESULT(0);
                }
                let changed = {
                    let mut store = lock_store(s);
                    if is_undo {
                        store.undo()
                    } else {
                        store.redo()
                    }
                };
                match changed {
                    Ok(true) => {
                        let maxs = scroll_max(lock_store(s).count(), list_top(s));
                        s.scroll_y = s.scroll_y.clamp(0, maxs);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    Ok(false) => {}
                    Err(e) => {
                        // 内存里的任务已经变了，界面要刷新；同时提示落盘失败
                        let _ = InvalidateRect(hwnd, None, false);
                        show_save_error(hwnd, &e);
                    }
                }
                return LRESULT(0);
            }
            if s.input_visible {
                let len = buf_char_count(&s.input_buffer);
                let old_caret = s.input_caret;
                let mut moved = false;
                if vk == VK_LEFT.0 {
                    if s.input_caret > 0 {
                        s.input_caret -= 1;
                    }
                    moved = true;
                } else if vk == VK_RIGHT.0 {
                    if s.input_caret < len {
                        s.input_caret += 1;
                    }
                    moved = true;
                } else if vk == VK_HOME.0 {
                    s.input_caret = 0;
                    moved = true;
                } else if vk == VK_END.0 {
                    s.input_caret = len;
                    moved = true;
                } else if ctrl && vk == VK_BACK.0 {
                    // Ctrl+Backspace 按词删除
                    if sel_range(s).is_some() {
                        input_record(s);
                        delete_selection(s);
                        handled = true;
                    } else if s.input_caret > 0 {
                        input_record(s);
                        let start = word_boundary_before(&s.input_buffer, s.input_caret);
                        let b0 = buf_byte_index(&s.input_buffer, start);
                        let b1 = buf_byte_index(&s.input_buffer, s.input_caret);
                        s.input_buffer.replace_range(b0..b1, "");
                        s.input_caret = start;
                        s.sel_anchor = None;
                        refresh_input_widths(s);
                        handled = true;
                    }
                } else if vk == VK_DELETE.0 {
                    if sel_range(s).is_some() || s.input_caret < len {
                        input_record(s);
                        if !delete_selection(s) {
                            buf_remove_at(&mut s.input_buffer, s.input_caret);
                            refresh_input_widths(s);
                        }
                        s.sel_anchor = None;
                    }
                    handled = true;
                } else if ctrl && (vk == VK_C.0 || vk == VK_X.0 || vk == VK_V.0) {
                    // 复制 / 剪切 / 粘贴
                    if vk == VK_V.0 {
                        if let Some(text) = clipboard_get_text() {
                            let cleaned =
                                text.replace("\r\n", " ").replace(['\n', '\r', '\t'], " ");
                            input_record(s);
                            delete_selection(s);
                            for ch in cleaned.chars() {
                                if ch.is_control() {
                                    continue;
                                }
                                buf_insert(&mut s.input_buffer, s.input_caret, ch);
                                s.input_caret += 1;
                            }
                            s.sel_anchor = None;
                            refresh_input_widths(s);
                        }
                    } else if let Some((a, b)) = sel_range(s) {
                        let text: String = s.input_buffer.chars().skip(a).take(b - a).collect();
                        if clipboard_set_text(&text) && vk == VK_X.0 {
                            input_record(s);
                            delete_selection(s);
                            s.sel_anchor = None;
                        }
                    }
                    handled = true;
                } else if vk == VK_A.0 && ctrl {
                    s.sel_anchor = Some(0);
                    s.input_caret = len;
                    handled = true;
                }
                if moved {
                    handled = true;
                    if shift {
                        if s.sel_anchor.is_none() {
                            s.sel_anchor = Some(old_caret);
                        }
                    } else {
                        s.sel_anchor = None;
                    }
                    if s.sel_anchor == Some(s.input_caret) {
                        s.sel_anchor = None;
                    }
                }
                if handled {
                    invalidate_input(hwnd);
                    reset_caret(hwnd, s);
                }
            }
            if handled {
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_CHAR => {
            let s = st();
            if s.input_visible {
                ime_log!(
                    "CHAR composing={} comp_len={} buf_len={}",
                    s.composing,
                    s.comp_str.chars().count(),
                    s.input_buffer.chars().count()
                );
                // 只有在真正拿到输入法组合串（可内嵌显示）时才屏蔽直接字符；
                // 部分输入法（如微软拼音的 IMM 兼容模式）不会给组合串，而是把
                // 拼音字母直接作为 WM_CHAR 发过来，此时必须照常写入输入框，
                // 否则拼音就只剩下输入法自己的悬浮候选条，输入框里什么都看不到
                if s.composing && !s.comp_str.is_empty() {
                    return LRESULT(0);
                }
                let c = wparam.0 as u32;
                match c {
                    13 => {
                        let title = s.input_buffer.trim().to_string();
                        if !title.is_empty() {
                            let date = s.input_date.clone();
                            let editing = s.editing_id.clone();
                            let priority = s.input_priority;
                            let result = {
                                let mut store = lock_store(s);
                                match editing {
                                    Some(id) => store
                                        .update(&id, &title, date.as_deref(), priority)
                                        .map(|_| ()),
                                    None => {
                                        store.add(&title, date.as_deref(), priority).map(|_| ())
                                    }
                                }
                            };
                            if let Err(e) = result {
                                show_save_error(hwnd, &e);
                            }
                        }
                        clear_input(s);
                        let _ = InvalidateRect(hwnd, None, false);
                        reset_caret(hwnd, s);
                    }
                    8 => {
                        if sel_range(s).is_some() || s.input_caret > 0 {
                            input_record(s);
                        }
                        if !delete_selection(s) && s.input_caret > 0 {
                            buf_remove_before(&mut s.input_buffer, s.input_caret);
                            s.input_caret -= 1;
                            refresh_input_widths(s);
                        }
                        s.sel_anchor = None;
                        invalidate_input(hwnd);
                        reset_caret(hwnd, s);
                    }
                    27 => {
                        clear_input(s);
                        let _ = InvalidateRect(hwnd, None, false);
                        reset_caret(hwnd, s);
                    }
                    _ => {
                        if let Some(ch) = char::from_u32(c) {
                            if !ch.is_control() {
                                input_record(s);
                                delete_selection(s);
                                buf_insert(&mut s.input_buffer, s.input_caret, ch);
                                s.input_caret += 1;
                                s.sel_anchor = None;
                                refresh_input_widths(s);
                                invalidate_input(hwnd);
                                reset_caret(hwnd, s);
                            }
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 打字时只需重绘输入框那一条区域，任务列表保持原样，避免整窗闪烁。
unsafe fn invalidate_input(hwnd: HWND) {
    // InvalidateRect 使用物理客户区坐标
    let scale = {
        let ptr = taskwin_ptr();
        if ptr.is_null() {
            1.0
        } else {
            (*ptr).scale
        }
    };
    let top = TITLE_H + HEADER_H;
    let rc = RECT {
        left: 0,
        top: (top as f32 * scale).floor() as i32,
        right: phys_px(WIN_W, scale),
        bottom: phys_px(top + INPUT_H, scale),
    };
    let _ = InvalidateRect(hwnd, Some(&rc), false);
}

unsafe fn paint(hwnd: HWND) {
    let s = st();
    let mut ps = PAINTSTRUCT::default();
    let _ = BeginPaint(hwnd, &mut ps);

    if s.dib_bits.is_null() || s.cache_bits.is_null() {
        let _ = EndPaint(hwnd, &ps);
        return;
    }

    // 画入 32 位 DIB（物理像素尺寸 = 逻辑尺寸 × scale），再用 UpdateLayeredWindow 逐像素上屏，
    // 圆角由 alpha 渐变实现抗锯齿；DIB 与 DC 在 create() 时创建并复用，这里只清空重绘。
    // 内存 DC 设置了 DPI 映射，所有 GDI 绘制继续使用逻辑坐标，由系统放大到物理像素。
    let bits = s.dib_bits;
    let mem = s.mem_dc;
    let scale = s.scale;
    let stride = s.phys_w();
    let pw = s.phys_w();
    let ph = s.phys_h();
    let frame_bytes = (pw * ph * 4) as usize;

    // 打字 / 光标闪烁只脏输入框那一行：直接复用静态层缓存，只重画输入行。
    let raw = ps.rcPaint;
    let dirty = RECT {
        left: (raw.left as f32 / scale).floor() as i32,
        top: (raw.top as f32 / scale).floor() as i32,
        right: (raw.right as f32 / scale).ceil() as i32,
        bottom: (raw.bottom as f32 / scale).ceil() as i32,
    };
    let row_top = TITLE_H + HEADER_H;
    let only_input = s.cache_valid
        && s.input_visible
        && dirty.top >= row_top
        && dirty.bottom <= row_top + INPUT_H
        && dirty.left >= 0
        && dirty.right <= WIN_W;
    if only_input {
        std::ptr::copy_nonoverlapping(s.cache_bits as *const u8, bits as *mut u8, frame_bytes);
        draw_input_row(hwnd, mem, bits as *mut u32, s);
        // GDI 文字会把 alpha 写成 0，分层窗口下必须补回不透明
        force_opaque(
            bits as *mut u32,
            row_top,
            row_top + INPUT_H,
            scale,
            stride,
            ph,
        );
        push_layered(hwnd, mem, pw, ph);
        let _ = EndPaint(hwnd, &ps);
        return;
    }

    let full = RECT {
        left: 0,
        top: 0,
        right: WIN_W,
        bottom: WIN_H,
    };
    let bg = CreateSolidBrush(rgb(C_WHITE.0, C_WHITE.1, C_WHITE.2));
    FillRect(mem, &full, bg);
    let _ = DeleteObject(bg);

    // 标题栏
    let title_rc = RECT {
        left: 0,
        top: 0,
        right: WIN_W,
        bottom: TITLE_H,
    };
    gdi::draw_text(
        mem,
        "待办事项",
        title_rc,
        rgb(C_MUTED.0, C_MUTED.1, C_MUTED.2),
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        s.font_header,
    );
    let close_rc = RECT {
        left: 0,
        top: 0,
        right: 45,
        bottom: TITLE_H,
    };
    gdi::draw_text(
        mem,
        "×",
        close_rc,
        rgb(C_MUTED.0, C_MUTED.1, C_MUTED.2),
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        s.font_btn,
    );

    // header
    let hdr_y = TITLE_H;
    let hdr_title = RECT {
        left: 20,
        top: hdr_y,
        right: 200,
        bottom: hdr_y + HEADER_H,
    };
    gdi::draw_text(
        mem,
        "我的待办",
        hdr_title,
        rgb(C_TEXT.0, C_TEXT.1, C_TEXT.2),
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        s.font_title,
    );
    let add_rc = RECT {
        left: WIN_W - 20 - 36,
        top: hdr_y + 10,
        right: WIN_W - 20,
        bottom: hdr_y + 10 + 36,
    };
    // 直接贴 ➕ emoji 彩色位图
    let pad = 6;
    let img_rc = RECT {
        left: add_rc.left + pad,
        top: add_rc.top + pad,
        right: add_rc.right - pad,
        bottom: add_rc.bottom - pad,
    };
    gdi::blit_bgra(
        mem,
        img_rc,
        crate::emoji::PLUS_EMOJI,
        crate::emoji::PLUS_EMOJI_W,
        crate::emoji::PLUS_EMOJI_H,
    );

    // 输入框（含输入法组合串，属于随打字变化的内容，单独绘制）
    if s.input_visible {
        draw_input_row(hwnd, mem, bits as *mut u32, s);
    }

    // 任务列表（裁剪到列表区，支持滚轮滚动）
    let top = list_top(s);
    let tasks = lock_store(s).all();
    let maxs = scroll_max(tasks.len(), top);
    if s.scroll_y > maxs {
        s.scroll_y = maxs;
    }
    let saved = SaveDC(mem);
    IntersectClipRect(mem, 0, top, WIN_W, WIN_H);
    let clip = RECT {
        left: 0,
        top,
        right: WIN_W,
        bottom: WIN_H,
    };
    let mut y = top - s.scroll_y;
    for task in &tasks {
        draw_card(mem, bits as *mut u32, clip, s, task, y);
        y += CARD_H + CARD_GAP;
    }

    // 滚动条：内容超出可视区时显示
    if let Some(m) = sb_metrics_for(s, tasks.len()) {
        gdi::round_rect_aa(
            bits as *mut u32,
            stride,
            clip,
            m.track,
            3.0,
            rgb(236, 237, 241),
            rgb(236, 237, 241),
            0.0,
            scale,
        );
        let th = m.thumb(s.scroll_y);
        gdi::round_rect_aa(
            bits as *mut u32,
            stride,
            clip,
            th,
            3.0,
            rgb(172, 165, 210),
            rgb(172, 165, 210),
            0.0,
            scale,
        );
    }
    let _ = RestoreDC(mem, saved);

    // 窗口外轮廓：1px 灰色细线，避免纯白背景下看不清窗口边界
    gdi::stroke_round_rect_aa(
        bits as *mut u32,
        stride,
        full,
        full,
        CORNER_R as f32,
        1.6,
        rgb(194, 199, 205),
        scale,
    );

    gdi::round_corner_alpha(
        bits as *mut u32,
        pw,
        ph,
        (CORNER_R as f32 * scale).round() as i32,
    );

    // 缓存整帧成品；快速路径会在这块缓存上重绘输入行
    std::ptr::copy_nonoverlapping(bits as *const u8, s.cache_bits as *mut u8, frame_bytes);
    s.cache_valid = true;

    push_layered(hwnd, mem, pw, ph);

    let _ = EndPaint(hwnd, &ps);
}

/// 把整帧 alpha 强制为不透明（只处理指定逻辑行区间，内部换算为物理像素）。
/// GDI 绘制文字时会把像素 alpha 写成 0，分层窗口下会变成透明，必须补回。
unsafe fn force_opaque(px: *mut u32, y0: i32, y1: i32, scale: f32, stride: i32, phys_h: i32) {
    let py0 = ((y0 as f32) * scale).floor().max(0.0) as i32;
    let py1 = ((y1 as f32) * scale).ceil() as i32;
    for y in py0..py1.min(phys_h) {
        for x in 0..stride {
            *px.add((y * stride + x) as usize) |= 0xFF00_0000;
        }
    }
}

/// 用 UpdateLayeredWindow 把离屏位图推送到分层窗口（w / h 为物理像素尺寸）。
unsafe fn push_layered(hwnd: HWND, mem: HDC, w: i32, h: i32) {
    let mut rc = RECT::default();
    let _ = GetWindowRect(hwnd, &mut rc);
    let pt_dst = POINT {
        x: rc.left,
        y: rc.top,
    };
    let pt_src = POINT { x: 0, y: 0 };
    let sz = SIZE { cx: w, cy: h };
    let blend = BLENDFUNCTION {
        BlendOp: 0,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: 1,
    };
    let _ = UpdateLayeredWindow(
        hwnd,
        None,
        Some(&pt_dst),
        Some(&sz),
        mem,
        Some(&pt_src),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    );
}

/// 绘制输入行：输入框、日期胶囊、重要性按钮、文本（含输入法组合串）与插入光标。
unsafe fn draw_input_row(hwnd: HWND, hdc: HDC, px: *mut u32, s: &mut TaskWinState) {
    update_input_scroll(s);
    let full = RECT {
        left: 0,
        top: 0,
        right: WIN_W,
        bottom: WIN_H,
    };
    let stride = s.phys_w();
    let scale = s.scale;
    let in_y = TITLE_H + HEADER_H;
    let in_rc = RECT {
        left: 20,
        top: in_y + 5,
        right: WIN_W - 20,
        bottom: in_y + INPUT_H - 5,
    };
    gdi::round_rect_aa(
        px,
        stride,
        full,
        in_rc,
        10.0,
        rgb(C_CARD.0, C_CARD.1, C_CARD.2),
        rgb(C_PURPLE.0, C_PURPLE.1, C_PURPLE.2),
        1.0,
        scale,
    );

    let chip = chip_rect(s);
    let prio = prio_chip_rect(s);
    let txt_rc = input_text_rect(s);
    let scroll = s.input_scroll_x;
    let empty = s.input_buffer.is_empty() && s.comp_str.is_empty();

    // 选区高亮（铺在文字下方）：查前缀宽度缓存并减去水平滚动偏移
    if let Some((a, b)) = sel_range(s) {
        let wa = width_at(s, a);
        let wb = width_at(s, b);
        let x0 = (txt_rc.left + wa - scroll).clamp(txt_rc.left, txt_rc.right);
        let x1 = (txt_rc.left + wb - scroll).clamp(txt_rc.left, txt_rc.right);
        let hl = RECT {
            left: x0.min(x1),
            top: in_y + 8,
            right: x0.max(x1),
            bottom: in_y + INPUT_H - 8,
        };
        let brush = CreateSolidBrush(rgb(214, 209, 245));
        FillRect(hdc, &hl, brush);
        let _ = DeleteObject(brush);
    }

    if empty {
        gdi::draw_text(
            hdc,
            "输入新任务...",
            txt_rc,
            rgb(150, 150, 150),
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            s.font_item,
        );
    } else {
        // 文本可能比输入框宽：按滚动偏移整体左移，并裁剪到文本区
        let (_, line_h) = text_extent(hdc, s.font_item, "");
        let y = txt_rc.top + (txt_rc.bottom - txt_rc.top - line_h) / 2;
        let base_x = txt_rc.left - scroll;
        let saved = SaveDC(hdc);
        IntersectClipRect(hdc, txt_rc.left, txt_rc.top, txt_rc.right, txt_rc.bottom);
        if s.composing && !s.comp_str.is_empty() {
            // 组字中：前缀 + 组合串（紫色 + 下划线）+ 后缀，让拼音立刻显示在输入框内
            let prefix: String = s.input_buffer.chars().take(s.input_caret).collect();
            let suffix: String = s.input_buffer.chars().skip(s.input_caret).collect();
            let comp_x = base_x + width_at(s, s.input_caret);
            if !prefix.is_empty() {
                gdi::text_out(
                    hdc,
                    &prefix,
                    base_x,
                    y,
                    rgb(C_TEXT.0, C_TEXT.1, C_TEXT.2),
                    s.font_item,
                );
            }
            let comp_w = text_w(hdc, s.font_item, &s.comp_str);
            gdi::text_out(
                hdc,
                &s.comp_str,
                comp_x,
                y,
                rgb(C_PURPLE.0, C_PURPLE.1, C_PURPLE.2),
                s.font_item,
            );
            let brush = CreateSolidBrush(rgb(C_PURPLE.0, C_PURPLE.1, C_PURPLE.2));
            let ul = RECT {
                left: comp_x,
                top: y + line_h - 2,
                right: comp_x + comp_w,
                bottom: y + line_h - 1,
            };
            FillRect(hdc, &ul, brush);
            let _ = DeleteObject(brush);
            if !suffix.is_empty() {
                gdi::text_out(
                    hdc,
                    &suffix,
                    comp_x + comp_w,
                    y,
                    rgb(C_TEXT.0, C_TEXT.1, C_TEXT.2),
                    s.font_item,
                );
            }
        } else {
            gdi::text_out(
                hdc,
                &s.input_buffer,
                base_x,
                y,
                rgb(C_TEXT.0, C_TEXT.1, C_TEXT.2),
                s.font_item,
            );
        }
        let _ = RestoreDC(hdc, saved);
    }

    // 日期胶囊：未选日期时显示「选择日期」，已选时显示 26-11-08
    let (chip_border, chip_text_color) = if s.input_date.is_some() {
        (
            rgb(C_PURPLE.0, C_PURPLE.1, C_PURPLE.2),
            rgb(C_PURPLE.0, C_PURPLE.1, C_PURPLE.2),
        )
    } else {
        (rgb(C_BORDER.0, C_BORDER.1, C_BORDER.2), rgb(150, 150, 150))
    };
    gdi::round_rect_aa(
        px,
        stride,
        full,
        chip,
        9.0,
        rgb(C_WHITE.0, C_WHITE.1, C_WHITE.2),
        chip_border,
        1.0,
        scale,
    );
    let label = match &s.input_date {
        Some(d) => short_date(d),
        None => "选择日期".to_string(),
    };
    gdi::draw_text(
        hdc,
        &label,
        chip,
        chip_text_color,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        s.font_date,
    );

    // 重要性按钮：0 默认（灰）、1 重要（黄）、2 非常重要（红），点击循环切换
    let (prio_border, prio_text) = match s.input_priority {
        1 => (C_PRIO_1, C_PRIO_1),
        2 => (C_PRIO_2, C_PRIO_2),
        _ => (C_BORDER, (150, 150, 150)),
    };
    gdi::round_rect_aa(
        px,
        stride,
        full,
        prio,
        9.0,
        rgb(C_WHITE.0, C_WHITE.1, C_WHITE.2),
        rgb(prio_border.0, prio_border.1, prio_border.2),
        1.0,
        scale,
    );
    let bang = RECT {
        left: prio.left,
        top: prio.top + 3,
        right: prio.right,
        bottom: prio.bottom - 3,
    };
    gdi::draw_bang_aa(
        px,
        stride,
        full,
        bang,
        rgb(prio_text.0, prio_text.1, prio_text.2),
        scale,
    );

    // 自绘插入光标（组字时停在组合串末尾）；滚动偏移保证它始终在文本区内
    if s.caret_on && caret_active(hwnd, s) {
        let mut x = txt_rc.left + width_at(s, s.input_caret) - scroll;
        if s.composing {
            x += text_w(hdc, s.font_item, &s.comp_str);
        }
        x = x.clamp(txt_rc.left, txt_rc.right - 1);
        let (_, line_h) = text_extent(hdc, s.font_item, "");
        let caret_rc = RECT {
            left: x,
            top: in_y + (INPUT_H - line_h) / 2,
            right: x + 1,
            bottom: in_y + (INPUT_H - line_h) / 2 + line_h,
        };
        let brush = CreateSolidBrush(rgb(C_TEXT.0, C_TEXT.1, C_TEXT.2));
        FillRect(hdc, &caret_rc, brush);
        let _ = DeleteObject(brush);
    }
}

unsafe fn draw_card(
    hdc: HDC,
    px: *mut u32,
    clip: RECT,
    s: &TaskWinState,
    task: &crate::store::Task,
    y: i32,
) {
    let bg = if task.completed { C_CARD_DONE } else { C_CARD };
    let stride = s.phys_w();
    let scale = s.scale;
    // 正在编辑的任务用紫色描边标记
    let editing = s.editing_id.as_deref() == Some(task.id.as_str());
    let border = if editing { C_PURPLE } else { C_BORDER };
    let card = RECT {
        left: MARGIN_X,
        top: y,
        right: WIN_W - MARGIN_X,
        bottom: y + CARD_H,
    };
    gdi::round_rect_aa(
        px,
        stride,
        clip,
        card,
        12.0,
        rgb(bg.0, bg.1, bg.2),
        rgb(border.0, border.1, border.2),
        if editing { 1.5 } else { 1.0 },
        scale,
    );

    let cx = MARGIN_X + 15 + 11;
    let cy = y + CARD_H / 2;
    let chk = RECT {
        left: cx - 9,
        top: cy - 9,
        right: cx + 9,
        bottom: cy + 9,
    };
    if task.completed {
        gdi::fill_ellipse_aa(
            px,
            stride,
            clip,
            chk,
            rgb(C_PURPLE.0, C_PURPLE.1, C_PURPLE.2),
            scale,
        );
    } else {
        gdi::stroke_ellipse_aa(
            px,
            stride,
            clip,
            chk,
            2.0,
            rgb(C_CHK_BORDER.0, C_CHK_BORDER.1, C_CHK_BORDER.2),
            scale,
        );
    }

    let text_color = if task.completed { C_MUTED } else { C_TEXT };
    let font = if task.completed {
        s.font_item_done
    } else {
        s.font_item
    };
    let date_txt = task.display_date();
    let level = task.level();
    // 日期用 TextOut 精确右对齐（不做矩形裁剪，杜绝字形被切掉）
    let date_right = WIN_W - MARGIN_X - 24 - 12 - 6;
    let (date_w, date_h) = match &date_txt {
        Some(d) => {
            let mut sz = SIZE::default();
            let old = SelectObject(hdc, s.font_date);
            let wide: Vec<u16> = d.encode_utf16().collect();
            let _ = GetTextExtentPoint32W(hdc, &wide, &mut sz);
            SelectObject(hdc, old);
            (
                if sz.cx > 0 { sz.cx } else { 56 },
                if sz.cy > 0 { sz.cy } else { 18 },
            )
        }
        None => (0, 0),
    };
    // 右侧从右往左依次排：日期 → 重要性感叹号 → 标题
    let mut right_edge = date_right;
    if date_txt.is_some() {
        right_edge = date_right - date_w - 6;
    }
    let badge = if level > 0 {
        let cy = y + CARD_H / 2;
        let rc = RECT {
            left: right_edge - 18,
            top: cy - 9,
            right: right_edge,
            bottom: cy + 9,
        };
        right_edge = rc.left - 6;
        Some(rc)
    } else {
        None
    };
    let title_right = if date_txt.is_some() || level > 0 {
        right_edge
    } else {
        WIN_W - MARGIN_X - 50
    };
    let txt = RECT {
        left: MARGIN_X + 15 + 34,
        top: y,
        right: title_right,
        bottom: y + CARD_H,
    };
    gdi::draw_text(
        hdc,
        &task.title,
        txt,
        rgb(text_color.0, text_color.1, text_color.2),
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        font,
    );

    // 重要性感叹号：1 黄色、2 红色
    if let Some(rc) = badge {
        let (bg, fg) = if level == 1 {
            (C_PRIO_1_BG, C_PRIO_1)
        } else {
            (C_PRIO_2_BG, C_PRIO_2)
        };
        gdi::fill_ellipse_aa(px, stride, clip, rc, rgb(bg.0, bg.1, bg.2), scale);
        gdi::draw_bang_aa(px, stride, clip, rc, rgb(fg.0, fg.1, fg.2), scale);
    }

    // 设定了日期的任务，在标题右侧显示 26-11-08
    if let Some(d) = date_txt {
        let date_color = if task.completed { C_DEL } else { C_MUTED };
        gdi::text_out(
            hdc,
            &d,
            date_right - date_w,
            y + (CARD_H - date_h) / 2,
            rgb(date_color.0, date_color.1, date_color.2),
            s.font_date,
        );
    }

    let del = RECT {
        left: WIN_W - MARGIN_X - 24 - 12,
        top: y,
        right: WIN_W - MARGIN_X,
        bottom: y + CARD_H,
    };
    gdi::draw_text(
        hdc,
        "×",
        del,
        rgb(C_DEL.0, C_DEL.1, C_DEL.2),
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        s.font_btn,
    );
}

fn point_from_lparam(lp: LPARAM) -> POINT {
    let v = lp.0;
    POINT {
        x: (v & 0xFFFF) as i16 as i32,
        y: ((v >> 16) & 0xFFFF) as i16 as i32,
    }
}

/// 月份翻页。
fn shift_month(cal: &mut CalState, delta: i32) {
    let mut m = cal.view_month as i32 + delta;
    let mut y = cal.view_year;
    if m < 1 {
        m = 12;
        y -= 1;
    } else if m > 12 {
        m = 1;
        y += 1;
    }
    cal.view_month = m as u32;
    cal.view_year = y;
    cal.hover = CAL_HIT_NONE;
}

unsafe extern "system" fn cal_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if cal_ptr().is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let cal = &mut *cal_ptr();
    match msg {
        WM_PAINT => {
            cal_paint(hwnd);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = (wparam.0 & 0xFFFF) as u32;
            if dpi != 0 {
                cal.scale = dpi as f32 / 96.0;
            }
            let suggested = lparam.0 as *const RECT;
            if !suggested.is_null() {
                let rc = *suggested;
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    rc.left,
                    rc.top,
                    rc.right - rc.left,
                    rc.bottom - rc.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let p = to_logical(point_from_lparam(lparam), cal.scale);
            let hit = cal_hit(cal, p);
            if hit != cal.hover {
                cal.hover = hit;
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                let _ = ScreenToClient(hwnd, &mut p);
                let p = to_logical(p, cal.scale);
                let icon = if cal_hit(cal, p) != CAL_HIT_NONE {
                    IDC_HAND
                } else {
                    IDC_ARROW
                };
                SetCursor(LoadCursorW(None, icon).unwrap_or_default());
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN => {
            let p = to_logical(point_from_lparam(lparam), cal.scale);
            let hit = cal_hit(cal, p);
            match hit {
                CAL_HIT_PREV => {
                    shift_month(cal, -1);
                    let _ = InvalidateRect(hwnd, None, false);
                }
                CAL_HIT_NEXT => {
                    shift_month(cal, 1);
                    let _ = InvalidateRect(hwnd, None, false);
                }
                CAL_HIT_TODAY => apply_date(Some(today())),
                CAL_HIT_CLEAR => apply_date(None),
                idx if idx >= 0 => {
                    if let Some(day) = cal_day_at(cal, idx) {
                        let iso = format!("{:04}-{:02}-{:02}", cal.view_year, cal.view_month, day);
                        apply_date(Some(iso));
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                let main = st().hwnd;
                hide_calendar();
                let _ = SetForegroundWindow(main);
                let _ = SetFocus(main);
            }
            LRESULT(0)
        }
        // 点到别处（任务窗口或其他程序）时收起弹层
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                hide_calendar();
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn cal_paint(hwnd: HWND) {
    if cal_ptr().is_null() {
        return;
    }
    let cal = &mut *cal_ptr();
    let mut ps = PAINTSTRUCT::default();
    let _ = BeginPaint(hwnd, &mut ps);

    let scale = cal.scale;
    let cw = phys_px(CAL_W, scale);
    let ch = phys_px(CAL_H, scale);
    let screen = GetDC(None);
    let Some((bmp, bits)) = gdi::make_dib_pair(screen, cw, ch) else {
        ReleaseDC(None, screen);
        let _ = EndPaint(hwnd, &ps);
        return;
    };
    let mem = CreateCompatibleDC(screen);
    let old_bmp = SelectObject(mem, bmp);
    // 逻辑坐标 → 物理像素映射
    let _ = SetMapMode(mem, MM_ANISOTROPIC);
    let _ = SetWindowExtEx(mem, CAL_W, CAL_H, None);
    let _ = SetViewportExtEx(mem, cw, ch, None);
    let _ = SetViewportOrgEx(mem, 0, 0, None);

    let full = RECT {
        left: 0,
        top: 0,
        right: CAL_W,
        bottom: CAL_H,
    };
    let bg = CreateSolidBrush(rgb(C_WHITE.0, C_WHITE.1, C_WHITE.2));
    FillRect(mem, &full, bg);
    let _ = DeleteObject(bg);
    gdi::round_rect_aa(
        bits as *mut u32,
        cw,
        full,
        full,
        12.0,
        rgb(C_WHITE.0, C_WHITE.1, C_WHITE.2),
        rgb(C_BORDER.0, C_BORDER.1, C_BORDER.2),
        1.0,
        scale,
    );

    let purple = rgb(C_PURPLE.0, C_PURPLE.1, C_PURPLE.2);
    let muted = rgb(C_MUTED.0, C_MUTED.1, C_MUTED.2);
    let text = rgb(C_TEXT.0, C_TEXT.1, C_TEXT.2);

    // 月份导航（矢量抗锯齿箭头，避免字形锯齿）
    let prev = cal_prev_rect();
    let next = cal_next_rect();
    gdi::draw_chevron_aa(
        bits as *mut u32,
        cw,
        full,
        prev,
        true,
        2.4,
        if cal.hover == CAL_HIT_PREV {
            purple
        } else {
            muted
        },
        scale,
    );
    gdi::draw_chevron_aa(
        bits as *mut u32,
        cw,
        full,
        next,
        false,
        2.4,
        if cal.hover == CAL_HIT_NEXT {
            purple
        } else {
            muted
        },
        scale,
    );
    let title = format!("{}年{}月", cal.view_year, cal.view_month);
    let trc = RECT {
        left: CAL_PAD + 30,
        top: CAL_HDR_Y,
        right: CAL_W - CAL_PAD - 30,
        bottom: CAL_HDR_Y + CAL_HDR_H,
    };
    gdi::draw_text(
        mem,
        &title,
        trc,
        text,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        cal.font_hdr,
    );

    // 星期行
    let names = ["日", "一", "二", "三", "四", "五", "六"];
    for (i, n) in names.iter().enumerate() {
        let rc = RECT {
            left: CAL_PAD + i as i32 * CAL_CELL,
            top: CAL_GRID_Y - CAL_WEEK_H,
            right: CAL_PAD + (i as i32 + 1) * CAL_CELL,
            bottom: CAL_GRID_Y,
        };
        let c = if i == 0 || i == 6 {
            rgb(C_WEEKEND.0, C_WEEKEND.1, C_WEEKEND.2)
        } else {
            muted
        };
        gdi::draw_text(
            mem,
            n,
            rc,
            c,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            cal.font_week,
        );
    }

    // 日期网格
    let today_d = Local::now().date_naive();
    let sel = st()
        .input_date
        .as_deref()
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
    for idx in 0..CAL_ROWS * 7 {
        let day = match cal_day_at(cal, idx) {
            Some(d) => d,
            None => continue,
        };
        let rc = cal_day_rect(idx);
        let inner = RECT {
            left: rc.left + 3,
            top: rc.top + 3,
            right: rc.right - 3,
            bottom: rc.bottom - 3,
        };
        if cal.hover == idx {
            gdi::round_rect_aa(
                bits as *mut u32,
                cw,
                full,
                inner,
                8.0,
                rgb(C_HOVER.0, C_HOVER.1, C_HOVER.2),
                rgb(C_HOVER.0, C_HOVER.1, C_HOVER.2),
                0.0,
                scale,
            );
        }
        let is_sel = sel.is_some_and(|d| {
            d.year() == cal.view_year && d.month() == cal.view_month && d.day() == day
        });
        let is_today = today_d.year() == cal.view_year
            && today_d.month() == cal.view_month
            && today_d.day() == day;
        if is_sel {
            gdi::fill_ellipse_aa(bits as *mut u32, cw, full, inner, purple, scale);
            gdi::draw_text(
                mem,
                &day.to_string(),
                rc,
                rgb(C_WHITE.0, C_WHITE.1, C_WHITE.2),
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                cal.font_day,
            );
        } else {
            let c = if is_today {
                purple
            } else if idx % 7 == 0 || idx % 7 == 6 {
                rgb(C_WEEKEND.0, C_WEEKEND.1, C_WEEKEND.2)
            } else {
                text
            };
            gdi::draw_text(
                mem,
                &day.to_string(),
                rc,
                c,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                cal.font_day,
            );
        }
    }

    // 底部：「今天」/「不设日期」
    for (i, label) in ["今天", "不设日期"].iter().enumerate() {
        let rc = cal_footer_rect(i as i32);
        let hovered = cal.hover == CAL_HIT_TODAY + i as i32;
        gdi::round_rect_aa(
            bits as *mut u32,
            cw,
            full,
            rc,
            8.0,
            rgb(C_CARD.0, C_CARD.1, C_CARD.2),
            if hovered {
                purple
            } else {
                rgb(C_BORDER.0, C_BORDER.1, C_BORDER.2)
            },
            1.0,
            scale,
        );
        gdi::draw_text(
            mem,
            label,
            rc,
            if hovered { purple } else { muted },
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            cal.font_week,
        );
    }

    gdi::round_corner_alpha(bits as *mut u32, cw, ch, (12.0 * scale).round() as i32);

    let mut rc = RECT::default();
    let _ = GetWindowRect(hwnd, &mut rc);
    let pt_dst = POINT {
        x: rc.left,
        y: rc.top,
    };
    let pt_src = POINT { x: 0, y: 0 };
    let sz = SIZE { cx: cw, cy: ch };
    let blend = BLENDFUNCTION {
        BlendOp: 0,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: 1,
    };
    let _ = UpdateLayeredWindow(
        hwnd,
        None,
        Some(&pt_dst),
        Some(&sz),
        mem,
        Some(&pt_src),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    );

    SelectObject(mem, old_bmp);
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(mem);
    ReleaseDC(None, screen);
    let _ = EndPaint(hwnd, &ps);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buf_editing_handles_chinese_and_ascii_by_char_index() {
        let mut buf = String::new();
        buf_insert(&mut buf, 0, '你');
        buf_insert(&mut buf, 1, 'a');
        buf_insert(&mut buf, 2, '好');
        assert_eq!(buf, "你a好");
        assert_eq!(buf_char_count(&buf), 3);
        assert_eq!(buf_byte_index(&buf, 2), 4);

        buf_remove_before(&mut buf, 2);
        assert_eq!(buf, "你好");
        buf_remove_at(&mut buf, 0);
        assert_eq!(buf, "好");
        buf_remove_before(&mut buf, 0);
        buf_remove_at(&mut buf, 5);
        assert_eq!(buf, "好");
    }

    #[test]
    fn word_boundaries_and_word_selection() {
        let buf = "周五前把 Q3 财报 确认";
        // 字符下标：周0 五1 前2 把3 空格4 Q5 3=6 空格7 财8 报9 空格10 确11 认12
        // Ctrl+Backspace：删除「确认」
        assert_eq!(word_boundary_before(buf, buf_char_count(buf)), 11);
        // 跳过空格后删除「财报」
        assert_eq!(word_boundary_before(buf, 11), 8);

        let chars: Vec<char> = buf.chars().collect();
        let q3_pos = chars.iter().position(|&c| c == 'Q').unwrap();
        assert_eq!(word_range_at(buf, q3_pos), (5, 7));
        let cai_pos = chars.iter().position(|&c| c == '财').unwrap();
        assert_eq!(word_range_at(buf, cai_pos), (8, 10));
        // 空格等非单词字符：只选中自身
        assert_eq!(word_range_at(buf, 4), (4, 5));
        assert_eq!(word_range_at(buf, buf_char_count(buf)), (13, 13));
        assert_eq!(word_range_at("", 0), (0, 0));
    }

    #[test]
    fn input_scroll_keeps_caret_visible_for_long_text() {
        let visible = 190;
        let total = 80 * 15; // 80 个 15px 汉字 = 1200px
                             // 光标移到末尾：滚到最后，光标落在右边界内 2px
        let scroll = compute_input_scroll(total, total, visible, 0);
        assert_eq!(scroll, total - visible + 2);
        assert!((0..=visible - 2).contains(&(total - scroll)));

        // 光标回到开头：滚动归零
        let scroll = compute_input_scroll(0, total, visible, scroll);
        assert_eq!(scroll, 0);

        // 光标移到中间（第 40 个字开头，600px）：必须进入可见区
        let scroll = compute_input_scroll(600, total, visible, 0);
        assert!((0..=visible - 2).contains(&(600 - scroll)));
        assert!(scroll <= (total - visible + 2).max(0));

        // 文本不长于可见区：永远不滚动
        assert_eq!(compute_input_scroll(90, 90, visible, 0), 0);
        assert_eq!(compute_input_scroll(90, 90, visible, 50), 0);
    }

    #[test]
    fn caret_lookup_uses_cached_prefix_widths() {
        let widths: Vec<i32> = (0..=80).map(|i| i * 10).collect();
        assert_eq!(caret_from_widths(&widths, -5), 0);
        assert_eq!(caret_from_widths(&widths, 0), 0);
        // 落在相邻字符正中间：归左边界
        assert_eq!(caret_from_widths(&widths, 5), 0);
        // 越过中点：归右边界
        assert_eq!(caret_from_widths(&widths, 6), 1);
        assert_eq!(caret_from_widths(&widths, 795), 79);
        assert_eq!(caret_from_widths(&widths, 800), 80);
        assert_eq!(caret_from_widths(&widths, 5000), 80);
        assert_eq!(caret_from_widths(&[0], 10), 0);
    }

    #[test]
    fn calendar_helpers() {
        assert_eq!(cal_first_weekday(2026, 12), 2); // 2026-12-01 是周二
        assert_eq!(cal_days_in_month(2024, 2), 29); // 闰年
        assert_eq!(cal_days_in_month(2025, 2), 28);
        assert_eq!(cal_days_in_month(2026, 12), 31);
        assert_eq!(cal_day_at_index(2026, 12, 0), None);
        assert_eq!(cal_day_at_index(2026, 12, 1), None);
        assert_eq!(cal_day_at_index(2026, 12, 2), Some(1));
        assert_eq!(cal_day_at_index(2026, 12, 32), Some(31));
        assert_eq!(cal_day_at_index(2026, 12, 33), None);
    }

    #[test]
    fn dpi_helpers_convert_logical_and_physical_pixels() {
        assert_eq!(phys_px(380, 1.0), 380);
        assert_eq!(phys_px(380, 1.5), 570);
        assert_eq!(phys_px(550, 1.25), 688);
        assert_eq!(phys_px(CAL_W, 2.0), CAL_W * 2);
        let p = to_logical(POINT { x: 570, y: 825 }, 1.5);
        assert_eq!((p.x, p.y), (380, 550));
        let p = to_logical(POINT { x: 100, y: 100 }, 1.0);
        assert_eq!((p.x, p.y), (100, 100));
    }
}
