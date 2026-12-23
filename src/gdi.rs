//! GDI 绘制辅助函数（字体、颜色、圆角矩形、逐像素悬浮球、托盘图标）。
//! 针对 windows crate 0.58 的实际 API 签名。

use windows::core::w;
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, UpdateLayeredWindow, HICON, ICONINFO, ULW_ALPHA,
};

#[inline]
pub fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(((b as u32) << 16) | ((g as u32) << 8) | (r as u32))
}

pub unsafe fn make_font(height: i32, bold: bool, strike: bool) -> HFONT {
    CreateFontW(
        height,
        0,
        0,
        0,
        if bold { 700 } else { 400 },
        0,
        0,
        if strike { 1 } else { 0 },
        1, // DEFAULT_CHARSET
        0,
        0, // OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS
        5, // CLEARTYPE_QUALITY
        0, // DEFAULT_PITCH | FF_DONTCARE
        w!("Microsoft YaHei"),
    )
}

pub unsafe fn draw_text(
    hdc: HDC,
    text: &str,
    rect: RECT,
    color: COLORREF,
    flags: DRAW_TEXT_FORMAT,
    font: HFONT,
) {
    let old = SelectObject(hdc, font);
    SetTextColor(hdc, color);
    SetBkMode(hdc, TRANSPARENT);
    // 不追加结尾 0：windows crate 会把切片长度作为 cchText，
    // 多加一个 NUL 会被 DrawText 当成一个额外字符参与排版，导致文字整体偏左
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let mut r = rect;
    DrawTextW(hdc, &mut wide, &mut r, flags);
    SelectObject(hdc, old);
}

/// 逻辑坐标矩形 → 物理像素扫描范围（外扩取整，保证抗锯齿边缘完整）。
#[inline]
fn scaled_bounds(rect: RECT, clip: RECT, scale: f32) -> (i32, i32, i32, i32) {
    let l = rect.left.max(clip.left).max(0) as f32 * scale;
    let t = rect.top.max(clip.top).max(0) as f32 * scale;
    let r = rect.right.min(clip.right) as f32 * scale;
    let b = rect.bottom.min(clip.bottom) as f32 * scale;
    (
        l.floor() as i32,
        t.floor() as i32,
        r.ceil() as i32,
        b.ceil() as i32,
    )
}

/// 逻辑坐标矩形 → 物理像素矩形（四舍五入，适合合成子图形）。
#[inline]
fn scale_rect(rect: RECT, scale: f32) -> RECT {
    RECT {
        left: (rect.left as f32 * scale).round() as i32,
        top: (rect.top as f32 * scale).round() as i32,
        right: (rect.right as f32 * scale).round() as i32,
        bottom: (rect.bottom as f32 * scale).round() as i32,
    }
}

/// 抗锯齿圆角矩形描边（只画轮廓，不填充内部）。只扫描边缘附近像素，开销很小。
/// rect / radius / width 为逻辑坐标，scale 为 DPI 缩放比例。
#[allow(clippy::too_many_arguments)]
pub unsafe fn stroke_round_rect_aa(
    px: *mut u32,
    stride: i32,
    clip: RECT,
    rect: RECT,
    radius: f32,
    width: f32,
    color: COLORREF,
    scale: f32,
) {
    let (x0, y0, x1, y1) = scaled_bounds(rect, clip, scale);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let rl = rect.left as f32 * scale;
    let rt = rect.top as f32 * scale;
    let rr = rect.right as f32 * scale;
    let rb = rect.bottom as f32 * scale;
    let radius = radius * scale;
    let half = width * scale * 0.5;
    let cx = (rl + rr) * 0.5;
    let cy = (rt + rb) * 0.5;
    let hw = ((rr - rl) * 0.5 - radius).max(0.0);
    let hh = ((rb - rt) * 0.5 - radius).max(0.0);
    let (r, g, b) = unpack(color);

    let plot = |x: i32, y: i32| {
        let sd = sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, cx, cy, hw, hh, radius);
        let cov = (half + 0.5 - sd.abs()).clamp(0.0, 1.0);
        if cov > 0.0 {
            blend_px(px, (y * stride + x) as usize, r, g, b, cov);
        }
    };

    // 上下按圆角半径扫描整行，中间行只扫左右两条窄带，避免遍历整窗
    let pl = rl.floor() as i32;
    let pt = rt.floor() as i32;
    let pr = rr.ceil() as i32;
    let pb = rb.ceil() as i32;
    let band = (half + 1.0).ceil() as i32;
    let arc = radius.ceil() as i32 + band;
    let top_end = (pt + arc).clamp(y0, y1);
    let bot_start = (pb - arc).clamp(top_end, y1);
    let left_end = (pl + band).clamp(x0, x1);
    let right_start = (pr - band).clamp(left_end, x1);

    for y in y0..top_end {
        for x in x0..x1 {
            plot(x, y);
        }
    }
    for y in bot_start..y1 {
        for x in x0..x1 {
            plot(x, y);
        }
    }
    for y in top_end..bot_start {
        for x in x0..left_end {
            plot(x, y);
        }
        for x in right_start..x1 {
            plot(x, y);
        }
    }
}

/// 在矩形内居中绘制矢量感叹号（抗锯齿），用于重要性标记。
/// 不依赖字体字形，避免字形前伸距导致的视觉偏移。
pub unsafe fn draw_bang_aa(
    px: *mut u32,
    stride: i32,
    clip: RECT,
    rect: RECT,
    color: COLORREF,
    scale: f32,
) {
    let rect = scale_rect(rect, scale);
    let unit = (rect.bottom - rect.top) as f32 / 18.0;
    // 竖条与圆点共用同一个整数中心，避免取整误差造成圆点偏左
    let cx = (rect.left + rect.right) / 2;
    let cy = (rect.top + rect.bottom) / 2;
    let half = ((2.0 * unit).round() as i32).max(1);
    let bar = RECT {
        left: cx - half,
        top: cy - (6.4 * unit).round() as i32,
        right: cx + half,
        bottom: cy + (0.6 * unit).round() as i32,
    };
    round_rect_aa(px, stride, clip, bar, half as f32, color, color, 0.0, 1.0);

    let dot_cy = cy + (4.6 * unit).round() as i32;
    let dot = RECT {
        left: cx - half,
        top: dot_cy - half,
        right: cx + half,
        bottom: dot_cy + half,
    };
    fill_ellipse_aa(px, stride, clip, dot, color, 1.0);
}

/// 在指定坐标绘制单行文本（不做矩形裁剪，适合按字节宽精确定位的短文本）。
pub unsafe fn text_out(hdc: HDC, text: &str, x: i32, y: i32, color: COLORREF, font: HFONT) {
    let old = SelectObject(hdc, font);
    SetTextColor(hdc, color);
    SetBkMode(hdc, TRANSPARENT);
    let wide: Vec<u16> = text.encode_utf16().collect();
    let _ = TextOutW(hdc, x, y, &wide);
    SelectObject(hdc, old);
}

/// 填充 + 描边的抗锯齿圆角矩形（逐像素写入 DIB，clip 为逻辑坐标裁剪区域）。
#[allow(clippy::too_many_arguments)]
pub unsafe fn round_rect_aa(
    px: *mut u32,
    stride: i32,
    clip: RECT,
    rect: RECT,
    radius: f32,
    fill: COLORREF,
    border: COLORREF,
    border_w: f32,
    scale: f32,
) {
    let (x0, y0, x1, y1) = scaled_bounds(rect, clip, scale);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let radius = radius * scale;
    let border_w = border_w * scale;
    let cx = (rect.left as f32 + rect.right as f32) * 0.5 * scale;
    let cy = (rect.top as f32 + rect.bottom as f32) * 0.5 * scale;
    let hw = ((rect.right - rect.left) as f32 * 0.5 * scale - radius).max(0.0);
    let hh = ((rect.bottom - rect.top) as f32 * 0.5 * scale - radius).max(0.0);
    let inner_r = (radius - border_w).max(0.0);
    let (br, bg, bb) = unpack(border);
    let (fr, fg, fb) = unpack(fill);
    for y in y0..y1 {
        for x in x0..x1 {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let idx = (y * stride + x) as usize;
            let cov_out = edge_cov(sdf_round_rect(fx, fy, cx, cy, hw, hh, radius), || {
                sub_cov_round_rect(x as f32, y as f32, cx, cy, hw, hh, radius)
            });
            if cov_out > 0.0 {
                blend_px(px, idx, br, bg, bb, cov_out);
            }
            let cov_in = edge_cov(sdf_round_rect(fx, fy, cx, cy, hw, hh, inner_r), || {
                sub_cov_round_rect(x as f32, y as f32, cx, cy, hw, hh, inner_r)
            });
            if cov_in > 0.0 {
                blend_px(px, idx, fr, fg, fb, cov_in);
            }
        }
    }
}

/// 抗锯齿填充椭圆。
pub unsafe fn fill_ellipse_aa(
    px: *mut u32,
    stride: i32,
    clip: RECT,
    rect: RECT,
    color: COLORREF,
    scale: f32,
) {
    let (x0, y0, x1, y1) = scaled_bounds(rect, clip, scale);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let cx = (rect.left as f32 + rect.right as f32) * 0.5 * scale;
    let cy = (rect.top as f32 + rect.bottom as f32) * 0.5 * scale;
    let rx = (rect.right - rect.left) as f32 * 0.5 * scale;
    let ry = (rect.bottom - rect.top) as f32 * 0.5 * scale;
    let (r, g, b) = unpack(color);
    for y in y0..y1 {
        for x in x0..x1 {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let cov = edge_cov(sdf_ellipse(fx, fy, cx, cy, rx, ry), || {
                sub_cov_ellipse(x as f32, y as f32, cx, cy, rx, ry)
            });
            if cov > 0.0 {
                blend_px(px, (y * stride + x) as usize, r, g, b, cov);
            }
        }
    }
}

/// 抗锯齿椭圆描边。
pub unsafe fn stroke_ellipse_aa(
    px: *mut u32,
    stride: i32,
    clip: RECT,
    rect: RECT,
    width: f32,
    color: COLORREF,
    scale: f32,
) {
    // 椭圆矩形即描边外缘：路径半径向内收一半笔宽，与 GDI 画笔的绘制范围一致
    let (x0, y0, x1, y1) = scaled_bounds(rect, clip, scale);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let half = width * scale * 0.5;
    let cx = (rect.left as f32 + rect.right as f32) * 0.5 * scale;
    let cy = (rect.top as f32 + rect.bottom as f32) * 0.5 * scale;
    let prx = ((rect.right - rect.left) as f32 * 0.5 * scale - half).max(1.0);
    let pry = ((rect.bottom - rect.top) as f32 * 0.5 * scale - half).max(1.0);
    let (r, g, b) = unpack(color);
    for y in y0..y1 {
        for x in x0..x1 {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let cov = edge_cov(sdf_ellipse(fx, fy, cx, cy, prx, pry).abs() - half, || {
                sub_cov_ring(x as f32, y as f32, cx, cy, prx, pry, half)
            });
            if cov > 0.0 {
                blend_px(px, (y * stride + x) as usize, r, g, b, cov);
            }
        }
    }
}

/// 像素中心离形状边缘超过 0.8px 时可直接判定 0/1，只有边界像素做超采样。
#[inline]
fn edge_cov(sd: f32, sample: impl FnOnce() -> f32) -> f32 {
    if sd <= -0.8 {
        1.0
    } else if sd >= 0.8 {
        0.0
    } else {
        sample()
    }
}

const AA_N: i32 = 8;

/// 8x8 超采样：圆角矩形精确包含判定。
fn sub_cov_round_rect(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let step = 1.0 / AA_N as f32;
    let mut hit = 0;
    for sy in 0..AA_N {
        let py = y + (sy as f32 + 0.5) * step;
        for sx in 0..AA_N {
            let px = x + (sx as f32 + 0.5) * step;
            let ax = ((px - cx).abs() - hw).max(0.0);
            let ay = ((py - cy).abs() - hh).max(0.0);
            if ax * ax + ay * ay <= r * r {
                hit += 1;
            }
        }
    }
    hit as f32 / (AA_N * AA_N) as f32
}

/// 8x8 超采样：椭圆包含判定。
fn sub_cov_ellipse(x: f32, y: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> f32 {
    let step = 1.0 / AA_N as f32;
    let mut hit = 0;
    for sy in 0..AA_N {
        let ny = (y + (sy as f32 + 0.5) * step - cy) / ry;
        for sx in 0..AA_N {
            let nx = (x + (sx as f32 + 0.5) * step - cx) / rx;
            if nx * nx + ny * ny <= 1.0 {
                hit += 1;
            }
        }
    }
    hit as f32 / (AA_N * AA_N) as f32
}

/// 8x8 超采样：椭圆环带判定（|到椭圆距离| <= half）。
fn sub_cov_ring(x: f32, y: f32, cx: f32, cy: f32, rx: f32, ry: f32, half: f32) -> f32 {
    let step = 1.0 / AA_N as f32;
    let mut hit = 0;
    for sy in 0..AA_N {
        let py = y + (sy as f32 + 0.5) * step;
        for sx in 0..AA_N {
            let px = x + (sx as f32 + 0.5) * step;
            if sdf_ellipse(px, py, cx, cy, rx, ry).abs() <= half {
                hit += 1;
            }
        }
    }
    hit as f32 / (AA_N * AA_N) as f32
}

#[inline]
fn unpack(c: COLORREF) -> (u32, u32, u32) {
    (c.0 & 0xFF, (c.0 >> 8) & 0xFF, (c.0 >> 16) & 0xFF)
}

#[inline]
fn sdf_round_rect(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (x - cx).abs() - hw;
    let qy = (y - cy).abs() - hh;
    let ax = qx.max(0.0);
    let ay = qy.max(0.0);
    (ax * ax + ay * ay).sqrt() + qx.max(qy).min(0.0) - r
}

#[inline]
fn sdf_ellipse(x: f32, y: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> f32 {
    let nx = (x - cx) / rx;
    let ny = (y - cy) / ry;
    ((nx * nx + ny * ny).sqrt() - 1.0) * rx.min(ry)
}

/// 以覆盖率把颜色混入 DIB 像素（内存序 B G R A，保留 alpha 字节）。
#[inline]
unsafe fn blend_px(px: *mut u32, idx: usize, r: u32, g: u32, b: u32, cov: f32) {
    let v = *px.add(idx);
    let db = (v & 0xFF) as f32;
    let dg = ((v >> 8) & 0xFF) as f32;
    let dr = ((v >> 16) & 0xFF) as f32;
    let nb = (db + (b as f32 - db) * cov + 0.5).min(255.0) as u32;
    let ng = (dg + (g as f32 - dg) * cov + 0.5).min(255.0) as u32;
    let nr = (dr + (r as f32 - dr) * cov + 0.5).min(255.0) as u32;
    *px.add(idx) = (v & 0xFF00_0000) | (nr << 16) | (ng << 8) | nb;
}

/// 将 BGRA 像素图（含 alpha）绘制到目标 DC（用于彩色 emoji）。
pub unsafe fn blit_bgra(hdc: HDC, dst: RECT, px: &[u8], w: i32, h: i32) {
    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h; // 自上而下
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB.0;

    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let hdc_screen = GetDC(None);
    let hbmp = CreateDIBSection(hdc_screen, &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
    if let Ok(hbmp) = hbmp {
        if !bits.is_null() {
            std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len());
        }
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        let old = SelectObject(hdc_mem, hbmp);
        let blend = BLENDFUNCTION {
            BlendOp: 0, // AC_SRC_OVER
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: 1, // AC_SRC_ALPHA
        };
        let dw = dst.right - dst.left;
        let dh = dst.bottom - dst.top;
        let _ = AlphaBlend(hdc, dst.left, dst.top, dw, dh, hdc_mem, 0, 0, w, h, blend);
        SelectObject(hdc_mem, old);
        let _ = DeleteObject(hbmp);
        let _ = DeleteDC(hdc_mem);
    }
    ReleaseDC(None, hdc_screen);
}

/// 圆角抗锯齿：内部像素 alpha=255；四个角落按圆弧覆盖率渐变写 alpha（RGB 同步预乘）。
pub unsafe fn round_corner_alpha(px: *mut u32, w: i32, h: i32, r: i32) {
    let rf = r as f32;
    for y in 0..h {
        for x in 0..w {
            let p = px.offset((y * w + x) as isize);
            let in_corner = (x < r || x >= w - r) && (y < r || y >= h - r);
            if !in_corner {
                *p |= 0xFF00_0000;
                continue;
            }
            let ccx = if x < r { rf } else { (w - r) as f32 };
            let ccy = if y < r { rf } else { (h - r) as f32 };
            let dx = x as f32 + 0.5 - ccx;
            let dy = y as f32 + 0.5 - ccy;
            let d = (dx * dx + dy * dy).sqrt();
            let cov = (rf + 0.5 - d).clamp(0.0, 1.0);
            let v = *p;
            let bp = ((v & 0xFF) as f32 * cov) as u32;
            let gp = (((v >> 8) & 0xFF) as f32 * cov) as u32;
            let rp = (((v >> 16) & 0xFF) as f32 * cov) as u32;
            let ap = (cov * 255.0) as u32;
            *p = (ap << 24) | (rp << 16) | (gp << 8) | bp;
        }
    }
}

/// 点到线段的距离。
#[inline]
fn dist_to_seg(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let vx = b.0 - a.0;
    let vy = b.1 - a.1;
    let wx = px - a.0;
    let wy = py - a.1;
    let len2 = vx * vx + vy * vy;
    let t = if len2 > 0.0 {
        ((wx * vx + wy * vy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = wx - vx * t;
    let dy = wy - vy * t;
    (dx * dx + dy * dy).sqrt()
}

/// 抗锯齿的 V 形箭头（< / >），point_left 表示箭头朝左。
#[allow(clippy::too_many_arguments)]
pub unsafe fn draw_chevron_aa(
    px: *mut u32,
    stride: i32,
    clip: RECT,
    rect: RECT,
    point_left: bool,
    width: f32,
    color: COLORREF,
    scale: f32,
) {
    let (x0, y0, x1, y1) = scaled_bounds(rect, clip, scale);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let cx = (rect.left as f32 + rect.right as f32) * 0.5 * scale;
    let cy = (rect.top as f32 + rect.bottom as f32) * 0.5 * scale;
    let half_h = 7.5 * scale;
    let half_w = 5.0 * scale;
    let width = width * scale;
    let tip_x = if point_left { cx - half_w } else { cx + half_w };
    let arm_x = if point_left { cx + half_w } else { cx - half_w };
    let tip = (tip_x, cy);
    let arm_top = (arm_x, cy - half_h);
    let arm_bot = (arm_x, cy + half_h);
    let (r, g, b) = unpack(color);
    let half = width * 0.5;
    for y in y0..y1 {
        for x in x0..x1 {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let d = dist_to_seg(fx, fy, tip, arm_top).min(dist_to_seg(fx, fy, tip, arm_bot));
            let cov = (half + 0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_px(px, (y * stride + x) as usize, r, g, b, cov);
            }
        }
    }
}

/// 渲染悬浮球像素到调用方提供的缓冲区（预乘 BGRA，长度至少 size*size）。
/// breath ∈ [0,1] 光晕脉动，anim_scale 缩放动画；直接写入复用 DIB，不分配临时 Vec。
/// 边缘按 1px 覆盖率抗锯齿，避免圆形轮廓出现台阶。
pub unsafe fn render_ball_into(px: *mut u32, size: i32, breath: f32, anim_scale: f32) {
    let px = std::slice::from_raw_parts_mut(px, (size * size) as usize);
    let cx = size as f32 / 2.0;
    let cy = size as f32 / 2.0;
    let scale = size as f32 / 100.0;
    let base_r = 28.0 * scale * anim_scale;
    let glow_r = base_r + (5.0 + 4.0 * breath) * scale;

    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let d = (dx * dx + dy * dy).sqrt();

            // 半径 r 的圆在该像素上的覆盖度（0..1，边缘 1px 渐变）
            let cov = |r: f32| (r + 0.5 - d).clamp(0.0, 1.0);

            // 光晕层（紫 → 青渐变）
            let t = (d / glow_r).clamp(0.0, 1.0);
            let ga = (1.0 - t).powf(1.6) * 0.55 * cov(glow_r);
            let gr = 108.0 - 108.0 * t;
            let gg = 92.0 + 76.0 * t;
            let gb = 231.0 + 24.0 * t;

            // 球体层
            let bcov = cov(base_r);
            let mut ba = 0.0f32;
            let (mut br, mut bg, mut bb) = (0.0f32, 0.0f32, 0.0f32);
            if bcov > 0.0 {
                let tb = (d / base_r).clamp(0.0, 1.0);
                br = 40.0 + 90.0 * (1.0 - tb);
                bg = 40.0 + 70.0 * (1.0 - tb);
                bb = 70.0 + 180.0 * (1.0 - tb);
                ba = (1.0 - 0.15 * tb) * bcov;

                // 左上高光（径向已平滑衰减至 0，无需再做边缘覆盖）
                let hx = cx - base_r * 0.35;
                let hy = cy - base_r * 0.45;
                let hd = ((x as f32 - hx).powi(2) + (y as f32 - hy).powi(2)).sqrt();
                let hr = base_r * 0.45;
                let ht = (hd / hr).clamp(0.0, 1.0);
                let ha = (1.0 - ht) * 0.5;
                br = (br + 255.0 * ha).min(255.0);
                bg = (bg + 255.0 * ha).min(255.0);
                bb = (bb + 255.0 * ha).min(255.0);
            }

            // 球体 over 光晕，按预乘 alpha 存储
            let ai = ((ba + ga * (1.0 - ba)).clamp(0.0, 1.0) * 255.0) as u32;
            let ri = ((br * ba + gr * ga * (1.0 - ba)).clamp(0.0, 255.0)) as u32;
            let gi = ((bg * ba + gg * ga * (1.0 - ba)).clamp(0.0, 255.0)) as u32;
            let bi = ((bb * ba + gb * ga * (1.0 - ba)).clamp(0.0, 255.0)) as u32;
            px[(y * size + x) as usize] = (ai << 24) | (ri << 16) | (gi << 8) | bi;
        }
    }
}

/// 创建一张与屏幕兼容的 32 位自上而下 DIB，返回 (位图句柄, 像素指针)。
pub unsafe fn make_dib_pair(
    screen: HDC,
    w: i32,
    h: i32,
) -> Option<(HBITMAP, *mut core::ffi::c_void)> {
    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h; // 自上而下
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB.0;
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    match CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
        Ok(bmp) if !bits.is_null() => Some((bmp, bits)),
        Ok(bmp) => {
            let _ = DeleteObject(bmp);
            None
        }
        Err(_) => None,
    }
}

/// 用逐像素 alpha 更新分层窗口（悬浮球）。
/// 把已渲染到复用内存 DC 的位图推送到分层窗口（不新建 DIB / 内存 DC）。
pub unsafe fn push_layered_mem(hwnd: HWND, mem_dc: HDC, w: i32, h: i32) {
    let pt_src = POINT { x: 0, y: 0 };
    // 用窗口当前位置作为 pt_dst，不要固定 (0,0)
    let mut rc = RECT::default();
    let _ = GetWindowRect(hwnd, &mut rc);
    let pt_dst = POINT {
        x: rc.left,
        y: rc.top,
    };
    let sz = SIZE { cx: w, cy: h };
    let blend = BLENDFUNCTION {
        BlendOp: 0, // AC_SRC_OVER
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: 1, // AC_SRC_ALPHA
    };
    let _ = UpdateLayeredWindow(
        hwnd,
        None,
        Some(&pt_dst),
        Some(&sz),
        mem_dc,
        Some(&pt_src),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    );
}

/// 生成托盘图标（32x32 紫色圆点 + 白色高光）。
/// 关键：AND 掩码 黑(0)=不透明、白(1)=透明；颜色位图直接写 BGRA 带 alpha。
/// 任何 GDI 资源创建失败时返回 None，由调用方决定是否跳过托盘图标。
pub unsafe fn make_tray_icon() -> Option<HICON> {
    let size: i32 = 32;

    // 1) 颜色位图：直接写 BGRA 像素（含 alpha），紫圆不透明、背景透明
    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = size;
    bmi.bmiHeader.biHeight = -size; // 自上而下
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB.0;

    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let hdc_screen = GetDC(None);
    let hbmp = match CreateDIBSection(hdc_screen, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
        Ok(bmp) if !bits.is_null() => bmp,
        Ok(bmp) => {
            let _ = DeleteObject(bmp);
            let _ = ReleaseDC(None, hdc_screen);
            return None;
        }
        Err(_) => {
            let _ = ReleaseDC(None, hdc_screen);
            return None;
        }
    };

    {
        let px = bits as *mut u32;
        let c = size as f32 / 2.0;
        let r = size as f32 / 2.0 - 2.0; // 圆半径（留 2px 边距）
        for y in 0..size {
            for x in 0..size {
                let dx = x as f32 + 0.5 - c;
                let dy = y as f32 + 0.5 - c;
                let d = (dx * dx + dy * dy).sqrt();
                // 默认透明（alpha=0）
                let mut v: u32 = 0;
                if d <= r {
                    // 紫色 RGB(108,92,231)
                    let (mut rr, mut gg, mut bb) = (108u32, 92u32, 231u32);
                    // 左上白色高光
                    let hx = c - r * 0.35;
                    let hy = c - r * 0.45;
                    let hd = ((x as f32 - hx).powi(2) + (y as f32 - hy).powi(2)).sqrt();
                    if hd <= r * 0.42 {
                        rr = 255;
                        gg = 255;
                        bb = 255;
                    }
                    // 存 BGRA（小端内存顺序）
                    v = (0xFFu32 << 24) | (rr << 16) | (gg << 8) | bb;
                }
                *px.offset((y * size + x) as isize) = v;
            }
        }
    }

    // 2) 单色 AND 掩码：黑(0)=不透明、白(1)=透明
    //    逐像素写，与颜色圆用完全相同的判定，保证掩码和颜色 100% 一致
    let mask = CreateBitmap(size, size, 1, 1, None);
    {
        let c = size as f32 / 2.0;
        let r = size as f32 / 2.0 - 2.0;
        // 每行按 4 字节对齐（1bpp，size=32 正好一行 4 字节）
        let row_bytes = (size + 31) / 32 * 4;
        let mut mask_bits = vec![0u8; (row_bytes * size) as usize];
        for y in 0..size {
            for x in 0..size {
                let dx = x as f32 + 0.5 - c;
                let dy = y as f32 + 0.5 - c;
                let d = (dx * dx + dy * dy).sqrt();
                // 圆内 = 不透明 = 位 0（黑）；圆外 = 透明 = 位 1（白）
                // 1bpp 位图：bit 1 = 白色 = 透明，bit 0 = 黑色 = 不透明
                if d > r {
                    // 透明 → 位设为 1
                    let byte_idx = (y * row_bytes + x / 8) as usize;
                    let bit = 7 - (x % 8);
                    mask_bits[byte_idx] |= 1u8 << bit;
                }
            }
        }
        // 用 SetDIBits 写入掩码位图
        let mut mask_bmi = BITMAPINFO::default();
        mask_bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        mask_bmi.bmiHeader.biWidth = size;
        mask_bmi.bmiHeader.biHeight = -size; // 自上而下
        mask_bmi.bmiHeader.biPlanes = 1;
        mask_bmi.bmiHeader.biBitCount = 1;
        mask_bmi.bmiHeader.biCompression = BI_RGB.0;
        let hdc_tmp = CreateCompatibleDC(hdc_screen);
        let _ = SetDIBits(
            hdc_tmp,
            mask,
            0,
            size as u32,
            mask_bits.as_ptr() as *const core::ffi::c_void,
            &mask_bmi,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(hdc_tmp);
    }

    let iconinfo = ICONINFO {
        fIcon: BOOL(1),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask,
        hbmColor: hbmp,
    };
    let icon = CreateIconIndirect(&iconinfo).ok();

    let _ = DeleteObject(mask);
    let _ = DeleteObject(hbmp);
    let _ = ReleaseDC(None, hdc_screen);

    icon
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证 MM_ANISOTROPIC 映射下：GDI 文字与 AlphaBlend 都按逻辑坐标放大到物理像素，
    /// 同时 GetTextExtentPoint32W 仍返回逻辑单位（布局、光标、命中坐标都依赖这一点）。
    #[test]
    fn dpi_mapping_scales_text_and_blend() {
        unsafe {
            let screen = GetDC(None);
            let (bmp, bits) = make_dib_pair(screen, 570, 825).unwrap();
            let mem = CreateCompatibleDC(screen);
            let old = SelectObject(mem, bmp);
            SetMapMode(mem, MM_ANISOTROPIC);
            let _ = SetWindowExtEx(mem, 380, 550, None);
            let _ = SetViewportExtEx(mem, 570, 825, None);

            // 逻辑度量校验：同一字体在 150% 映射 DC 与 100% DC 上测得的宽度应一致
            let font = make_font(-20, true, false);
            let sample: Vec<u16> = "测试Ag".encode_utf16().collect();
            let mut sz_mapped = SIZE::default();
            let oldf = SelectObject(mem, font);
            let _ = GetTextExtentPoint32W(mem, &sample, &mut sz_mapped);
            SelectObject(mem, oldf);
            let (plain_bmp, _) = make_dib_pair(screen, 380, 550).unwrap();
            let mem_plain = CreateCompatibleDC(screen);
            let old_plain = SelectObject(mem_plain, plain_bmp);
            let mut sz_plain = SIZE::default();
            let oldf2 = SelectObject(mem_plain, font);
            let _ = GetTextExtentPoint32W(mem_plain, &sample, &mut sz_plain);
            SelectObject(mem_plain, oldf2);
            assert!(
                (sz_mapped.cx - sz_plain.cx).abs() <= 2,
                "映射 DC 上的文本宽度应保持逻辑单位：mapped={} plain={}",
                sz_mapped.cx,
                sz_plain.cx
            );
            SelectObject(mem_plain, old_plain);
            let _ = DeleteObject(plain_bmp);
            let _ = DeleteDC(mem_plain);

            let white = COLORREF(0x00FF_FFFF);
            let brush = CreateSolidBrush(white);
            let full = RECT {
                left: 0,
                top: 0,
                right: 380,
                bottom: 550,
            };
            FillRect(mem, &full, brush);
            let _ = DeleteObject(brush);

            // 1) 文字：20px 逻辑字高在 150% 下应占约 30 物理像素高
            let rc = RECT {
                left: 10,
                top: 10,
                right: 300,
                bottom: 40,
            };
            draw_text(
                mem,
                "测试Ag",
                rc,
                COLORREF(0),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                font,
            );
            let px = std::slice::from_raw_parts(bits as *const u32, 570 * 825);
            let mut min_y = i32::MAX;
            let mut max_y = -1;
            for y in 0..120 {
                for x in 0..500 {
                    if px[(y * 570 + x) as usize] & 0x00FF_FFFF != 0x00FF_FFFF {
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }
            assert!(max_y >= 0, "文字没有画到目标位图上");
            let text_h = max_y - min_y + 1;
            assert!(
                text_h >= 26,
                "150% 缩放下文字高度应约 30 物理像素，实际 {text_h}"
            );

            // 2) AlphaBlend（emoji 贴图）：逻辑 24×24 在 (100,100) 应占物理 36×36 @ (150,150)
            let mut emoji = vec![0u8; 24 * 24 * 4];
            for p in emoji.as_chunks_mut::<4>().0 {
                p[0] = 0;
                p[1] = 0;
                p[2] = 255;
                p[3] = 255;
            }
            let dst = RECT {
                left: 100,
                top: 100,
                right: 124,
                bottom: 124,
            };
            blit_bgra(mem, dst, &emoji, 24, 24);
            let mut min_x = i32::MAX;
            let mut min_y2 = i32::MAX;
            let mut max_x = -1;
            let mut max_y2 = -1;
            for y in 140..200 {
                for x in 140..200 {
                    let v = px[(y * 570 + x) as usize];
                    let r = (v >> 16) & 0xFF;
                    let g = (v >> 8) & 0xFF;
                    let b = v & 0xFF;
                    if r > 200 && g < 80 && b < 80 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y2 = min_y2.min(y);
                        max_y2 = max_y2.max(y);
                    }
                }
            }
            assert!(max_x >= 0, "AlphaBlend 没有画到目标位图上");
            let w = max_x - min_x + 1;
            let h = max_y2 - min_y2 + 1;
            assert!(
                (34..=38).contains(&w) && (34..=38).contains(&h),
                "AlphaBlend 应按逻辑坐标放大到 36×36，实际 {w}×{h} @ ({min_x},{min_y2})"
            );
            assert!(
                (148..=152).contains(&min_x) && (148..=152).contains(&min_y2),
                "AlphaBlend 位置应按 1.5 倍映射到 (150,150)，实际 ({min_x},{min_y2})"
            );

            SelectObject(mem, old);
            let _ = DeleteObject(font);
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
        }
    }
}
