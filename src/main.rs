//! Claude と agy の使用量を横棒で常時表示する。

#![windows_subsystem = "windows"]

mod autostart;
mod config;
mod draw;
mod fetch;
mod model;
mod parse;
mod timefmt;
mod screenoff;
mod worker;

use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, ReleaseCapture, LASTINPUTINFO};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use config::Config;
use model::{evaluate, merge, Bar, Phase, Sample, LEN_5H, LEN_7D};
use worker::{now_unix, Shared};

const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_DATA: u32 = WM_APP + 2;
/// 画面の状態の変化（wParam: 0 消灯, 1 点灯）。電源の通知を自分宛てに積み直したもの
const WM_APP_DISPLAY: u32 = WM_APP + 3;
const TIMER_TICK: usize = 1;
const TICK_MS: u32 = 30_000;
/// 画面OFF までの間。クリックした手の動きですぐ点き直さないよう少し待つ
/// 画面OFF で画面が消えなかったときに、元の時間へ戻すまでの猶予
const TIMER_SCREEN_OFF_GIVEUP: usize = 2;
const SCREEN_OFF_GIVEUP_MS: u32 = 15_000;
/// 画面OFF で消えたあと、入力があったかを見る間隔
const TIMER_SCREEN_OFF_WATCH: usize = 3;
const SCREEN_OFF_WATCH_MS: u32 = 250;

const ID_SHOW: usize = 10;
const ID_TOPMOST: usize = 11;
const ID_REFRESH: usize = 12;
const ID_QUIT: usize = 13;
const ID_AUTOSTART: usize = 14;
const ID_SCREEN_OFF: usize = 15;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct App {
    hwnd: HWND,
    cfg: Config,
    shared: Arc<Mutex<Shared>>,
    tx: Option<Sender<bool>>,
    dpi: u32,
    fonts: draw::Fonts,
    icon: HICON,
    icon_sig: u64,
    tip: String,
    taskbar_created: u32,
    /// トレイアイコンを登録できたか。ログオン直後は通知領域の準備前で失敗することがある
    tray_ok: bool,
    /// 画面OFF を始めてから、画面が実際に消えたか
    screen_off_seen: bool,
    /// 画面が消えたときの GetTickCount
    screen_off_at: u32,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// App を借りて処理する。メッセージループを回す API（メニュー、ウィンドウ移動）はこの中で呼ばない。
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

impl App {
    fn bars(&self, now: i64) -> [Bar; 4] {
        let sh = self.shared.lock().unwrap();
        // 1回取得に失敗したら薄くする（取得スレッドは最大60秒遅れ、取得自体に十数秒かかる）
        let (m, st) = (self.cfg.margin, self.cfg.interval as i64 + 120);
        [
            evaluate(merge(&[sh.claude_api[0], sh.claude_sl[0]], now), LEN_5H, now, m, st),
            evaluate(merge(&[sh.claude_api[1], sh.claude_sl[1]], now), LEN_7D, now, m, st),
            evaluate(sh.agy[0], LEN_5H, now, m, st),
            evaluate(sh.agy[1], LEN_7D, now, m, st),
        ]
    }

    unsafe fn paint(&self, hdc: HDC) {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(self.hwnd, &mut rc);
        let (w, h) = (rc.right, rc.bottom);
        let mem = CreateCompatibleDC(hdc);
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        let old = SelectObject(mem, bmp);
        draw::paint(mem, w, h, self.dpi, &self.fonts, &self.bars(now_unix()));
        BitBlt(hdc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
    }

    fn tray_data(&self) -> NOTIFYICONDATAW {
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = 1;
        nid
    }

    unsafe fn add_tray(&mut self) {
        let mut nid = self.tray_data();
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_APP_TRAY;
        nid.hIcon = self.icon;
        set_tip(&mut nid, &self.tip);
        self.tray_ok = Shell_NotifyIconW(NIM_ADD, &nid) != 0;
    }

    unsafe fn update_tray(&mut self) {
        let now = now_unix();
        let bars = self.bars(now);
        let size = GetSystemMetrics(SM_CXSMICON);
        let sig = draw::icon_signature(size, &bars);
        let tip = self.tooltip(&bars);
        if sig == self.icon_sig && tip == self.tip {
            return;
        }
        let mut nid = self.tray_data();
        if sig != self.icon_sig {
            let icon = draw::make_icon(size, &bars);
            if !icon.is_null() {
                nid.uFlags |= NIF_ICON;
                nid.hIcon = icon;
                if !self.icon.is_null() {
                    DestroyIcon(self.icon);
                }
                self.icon = icon;
                self.icon_sig = sig;
            }
        }
        nid.uFlags |= NIF_TIP;
        set_tip(&mut nid, &tip);
        self.tip = tip;
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }

    /// トレイのツールチップ。`/usage` の数字と見比べられるよう百分率を出す。
    fn tooltip(&self, bars: &[Bar; 4]) -> String {
        let pct = |b: &Bar| match b.phase {
            Phase::Active => format!("{:.0}%", b.used * 100.0),
            Phase::Idle => "-".into(),
            Phase::NoData => "?".into(),
        };
        let mut s = format!("C 5h {} 7d {}\nG 5h {} 7d {}", pct(&bars[0]), pct(&bars[1]), pct(&bars[2]), pct(&bars[3]));
        let sh = self.shared.lock().unwrap();
        if let Some(n) = &sh.note {
            s.push('\n');
            s.push_str(n);
        }
        s
    }
}

fn set_tip(nid: &mut NOTIFYICONDATAW, tip: &str) {
    let w: Vec<u16> = tip.encode_utf16().take(nid.szTip.len() - 1).collect();
    nid.szTip = [0; 128];
    nid.szTip[..w.len()].copy_from_slice(&w);
}

unsafe fn set_visible(hwnd: HWND, visible: bool) {
    ShowWindow(hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
    with_app(|a| {
        a.cfg.visible = visible;
        config::save(&a.cfg);
    });
}

unsafe fn show_menu(hwnd: HWND) {
    let Some((visible, topmost)) = with_app(|a| (IsWindowVisible(hwnd) != 0, a.cfg.topmost)) else { return };
    let menu = CreatePopupMenu();
    let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
    let items: [(u32, usize, &str); 7] = [
        (MF_STRING | check(visible), ID_SHOW, "表示"),
        (MF_STRING | check(topmost), ID_TOPMOST, "最前面"),
        (MF_STRING, ID_REFRESH, "今すぐ更新"),
        (MF_STRING, ID_SCREEN_OFF, "画面OFF"),
        (MF_STRING | check(autostart::enabled()), ID_AUTOSTART, "ログイン時に起動"),
        (MF_SEPARATOR, 0, ""),
        (MF_STRING, ID_QUIT, "終了"),
    ];
    for (flags, id, label) in items {
        let w = wide(label);
        AppendMenuW(menu, flags, id, if flags & MF_SEPARATOR != 0 { null() } else { w.as_ptr() });
    }
    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, null());
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu);
    command(hwnd, cmd as usize);
}

/// メニューの項目を実行する（WM_COMMAND でも受ける）
unsafe fn command(hwnd: HWND, id: usize) {
    match id {
        ID_SHOW => set_visible(hwnd, IsWindowVisible(hwnd) == 0),
        ID_TOPMOST => {
            let Some(on) = with_app(|a| !a.cfg.topmost) else { return };
            SetWindowPos(hwnd, if on { HWND_TOPMOST } else { HWND_NOTOPMOST }, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            with_app(|a| {
                a.cfg.topmost = on;
                config::save(&a.cfg);
            });
        }
        ID_REFRESH => {
            with_app(|a| a.tx.as_ref().map(|tx| tx.send(true)));
        }
        ID_SCREEN_OFF => begin_screen_off(hwnd),
        ID_AUTOSTART => {
            if let Err(e) = autostart::set(!autostart::enabled()) {
                let (text, caption) = (wide(&e), wide("usage-bars"));
                MessageBoxW(hwnd, text.as_ptr(), caption.as_ptr(), MB_OK | MB_ICONWARNING);
            }
        }
        ID_QUIT => {
            DestroyWindow(hwnd);
        }
        _ => {}
    }
}

/// 画面OFF を始める。元の「ディスプレイの電源を切る」時間を保存してから短くし、Windows 自身に画面を消させる。
/// 無操作タイムアウトと同じ経路なので、Windows も画面が消えたと扱う
unsafe fn begin_screen_off(hwnd: HWND) {
    if with_app(|a| a.cfg.restore_timeout.is_some()) != Some(false) {
        return; // すでに途中
    }
    let Some(orig) = screenoff::read_timeout() else { return };
    if orig.0 <= screenoff::SHORT_TIMEOUT && orig.1 <= screenoff::SHORT_TIMEOUT {
        return; // 戻す値として使えない
    }
    with_app(|a| {
        a.cfg.restore_timeout = Some(orig);
        a.screen_off_seen = false;
        config::save(&a.cfg);
    });
    if screenoff::write_timeout(screenoff::SHORT_TIMEOUT, screenoff::SHORT_TIMEOUT) {
        SetTimer(hwnd, TIMER_SCREEN_OFF_GIVEUP, SCREEN_OFF_GIVEUP_MS, None);
    } else {
        end_screen_off(hwnd);
    }
}

/// 画面OFF を終える。「ディスプレイの電源を切る」時間を元に戻す
unsafe fn end_screen_off(hwnd: HWND) {
    KillTimer(hwnd, TIMER_SCREEN_OFF_GIVEUP);
    KillTimer(hwnd, TIMER_SCREEN_OFF_WATCH);
    let Some(Some((ac, dc))) = with_app(|a| a.cfg.restore_timeout) else { return };
    if screenoff::write_timeout(ac, dc) {
        with_app(|a| {
            a.cfg.restore_timeout = None;
            config::save(&a.cfg);
        });
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            with_app(|a| a.paint(hdc));
            EndPaint(hwnd, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        WM_LBUTTONDOWN => {
            // どこを掴んでも移動できる
            ReleaseCapture();
            SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
            0
        }
        WM_EXITSIZEMOVE => {
            let mut rc: RECT = std::mem::zeroed();
            GetWindowRect(hwnd, &mut rc);
            with_app(|a| {
                a.cfg.pos = Some((rc.left, rc.top));
                config::save(&a.cfg);
            });
            0
        }
        WM_RBUTTONUP => {
            show_menu(hwnd);
            0
        }
        WM_COMMAND => {
            command(hwnd, wp & 0xffff);
            0
        }
        WM_APP_TRAY => {
            match lp as u32 {
                WM_LBUTTONUP => set_visible(hwnd, IsWindowVisible(hwnd) == 0),
                WM_RBUTTONUP => show_menu(hwnd),
                _ => {}
            }
            0
        }
        WM_APP_DISPLAY => {
            if wp == 0 {
                // 画面OFF で消えた。戻るまで入力を見張る
                let pending = with_app(|a| {
                    let p = a.cfg.restore_timeout.is_some();
                    if p && !a.screen_off_seen {
                        a.screen_off_seen = true;
                        a.screen_off_at = GetTickCount();
                    }
                    p
                });
                if pending == Some(true) {
                    KillTimer(hwnd, TIMER_SCREEN_OFF_GIVEUP);
                    SetTimer(hwnd, TIMER_SCREEN_OFF_WATCH, SCREEN_OFF_WATCH_MS, None);
                }
            } else if with_app(|a| a.cfg.restore_timeout.is_some() && a.screen_off_seen) == Some(true) {
                // 画面OFF のあと戻ってきた。元の時間に戻す
                end_screen_off(hwnd);
            }
            0
        }
        WM_TIMER if wp == TIMER_SCREEN_OFF_WATCH => {
            // 点灯の通知が来なくても、消えたあとに入力があれば戻ってきたとみなす
            let off_at = with_app(|a| (a.cfg.restore_timeout.is_some() && a.screen_off_seen).then_some(a.screen_off_at));
            match off_at {
                Some(Some(t)) => {
                    let mut lii = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
                    if GetLastInputInfo(&mut lii) != 0 && (lii.dwTime.wrapping_sub(t) as i32) > 0 {
                        end_screen_off(hwnd);
                    }
                }
                _ => {
                    KillTimer(hwnd, TIMER_SCREEN_OFF_WATCH);
                }
            }
            0
        }
        WM_TIMER if wp == TIMER_SCREEN_OFF_GIVEUP => {
            // 他のアプリが画面を点けたままにしているなどで消えなかった。元の時間に戻す
            KillTimer(hwnd, TIMER_SCREEN_OFF_GIVEUP);
            if with_app(|a| !a.screen_off_seen) == Some(true) {
                end_screen_off(hwnd);
            }
            0
        }
        WM_TIMER | WM_APP_DATA | WM_TIMECHANGE => {
            InvalidateRect(hwnd, null(), 0);
            with_app(|a| {
                a.update_tray();
                if !a.tray_ok {
                    a.add_tray();
                }
            });
            0
        }
        WM_POWERBROADCAST => {
            match wp as u32 {
                PBT_APMRESUMEAUTOMATIC => {
                    with_app(|a| a.tx.as_ref().map(|tx| tx.send(false)));
                }
                PBT_POWERSETTINGCHANGE => {
                    // この通知は他の処理の最中（トレイの更新など）にも届く。取りこぼさないよう積み直してから扱う
                    match screenoff::display_state(lp) {
                        Some(screenoff::Display::Off) => {
                            PostMessageW(hwnd, WM_APP_DISPLAY, 0, 0);
                        }
                        Some(screenoff::Display::On) => {
                            PostMessageW(hwnd, WM_APP_DISPLAY, 1, 0);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            1
        }
        WM_DPICHANGED => {
            let dpi = (wp & 0xffff) as u32;
            let suggested = &*(lp as *const RECT);
            with_app(|a| {
                a.dpi = dpi;
                a.fonts = draw::Fonts::new(dpi);
            });
            let (w, h) = draw::window_size(dpi);
            SetWindowPos(hwnd, null_mut(), suggested.left, suggested.top, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_DESTROY => {
            end_screen_off(hwnd);
            with_app(|a| {
                let nid = a.tray_data();
                Shell_NotifyIconW(NIM_DELETE, &nid);
                config::save(&a.cfg);
                a.tx = None;
            });
            PostQuitMessage(0);
            0
        }
        _ => {
            // エクスプローラーが再起動したらトレイアイコンを登録し直す
            if with_app(|a| a.taskbar_created != 0 && msg == a.taskbar_created) == Some(true) {
                with_app(|a| a.add_tray());
                return 0;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
    }
}

/// 保存位置が画面外なら None
unsafe fn valid_pos(pos: Option<(i32, i32)>, w: i32, h: i32) -> Option<(i32, i32)> {
    let (x, y) = pos?;
    let center = POINT { x: x + w / 2, y: y + h / 2 };
    (!MonitorFromPoint(center, MONITOR_DEFAULTTONULL).is_null()).then_some((x, y))
}

unsafe fn default_pos(w: i32, h: i32) -> (i32, i32) {
    let mut wa: RECT = std::mem::zeroed();
    SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut wa as *mut RECT).cast(), 0);
    (wa.right - w - 16, wa.bottom - h - 16)
}

/// `--demo`: 取得せずにダミー値で表示する
fn demo_data(now: i64) -> Shared {
    let s = |used: f64, reset_in: i64, age: i64| Some(Sample { used, reset_at: now + reset_in, fetched_at: now - age });
    Shared {
        // 5h 枠の 35% 経過で 55% → 使いすぎ
        claude_api: [s(0.55, 3 * 3600 + 15 * 60, 0), s(0.62, 3 * 86400 + 4 * 3600, 0)],
        claude_sl: [None, None],
        // G 5h はデータが古い。7d は未開始
        agy: [s(0.30, 2 * 3600 + 37 * 60, 3600), Some(Sample::idle(now))],
        last_try: now,
        note: Some("demo".into()),
    }
}

fn main() {
    let demo = std::env::args().any(|a| a == "--demo");
    unsafe {
        let mutex_name = wide(if demo { "Local\\usage-bars-demo" } else { "Local\\usage-bars" });
        let _mutex = CreateMutexW(null(), 0, mutex_name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let mut cfg = config::load();
        // 前回、画面OFF の途中で終わっていたら「ディスプレイの電源を切る」時間を戻す
        if let Some((ac, dc)) = cfg.restore_timeout {
            if screenoff::write_timeout(ac, dc) {
                cfg.restore_timeout = None;
                config::save(&cfg);
            }
        }
        let hinst = GetModuleHandleW(null());
        let class = wide("UsageBarsWindow");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);

        let (w0, h0) = draw::window_size(96);
        let layered = cfg.alpha < 255;
        let ex = WS_EX_TOOLWINDOW | if layered { WS_EX_LAYERED } else { 0 } | if cfg.topmost { WS_EX_TOPMOST } else { 0 };
        let title = wide("usage-bars");
        let hwnd = CreateWindowExW(ex, class.as_ptr(), title.as_ptr(), WS_POPUP, 0, 0, w0, h0, null_mut(), null_mut(), hinst, null());
        if hwnd.is_null() {
            return;
        }
        if layered {
            SetLayeredWindowAttributes(hwnd, 0, cfg.alpha, LWA_ALPHA);
        }

        // 実際の DPI に合わせて大きさと位置を決める
        let dpi = GetDpiForWindow(hwnd).max(96);
        let (w, h) = draw::window_size(dpi);
        let (x, y) = valid_pos(cfg.pos, w, h).unwrap_or_else(|| default_pos(w, h));
        cfg.pos = Some((x, y));
        SetWindowPos(hwnd, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);

        let now = now_unix();
        let shared = Arc::new(Mutex::new(if demo { demo_data(now) } else { Shared::default() }));
        let tx = (!demo).then(|| worker::spawn(hwnd as isize, WM_APP_DATA, shared.clone(), cfg.interval, cfg.distro.clone()));
        let tb = wide("TaskbarCreated");
        let visible = cfg.visible || demo;
        let app = App {
            hwnd,
            cfg,
            shared,
            tx,
            dpi,
            fonts: draw::Fonts::new(dpi),
            icon: null_mut(),
            icon_sig: u64::MAX,
            tip: String::new(),
            taskbar_created: RegisterWindowMessageW(tb.as_ptr()),
            tray_ok: false,
            screen_off_seen: false,
            screen_off_at: 0,
        };
        APP.with(|a| *a.borrow_mut() = Some(app));
        with_app(|a| {
            a.update_tray();
            a.add_tray();
        });

        if visible {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        SetTimer(hwnd, TIMER_TICK, TICK_MS, None);
        screenoff::register(hwnd);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
