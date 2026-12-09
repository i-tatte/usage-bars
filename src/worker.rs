//! 取得を受け持つスレッド。UI スレッドとは `Shared` と PostMessage でやりとりする。

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::parse::{self, Pair};
use crate::{config, fetch};

/// statusline ファイルを見に行く間隔
const POLL: Duration = Duration::from_secs(60);
const FETCH_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Default)]
pub struct Shared {
    /// get_usage 制御リクエストで得た Claude の値
    pub claude_api: Pair,
    /// statusline スクリプトが書いた Claude の値
    pub claude_sl: Pair,
    pub agy: Pair,
    /// 最後に WSL から取得を試みた時刻
    pub last_try: i64,
    /// 直近の取得で起きたこと（ツールチップに出す）
    pub note: Option<String>,
}

pub fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

pub fn statusline_path() -> std::path::PathBuf {
    config::dir().join("claude-statusline.json")
}

/// 取得スレッドを起こす。返り値に送ると即座に取得する（true なら WSL が止まっていても起こす）。
pub fn spawn(hwnd: isize, msg: u32, shared: Arc<Mutex<Shared>>, interval: u64, distro: Option<String>) -> Sender<bool> {
    let (tx, rx) = mpsc::channel::<bool>();
    std::thread::spawn(move || {
        let sl_path = statusline_path();
        let mut sl_mtime = None;
        let mut next_fetch = 0i64;
        let mut request: Option<bool> = None;
        loop {
            let now = now_unix();

            // statusline ファイル（WSL が止まっていても読める）
            let mtime = std::fs::metadata(&sl_path).and_then(|m| m.modified()).ok();
            if mtime.is_some() && mtime != sl_mtime {
                if let Ok(Ok(v)) = std::fs::read_to_string(&sl_path).map(|t| parse::statusline_file(&t)) {
                    shared.lock().unwrap().claude_sl = v;
                    sl_mtime = mtime;
                }
            }

            if request.is_some() || now >= next_fetch {
                let wake = request == Some(true);
                let note = fetch_wsl(&shared, distro.as_deref(), wake, now);
                let mut sh = shared.lock().unwrap();
                sh.last_try = now;
                sh.note = note;
                next_fetch = now + interval as i64;
            }

            unsafe { PostMessageW(hwnd as _, msg, 0, 0) };

            request = match rx.recv_timeout(POLL) {
                Ok(wake) => Some(wake),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            };
        }
    });
    tx
}

/// WSL から両方を取得して `Shared` に入れる。問題があればその説明を返す。
fn fetch_wsl(shared: &Mutex<Shared>, distro: Option<&str>, wake: bool, now: i64) -> Option<String> {
    let Some(distro) = distro.map(str::to_string).or_else(fetch::default_distro) else {
        return Some("WSL のディストリビューションが見つからない".into());
    };
    if !wake && !fetch::running_distros().iter().any(|d| d.eq_ignore_ascii_case(&distro)) {
        return Some("WSL 停止中".into());
    }
    let out = match fetch::run(&distro, FETCH_TIMEOUT) {
        Ok(o) => o,
        Err(e) => return Some(e),
    };
    let sec = parse::sections(&out);
    let mut errs = Vec::new();
    match sec.get("agy").map(|t| parse::agy(t, now)) {
        Some(Ok(v)) => shared.lock().unwrap().agy = v,
        Some(Err(e)) => errs.push(e),
        None => errs.push("agy: 出力なし".into()),
    }
    match sec.get("claude").map(|t| parse::claude_control(t, now)) {
        Some(Ok(v)) => shared.lock().unwrap().claude_api = v,
        Some(Err(e)) => errs.push(e),
        None => errs.push("claude: 出力なし".into()),
    }
    if errs.is_empty() {
        None
    } else {
        Some(errs.join(" / "))
    }
}
