//! ログイン時の自動起動。スタートアップフォルダにショートカット（usage-bars.lnk）を置く。
//!
//! ショートカットはフォルダを開けば目で確かめられるので、HKCU の Run キーより扱いやすい。
//! 以前の版は Run キーに書いていたので、切り替えるときにその値を消す。
//!
//! 注意: MSIX パッケージのアプリ（Claude デスクトップなど）の中から起動したこの exe では、
//! AppData や HKCU への書き込みがパッケージ専用の場所に振り替えられ、Explorer から見えないことがある。

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::ptr::null_mut;

use windows_sys::Win32::System::Registry::{RegDeleteKeyValueW, RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// 以前の版が使っていた Run キーの値
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "usage-bars";

fn link_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\Startup\usage-bars.lnk"))
}

/// スタートアップフォルダにショートカットがあるか
pub fn enabled() -> bool {
    link_path().is_some_and(|p| p.exists())
}

/// 自動起動を切り替える。失敗したらその説明を返す。
pub fn set(on: bool) -> Result<(), String> {
    remove_legacy_run_value();
    let link = link_path().ok_or("スタートアップフォルダが分からない")?;
    if !on {
        return match std::fs::remove_file(&link) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("ショートカットを消せなかった: {e}")),
        };
    }
    let exe = std::env::current_exe().map_err(|e| format!("exe の場所が分からない: {e}"))?;
    if in_package_cache(&exe.display().to_string()) {
        return Err(format!(
            "この usage-bars は別のアプリ専用の場所から動いています:\n{}\n\n\
             このままショートカットを作ると、ログオン時に起動できなくなります。\
             エクスプローラーから exe を直接起動してから、もう一度選んでください。",
            exe.display()
        ));
    }
    let dir = exe.parent().map(|d| d.to_path_buf()).unwrap_or_default();
    // ショートカットは WScript.Shell で作る。パスは環境変数で渡し、引用符の扱いを避ける
    let script = "$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:UB_LINK); \
                  $s.TargetPath = $env:UB_EXE; $s.WorkingDirectory = $env:UB_DIR; $s.Save()";
    let status = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("UB_LINK", &link)
        .env("UB_EXE", &exe)
        .env("UB_DIR", &dir)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("powershell.exe: {e}"))?;
    if status.success() && link.exists() {
        Ok(())
    } else {
        Err("ショートカットを作れなかった".into())
    }
}

/// MSIX パッケージのアプリ（Claude デスクトップなど）の中から起動されると、AppData に置いた exe が
/// そのアプリ専用の `...\AppData\Local\Packages\<名前>\LocalCache\...` に振り替えられ、current_exe もそこを返す。
/// そこはそのアプリの外（ログオン時の Explorer）から当てにできない
fn in_package_cache(path: &str) -> bool {
    let p = path.to_lowercase().replace('/', "\\");
    p.contains("\\appdata\\local\\packages\\") && p.contains("\\localcache\\")
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 以前の版が Run キーに書いた値を消す（この exe を指しているときだけ）
fn remove_legacy_run_value() {
    let (k, n) = (wide(RUN_KEY), wide(RUN_NAME));
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe { RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, null_mut(), buf.as_mut_ptr().cast(), &mut size) };
    if rc != 0 {
        return;
    }
    let len = (size as usize / 2).saturating_sub(1).min(buf.len());
    let value = String::from_utf16_lossy(&buf[..len]).to_lowercase();
    let exe = std::env::current_exe().map(|e| e.display().to_string().to_lowercase());
    if exe.is_ok_and(|e| value.contains(&e)) {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::in_package_cache;

    #[test]
    fn detects_package_cache_paths() {
        assert!(in_package_cache(r"C:\Users\a\AppData\Local\Packages\Claude_abc\LocalCache\Local\usage-bars\usage-bars.exe"));
        assert!(in_package_cache("C:/Users/a/AppData/Local/Packages/X_1/LocalCache/Roaming/u.exe"));
        assert!(!in_package_cache(r"C:\Users\a\AppData\Local\usage-bars\usage-bars.exe"));
        assert!(!in_package_cache(r"D:\Tools\Packages\LocalCache\usage-bars.exe"));
    }
}
