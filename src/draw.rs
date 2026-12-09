//! GDI による描画と、トレイアイコンの生成。

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{FILETIME, RECT, SIZE, SYSTEMTIME};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};

use crate::model::{Bar, Phase};
use crate::timefmt::{fmt_clock, fmt_remaining, round_to_minute};

// 96 DPI でのレイアウト（ピクセル）
const PAD_H: f32 = 9.0; // 左右の余白
const PAD_V: f32 = 7.0; // 各サービスの帯の上下の余白
const LABEL_W: f32 = 22.0;
const TRACK_PAD: f32 = 1.5; // 溝の縁の太さ
const BAR_W: f32 = 150.0;
const TEXT_GAP: f32 = 8.0;
const TEXT_W: f32 = 52.0;
const LINE_U: f32 = 18.0; // 使用量の行
const LINE_T: f32 = 13.0; // 時間の行
const BAR_U: f32 = 12.0; // 使用量バーの太さ（中に百分率を書く）
const BAR_T: f32 = 5.0; // 時間バーの太さ
const WIN_GAP: f32 = 3.0;
/// 1サービスぶんの帯の高さ
const SECTION_H: f32 = PAD_V * 2.0 + 2.0 * (LINE_U + LINE_T) + WIN_GAP;
const FONT_PX: f32 = 12.0;
const PCT_PX: f32 = 11.0;
/// 百分率と縦線のすき間、百分率と溝の端のすき間
const PCT_GAP: f32 = 3.0;
const PCT_INSET: f32 = 2.0;

const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}
/// 帯の背景。上が Claude（オレンジ）、下が Gemini（ブルー）。どちらも明度27%・彩度55%に抑える
const SECTION_BG: [u32; 2] = [rgb(107, 50, 31), rgb(31, 60, 107)];
/// 文字は帯の色相を少し残した白
const LIGHT: u32 = rgb(240, 240, 244);
/// 溝は帯の色をさらに暗くしたもの。バーはこの中に描く
const SHADE: u32 = rgb(6, 6, 8);
const USED: u32 = rgb(62, 199, 106);
const OVER: u32 = rgb(240, 74, 66);
const TIME: u32 = rgb(150, 150, 158);
const TICK: u32 = rgb(245, 245, 248);
/// 百分率の色。塗りの上でも溝の上でも同じ色で書く
const PCT: u32 = rgb(250, 250, 252);
/// 百分率の縁取り
const HALO: u32 = rgb(10, 10, 12);

/// a と b を t（0..1）の割合で混ぜる
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |sh: u32| -> u32 {
        let x = ((a >> sh) & 0xff) as f32;
        let y = ((b >> sh) & 0xff) as f32;
        ((x + (y - x) * t).round() as u32) << sh
    };
    ch(0) | ch(8) | ch(16)
}

/// 古いデータは下地の色へ寄せて薄く描く
fn fade(c: u32, under: u32, stale: bool) -> u32 {
    if stale {
        mix(c, under, 0.55)
    } else {
        c
    }
}

fn px(v: f32, dpi: u32) -> i32 {
    (v * dpi as f32 / 96.0).round() as i32
}

pub fn window_size(dpi: u32) -> (i32, i32) {
    let w = PAD_H * 2.0 + LABEL_W + TRACK_PAD * 2.0 + BAR_W + TEXT_GAP + TEXT_W;
    (px(w, dpi), px(SECTION_H * 2.0, dpi))
}

pub struct Fonts {
    pub text: HFONT,
    pub pct: HFONT,
}

impl Fonts {
    pub fn new(dpi: u32) -> Self {
        let make = |size: f32, weight: i32, quality: u32| unsafe {
            let face: Vec<u16> = "Segoe UI".encode_utf16().chain([0]).collect();
            CreateFontW(
                -px(size, dpi),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET as _,
                OUT_DEFAULT_PRECIS as _,
                CLIP_DEFAULT_PRECIS as _,
                quality,
                (DEFAULT_PITCH | FF_DONTCARE) as _,
                face.as_ptr(),
            )
        };
        // 百分率は縁取りと重ねて描くので、色にじみの出ないグレースケールのアンチエイリアスにする
        Fonts {
            text: make(FONT_PX, FW_NORMAL as i32, CLEARTYPE_QUALITY as u32),
            pct: make(PCT_PX, FW_SEMIBOLD as i32, ANTIALIASED_QUALITY as u32),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.text);
            DeleteObject(self.pct);
        }
    }
}

/// Unix 秒をローカル時刻の（曜日, 時, 分）にする
fn local_time(t: i64) -> Option<(u16, u16, u16)> {
    let ft = ((t + 11_644_473_600) as u64).checked_mul(10_000_000)?;
    let ft = FILETIME { dwLowDateTime: ft as u32, dwHighDateTime: (ft >> 32) as u32 };
    unsafe {
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        let mut loc: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&ft, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(null(), &utc, &mut loc) == 0 {
            return None;
        }
        Some((loc.wDayOfWeek, loc.wHour, loc.wMinute))
    }
}

pub fn reset_label(bar: &Bar, weekly: bool) -> String {
    match local_time(round_to_minute(bar.reset_at)) {
        Some((wd, h, m)) => fmt_clock(weekly.then_some(wd), h, m),
        None => String::new(),
    }
}

unsafe fn fill(hdc: HDC, x: i32, y: i32, w: i32, h: i32, color: u32) {
    if w <= 0 || h <= 0 {
        return;
    }
    SetDCBrushColor(hdc, color);
    let rc = RECT { left: x, top: y, right: x + w, bottom: y + h };
    FillRect(hdc, &rc, GetStockObject(DC_BRUSH) as HBRUSH);
}

unsafe fn text(hdc: HDC, s: &str, rc: RECT, color: u32, font: HFONT, align: u32) {
    let mut w: Vec<u16> = s.encode_utf16().collect();
    let mut rc = rc;
    SelectObject(hdc, font);
    SetTextColor(hdc, color);
    DrawTextW(hdc, w.as_mut_ptr(), w.len() as i32, &mut rc, align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
}

/// 百分率の左端。棒の中央に置き、縦線（`tick_l..tick_r`）と重なるなら縦線の脇へ避ける。
/// 縦線が中央より左にあれば右へ、右にあれば左へ寄せる（棒の中央から離れすぎない）。
/// 寄せた先がはみ出すときは反対側へ。
pub fn place_label(bar_x: i32, bar_w: i32, text_w: i32, tick_l: i32, tick_r: i32, gap: i32, inset: i32) -> i32 {
    let center = bar_x + (bar_w - text_w) / 2;
    if tick_r + gap <= center || tick_l - gap >= center + text_w {
        return center;
    }
    let right = tick_r + gap;
    let left = tick_l - gap - text_w;
    let right_ok = right + text_w <= bar_x + bar_w - inset;
    let left_ok = left >= bar_x + inset;
    let prefer_right = tick_l + tick_r < 2 * bar_x + bar_w;
    match (prefer_right, right_ok, left_ok) {
        (true, true, _) | (false, true, false) => right,
        (_, _, true) => left,
        _ => center,
    }
}

unsafe fn text_width(hdc: HDC, font: HFONT, s: &[u16]) -> i32 {
    SelectObject(hdc, font);
    let mut size = SIZE { cx: 0, cy: 0 };
    GetTextExtentPoint32W(hdc, s.as_ptr(), s.len() as i32, &mut size);
    size.cx
}

/// 8本のバーを描く。`bars` は [Claude 5h, Claude 7d, Gemini 5h, Gemini 7d]。
/// 上半分（Claude オレンジ）と下半分（Gemini ブルー）の帯で、どちらのサービスかを示す。
pub unsafe fn paint(hdc: HDC, width: i32, height: i32, dpi: u32, fonts: &Fonts, bars: &[Bar; 4]) {
    let p = |v: f32| px(v, dpi);
    let split = p(SECTION_H);
    fill(hdc, 0, 0, width, split, SECTION_BG[0]);
    fill(hdc, 0, split, width, height - split, SECTION_BG[1]);
    SetBkMode(hdc, TRANSPARENT as _);

    let tp = p(TRACK_PAD).max(1);
    let track_x = p(PAD_H + LABEL_W);
    let bar_x = track_x + tp;
    let bar_w = p(BAR_W);
    let text_x = bar_x + bar_w + tp + p(TEXT_GAP);
    let text_r = width - p(PAD_H);
    let (line_u, line_t) = (p(LINE_U), p(LINE_T));
    let tick_w = p(1.0).max(1);

    for (i, bar) in bars.iter().enumerate() {
        let (svc, weekly) = (i / 2, i % 2 == 1);
        let bg = SECTION_BG[svc];
        let track = mix(bg, SHADE, 0.6);
        let (ink, ink2, dim) = (mix(bg, LIGHT, 0.88), mix(bg, LIGHT, 0.62), mix(bg, LIGHT, 0.35));
        let y0 = p(svc as f32 * SECTION_H + PAD_V + if weekly { LINE_U + LINE_T + WIN_GAP } else { 0.0 });
        let y1 = y0 + line_u;
        let row_u = RECT { left: 0, top: y0, right: 0, bottom: y1 };
        let row_t = RECT { left: 0, top: y1, right: 0, bottom: y1 + line_t };
        let st = bar.stale;

        let rc = RECT { left: p(PAD_H), right: track_x, ..row_u };
        text(hdc, if weekly { "7d" } else { "5h" }, rc, ink2, fonts.text, DT_LEFT);

        // 溝（中身より縁の分だけ大きい）
        let (bh_u, bh_t) = (p(BAR_U), p(BAR_T));
        let by_u = y0 + (line_u - bh_u) / 2;
        let by_t = y1 + (line_t - bh_t) / 2;
        fill(hdc, track_x, by_u - tp, bar_w + 2 * tp, bh_u + 2 * tp, track);
        fill(hdc, track_x, by_t - tp, bar_w + 2 * tp, bh_t + 2 * tp, track);

        let rc_text_u = RECT { left: text_x, right: text_r, ..row_u };
        let rc_text_t = RECT { left: text_x, right: text_r, ..row_t };
        match bar.phase {
            Phase::Active => {
                let uw = (bar.used * bar_w as f64).round() as i32;
                let ew = (bar.elapsed * bar_w as f64).round() as i32;
                fill(hdc, bar_x, by_u, uw, bh_u, fade(if bar.over { OVER } else { USED }, track, st));
                fill(hdc, bar_x, by_t, ew, bh_t, fade(TIME, track, st));
                // 経過位置の縦線（溝の高さいっぱい）。使用量バーがこれを超えていれば使いすぎ
                let tx = (bar_x + ew - tick_w / 2).clamp(bar_x, bar_x + bar_w - tick_w);
                fill(hdc, tx, by_u - tp, tick_w, bh_u + 2 * tp, fade(TICK, track, st));

                // 百分率。白一色に黒い縁取りを付ける。縁取りは塗りの上では字を浮かせ、溝の上では溝に溶ける
                let label: Vec<u16> = format!("{:.0}%", bar.used * 100.0).encode_utf16().collect();
                let tw = text_width(hdc, fonts.pct, &label);
                let lx = place_label(bar_x, bar_w, tw, tx, tx + tick_w, p(PCT_GAP), p(PCT_INSET));
                // 数字の高さ（Segoe UI でおよそ 0.7em）が棒の中央に来るよう、ベースラインを決める
                let base = by_u + (bh_u + p(PCT_PX * 0.7)) / 2;
                let clip = RECT { left: track_x, top: by_u - tp, right: bar_x + bar_w + tp, bottom: by_u + bh_u + tp };
                let o = p(1.0).max(1);
                SetTextAlign(hdc, TA_BASELINE | TA_LEFT);
                SetTextColor(hdc, HALO);
                for (dx, dy) in [(-o, -o), (0, -o), (o, -o), (-o, 0), (o, 0), (-o, o), (0, o), (o, o)] {
                    ExtTextOutW(hdc, lx + dx, base + dy, ETO_CLIPPED, &clip, label.as_ptr(), label.len() as u32, null());
                }
                SetTextColor(hdc, fade(PCT, track, st));
                ExtTextOutW(hdc, lx, base, ETO_CLIPPED, &clip, label.as_ptr(), label.len() as u32, null());
                SetTextAlign(hdc, TA_TOP | TA_LEFT);
                text(hdc, &reset_label(bar, weekly), rc_text_u, fade(ink, bg, st), fonts.text, DT_RIGHT);
                text(hdc, &fmt_remaining(bar.remaining), rc_text_t, fade(ink2, bg, st), fonts.text, DT_RIGHT);
            }
            Phase::Idle => text(hdc, "–", rc_text_u, dim, fonts.text, DT_RIGHT),
            Phase::NoData => {}
        }
    }
}

/// トレイアイコン。4枠の使用量を小さな横棒で描く。
pub fn make_icon(size: i32, bars: &[Bar; 4]) -> HICON {
    let size = size.max(16);
    let n = (size * size) as usize;
    let mut px = vec![0u32; n];
    let argb = |c: u32, a: u32| -> u32 { a << 24 | (c & 0xff) << 16 | (c & 0xff00) | (c >> 16) & 0xff };
    let gap = (size / 16).max(1);
    let bh = (size - 3 * gap) / 4;
    let top = (size - (4 * bh + 3 * gap)) / 2;
    for (i, bar) in bars.iter().enumerate() {
        let a = if bar.stale { 130 } else { 255 };
        let y = top + i as i32 * (bh + gap);
        let used = if bar.phase == Phase::Active { (bar.used * size as f64).round() as i32 } else { 0 };
        let used = if bar.phase == Phase::Active && bar.used > 0.0 { used.max(1) } else { used };
        let color = if bar.over { OVER } else { USED };
        for yy in y..y + bh {
            for xx in 0..size {
                let c = if xx < used { argb(color, a) } else { argb(rgb(110, 110, 118), a) };
                px[(yy * size + xx) as usize] = c;
            }
        }
    }
    unsafe {
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = size;
        bmi.bmiHeader.biHeight = -size;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB as u32;
        let mut bits: *mut core::ffi::c_void = null_mut();
        let screen = GetDC(null_mut());
        let color = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        ReleaseDC(null_mut(), screen);
        if color.is_null() || bits.is_null() {
            return null_mut();
        }
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u32, n);
        let row = ((size + 15) / 16 * 2) as usize;
        let mask_bits = vec![0u8; row * size as usize];
        let mask = CreateBitmap(size, size, 1, 1, mask_bits.as_ptr().cast());
        let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info);
        DeleteObject(color);
        DeleteObject(mask);
        icon
    }
}

/// アイコンを作り直す必要があるかを見るための要約
pub fn icon_signature(size: i32, bars: &[Bar; 4]) -> u64 {
    let mut sig = 0u64;
    for b in bars {
        let used = if b.phase == Phase::Active { (b.used * size as f64).round() as u64 } else { 0 };
        sig = sig.wrapping_mul(1_000_003) ^ (used << 3 | (b.over as u64) << 2 | (b.stale as u64) << 1 | (b.phase == Phase::Active) as u64);
    }
    sig
}

#[cfg(test)]
mod tests {
    use super::place_label;

    // 棒は x=100 から幅150、文字の幅は24、縦線の幅は1、すき間3、端の余白2
    fn place(tick: i32) -> i32 {
        place_label(100, 150, 24, tick, tick + 1, 3, 2)
    }

    #[test]
    fn centered_when_tick_is_away() {
        assert_eq!(place(110), 163);
        assert_eq!(place(230), 163);
        // 縦線とのすき間がちょうど3ならそのまま
        assert_eq!(place(159), 163);
        assert_eq!(place(190), 163);
    }

    #[test]
    fn moves_right_when_tick_is_left_of_center() {
        // 中央の文字（163..187）に縦線が重なる。縦線は中央(175)より左 → 右へ
        assert_eq!(place(165), 169);
        assert_eq!(place(174), 178);
    }

    #[test]
    fn moves_left_when_tick_is_right_of_center() {
        assert_eq!(place(176), 149);
        assert_eq!(place(186), 159);
    }

    #[test]
    fn stays_centered_when_neither_side_fits() {
        // 縦線が中央寄りなら、避ける側のほうが広いので普通は収まる。両側とも収まらない狭い棒では中央のまま
        assert_eq!(place_label(0, 40, 24, 15, 16, 3, 2), 8);
    }
}
