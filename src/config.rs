//! 設定ファイル `%LOCALAPPDATA%\usage-bars\config.txt`（`キー=値` の行）。

use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Config {
    /// ウィンドウ位置（物理ピクセル）。None なら作業領域の右下
    pub pos: Option<(i32, i32)>,
    pub topmost: bool,
    pub visible: bool,
    /// WSL から取得する間隔（秒）
    pub interval: u64,
    /// 使いすぎとみなすまでの余裕（0..1）
    pub margin: f64,
    /// 空なら既定のディストリビューション
    pub distro: Option<String>,
    /// ウィンドウの不透明度 0..255
    pub alpha: u8,
    /// 画面OFF の途中なら、元の「ディスプレイの電源を切る」時間（電源接続時, バッテリー時）。
    /// アプリが途中で落ちても、次の起動で戻せるよう保存しておく
    pub restore_timeout: Option<(u32, u32)>,
}

impl Default for Config {
    fn default() -> Self {
        Config { pos: None, topmost: true, visible: true, interval: 300, margin: 0.05, distro: None, alpha: 255, restore_timeout: None }
    }
}

pub fn dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("usage-bars")
}

fn path() -> PathBuf {
    dir().join("config.txt")
}

pub fn load() -> Config {
    let text = std::fs::read_to_string(path()).unwrap_or_default();
    parse(&text)
}

pub fn parse(text: &str) -> Config {
    let mut c = Config::default();
    let (mut x, mut y) = (None, None);
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim();
        match k.trim() {
            "x" => x = v.parse().ok(),
            "y" => y = v.parse().ok(),
            "topmost" => c.topmost = v != "0",
            "visible" => c.visible = v != "0",
            "interval" => c.interval = v.parse().map_or(c.interval, |n: u64| n.max(60)),
            "margin" => c.margin = v.parse().map_or(c.margin, |m: f64| m.clamp(0.0, 0.5)),
            "distro" => c.distro = Some(v.to_string()).filter(|s| !s.is_empty()),
            "alpha" => c.alpha = v.parse().map_or(c.alpha, |a: u8| a.max(64)),
            "restore_timeout" => {
                c.restore_timeout = v.split_once(',').and_then(|(a, d)| Some((a.trim().parse().ok()?, d.trim().parse().ok()?)))
            }
            _ => {}
        }
    }
    if let (Some(x), Some(y)) = (x, y) {
        c.pos = Some((x, y));
    }
    c
}

pub fn save(c: &Config) {
    let mut s = String::new();
    if let Some((x, y)) = c.pos {
        s += &format!("x={x}\ny={y}\n");
    }
    s += &format!(
        "topmost={}\nvisible={}\ninterval={}\nmargin={}\ndistro={}\nalpha={}\n",
        c.topmost as u8,
        c.visible as u8,
        c.interval,
        c.margin,
        c.distro.as_deref().unwrap_or(""),
        c.alpha
    );
    if let Some((ac, dc)) = c.restore_timeout {
        s += &format!("restore_timeout={ac},{dc}\n");
    }
    let _ = std::fs::create_dir_all(dir());
    let _ = std::fs::write(path(), s);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_values() {
        let c = parse("x=-1200\ny=40\ntopmost=0\nvisible=1\ninterval=600\nmargin=0.1\ndistro=Ubuntu\nalpha=200\n");
        assert_eq!(c.pos, Some((-1200, 40)));
        assert!(!c.topmost && c.visible);
        assert_eq!(c.interval, 600);
        assert_eq!(c.margin, 0.1);
        assert_eq!(c.distro.as_deref(), Some("Ubuntu"));
        assert_eq!(c.alpha, 200);
    }

    #[test]
    fn restore_timeout_roundtrip() {
        assert_eq!(parse("restore_timeout=1800,180\n").restore_timeout, Some((1800, 180)));
        assert_eq!(parse("restore_timeout=bad\n").restore_timeout, None);
        assert_eq!(parse("").restore_timeout, None);
    }

    #[test]
    fn defaults_and_bounds() {
        let c = parse("x=10\ninterval=5\nmargin=3\ndistro=\nbogus\n");
        assert_eq!(c.pos, None);
        assert_eq!(c.interval, 60);
        assert_eq!(c.margin, 0.5);
        assert_eq!(c.distro, None);
        assert!(c.topmost);
    }
}
