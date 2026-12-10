//! 「画面OFF」。電源設定の「ディスプレイの電源を切る」時間を一時的に短くし、Windows 自身に画面を消させる。
//!
//! WM_SYSCOMMAND / SC_MONITORPOWER でモニターを直接切ると、Windows の電源管理は画面が点いたままだと扱う。
//! DisplayPort のモニターではしばらくしてモニターだけが起き、バックライトが点いた黒い画面になった
//! （Kernel-Power のイベント 566 に消灯の記録が残らないことで確認）。無操作タイムアウトと同じ経路なら、この食い違いが起きない。

use std::ptr::null_mut;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{LocalFree, HWND, LPARAM};
use windows_sys::Win32::System::Power::{
    PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex, PowerSetActiveScheme, PowerWriteACValueIndex,
    PowerWriteDCValueIndex, RegisterPowerSettingNotification, POWERBROADCAST_SETTING,
};

/// 画面OFF のあいだだけ使う「ディスプレイの電源を切る」時間（秒）
pub const SHORT_TIMEOUT: u32 = 2;

const GUID_VIDEO_SUBGROUP: GUID = GUID::from_u128(0x7516b95f_f776_4464_8c53_06167f40cc99);
const GUID_VIDEO_POWERDOWN_TIMEOUT: GUID = GUID::from_u128(0x3c0bc021_c8a8_4e07_a973_6b14cbcb2b7e);
const GUID_CONSOLE_DISPLAY_STATE: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);

/// 画面の状態（GUID_CONSOLE_DISPLAY_STATE の値）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    Off,
    On,
    Dimmed,
}

fn active_scheme() -> Option<GUID> {
    let mut p: *mut GUID = null_mut();
    unsafe {
        if PowerGetActiveScheme(null_mut(), &mut p) != 0 || p.is_null() {
            return None;
        }
        let g = *p;
        LocalFree(p as _);
        Some(g)
    }
}

/// いまの「ディスプレイの電源を切る」時間（電源接続時, バッテリー時）
pub fn read_timeout() -> Option<(u32, u32)> {
    let s = active_scheme()?;
    let (mut ac, mut dc) = (0u32, 0u32);
    unsafe {
        if PowerReadACValueIndex(null_mut(), &s, &GUID_VIDEO_SUBGROUP, &GUID_VIDEO_POWERDOWN_TIMEOUT, &mut ac) != 0 {
            return None;
        }
        if PowerReadDCValueIndex(null_mut(), &s, &GUID_VIDEO_SUBGROUP, &GUID_VIDEO_POWERDOWN_TIMEOUT, &mut dc) != 0 {
            return None;
        }
    }
    Some((ac, dc))
}

/// 「ディスプレイの電源を切る」時間を書いて、すぐ反映する
pub fn write_timeout(ac: u32, dc: u32) -> bool {
    let Some(s) = active_scheme() else { return false };
    unsafe {
        PowerWriteACValueIndex(null_mut(), &s, &GUID_VIDEO_SUBGROUP, &GUID_VIDEO_POWERDOWN_TIMEOUT, ac) == 0
            && PowerWriteDCValueIndex(null_mut(), &s, &GUID_VIDEO_SUBGROUP, &GUID_VIDEO_POWERDOWN_TIMEOUT, dc) == 0
            && PowerSetActiveScheme(null_mut(), &s) == 0
    }
}

/// 画面の状態の変化を WM_POWERBROADCAST（PBT_POWERSETTINGCHANGE）で受け取る
pub fn register(hwnd: HWND) {
    unsafe {
        RegisterPowerSettingNotification(hwnd, &GUID_CONSOLE_DISPLAY_STATE, 0);
    }
}

/// PBT_POWERSETTINGCHANGE の lParam から画面の状態を読む
pub unsafe fn display_state(lp: LPARAM) -> Option<Display> {
    if lp == 0 {
        return None;
    }
    let s = &*(lp as *const POWERBROADCAST_SETTING);
    let g = s.PowerSetting;
    let target = GUID_CONSOLE_DISPLAY_STATE;
    if (g.data1, g.data2, g.data3, g.data4) != (target.data1, target.data2, target.data3, target.data4) || s.DataLength < 4 {
        return None;
    }
    let v = std::ptr::read_unaligned(s.Data.as_ptr() as *const u32);
    match v {
        0 => Some(Display::Off),
        1 => Some(Display::On),
        2 => Some(Display::Dimmed),
        _ => None,
    }
}
