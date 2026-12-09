//! 枠ごとの判定。副作用のない関数だけを置く。

pub const LEN_5H: i64 = 5 * 3600;
pub const LEN_7D: i64 = 7 * 24 * 3600;

/// リセット時刻の差がこれ未満なら同じ枠とみなす。
/// 取得元によってリセット時刻の丸め方が違う（秒未満の有無など）のを吸収する。
const SAME_WINDOW_TOL: i64 = 1800;

/// この使用率以上は使い切りとみなし、経過に関係なく使いすぎにする。
const EXHAUSTED: f64 = 0.995;

/// ある枠について、取得元から得た一回分の値。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// 使用率 0..1
    pub used: f64,
    /// リセット時刻（Unix秒）。0 は枠が未開始。
    pub reset_at: i64,
    /// この値を取得した時刻（Unix秒）
    pub fetched_at: i64,
}

impl Sample {
    /// 枠が未開始であることが分かっている値
    pub fn idle(fetched_at: i64) -> Self {
        Sample { used: 0.0, reset_at: 0, fetched_at }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Phase {
    /// まだ一度も取得できていない
    NoData,
    /// 枠が未開始、またはリセット時刻を過ぎた
    Idle,
    /// 枠が進行中
    Active,
}

/// 1枠ぶんの表示内容。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub phase: Phase,
    /// 使用率 0..1
    pub used: f64,
    /// 枠の経過率 0..1
    pub elapsed: f64,
    pub over: bool,
    /// データが古い
    pub stale: bool,
    pub reset_at: i64,
    /// リセットまでの秒数
    pub remaining: i64,
}

impl Bar {
    fn empty(phase: Phase, stale: bool) -> Self {
        Bar { phase, used: 0.0, elapsed: 0.0, over: false, stale, reset_at: 0, remaining: 0 }
    }
}

/// 1枠を判定する。`len` は枠の長さ（秒）、`margin` は使いすぎとみなすまでの余裕。
///
/// 枠の開始からの平均ペースによる線形予測で、直近の勢いは見ない。
pub fn evaluate(s: Option<Sample>, len: i64, now: i64, margin: f64, stale_after: i64) -> Bar {
    let Some(s) = s else { return Bar::empty(Phase::NoData, false) };
    let stale = now - s.fetched_at > stale_after;
    if s.reset_at <= now {
        return Bar::empty(Phase::Idle, stale);
    }
    let remaining = s.reset_at - now;
    let elapsed = (1.0 - remaining as f64 / len as f64).clamp(0.0, 1.0);
    let used = s.used.clamp(0.0, 1.0);
    let over = used >= EXHAUSTED || used > elapsed + margin;
    Bar { phase: Phase::Active, used, elapsed, over, stale, reset_at: s.reset_at, remaining }
}

/// 同じ枠について複数の取得元の値から一つを選ぶ。
///
/// 進行中の枠を優先し、リセット時刻が新しいものを採る。同じ枠どうしなら使用率が高いほうを採る
/// （枠の中で使用率は減らないので、高いほうが新しい）。取得時刻は新しいほうを引き継ぐ。
pub fn merge(cands: &[Option<Sample>], now: i64) -> Option<Sample> {
    cands.iter().flatten().copied().reduce(|a, b| pick(a, b, now))
}

fn pick(a: Sample, b: Sample, now: i64) -> Sample {
    match (a.reset_at > now, b.reset_at > now) {
        (true, false) => a,
        (false, true) => b,
        (false, false) => {
            if b.fetched_at > a.fetched_at {
                b
            } else {
                a
            }
        }
        (true, true) => {
            if (a.reset_at - b.reset_at).abs() < SAME_WINDOW_TOL {
                let base = if b.used > a.used { b } else { a };
                Sample { fetched_at: a.fetched_at.max(b.fetched_at), ..base }
            } else if b.reset_at > a.reset_at {
                b
            } else {
                a
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const M: f64 = 0.05;
    const ST: i64 = 900;

    fn s(used: f64, reset_in: i64) -> Option<Sample> {
        Some(Sample { used, reset_at: NOW + reset_in, fetched_at: NOW })
    }

    #[test]
    fn no_data() {
        let b = evaluate(None, LEN_5H, NOW, M, ST);
        assert_eq!(b.phase, Phase::NoData);
        assert!(!b.over);
    }

    #[test]
    fn not_started() {
        let b = evaluate(Some(Sample::idle(NOW)), LEN_5H, NOW, M, ST);
        assert_eq!(b.phase, Phase::Idle);
        assert_eq!(b.used, 0.0);
        assert!(!b.over && !b.stale);
    }

    #[test]
    fn expired() {
        // リセット時刻を過ぎた枠は、使用率が残っていても空にする
        let b = evaluate(s(0.8, -1), LEN_5H, NOW, M, ST);
        assert_eq!(b.phase, Phase::Idle);
        assert_eq!(b.used, 0.0);
        assert!(!b.over);
        let b = evaluate(s(0.8, 0), LEN_5H, NOW, M, ST);
        assert_eq!(b.phase, Phase::Idle);
    }

    #[test]
    fn just_started_within_margin() {
        // 開始1分で3%使っても、余裕があるので赤にしない
        let b = evaluate(s(0.03, LEN_5H - 60), LEN_5H, NOW, M, ST);
        assert_eq!(b.phase, Phase::Active);
        assert!(b.elapsed < 0.01);
        assert!(!b.over);
    }

    #[test]
    fn just_started_over() {
        let b = evaluate(s(0.10, LEN_5H - 60), LEN_5H, NOW, M, ST);
        assert!(b.over);
    }

    #[test]
    fn on_pace_and_over() {
        let half = LEN_5H / 2;
        assert!(!evaluate(s(0.50, half), LEN_5H, NOW, M, ST).over);
        assert!(!evaluate(s(0.549, half), LEN_5H, NOW, M, ST).over);
        assert!(evaluate(s(0.56, half), LEN_5H, NOW, M, ST).over);
        let b = evaluate(s(0.5, half), LEN_5H, NOW, M, ST);
        assert!((b.elapsed - 0.5).abs() < 1e-9);
        assert_eq!(b.remaining, half);
    }

    #[test]
    fn exhausted() {
        // 終わり際でも使い切っていれば赤
        let b = evaluate(s(1.0, 300), LEN_5H, NOW, M, ST);
        assert!(b.elapsed > 0.98);
        assert!(b.over);
        // 終わり際に96%は赤にしない
        assert!(!evaluate(s(0.96, 300), LEN_5H, NOW, M, ST).over);
    }

    #[test]
    fn weekly() {
        // 7日枠の3日目（経過約43%）で40%なら問題なし、60%なら使いすぎ
        let left = LEN_7D - 3 * 86400;
        assert!(!evaluate(s(0.40, left), LEN_7D, NOW, M, ST).over);
        assert!(evaluate(s(0.60, left), LEN_7D, NOW, M, ST).over);
    }

    #[test]
    fn clamps() {
        // リセットが枠の長さより先（データの不整合）なら経過0
        let b = evaluate(s(1.7, LEN_5H * 2), LEN_5H, NOW, M, ST);
        assert_eq!(b.elapsed, 0.0);
        assert_eq!(b.used, 1.0);
        let b = evaluate(s(-0.2, 100), LEN_5H, NOW, M, ST);
        assert_eq!(b.used, 0.0);
    }

    #[test]
    fn stale() {
        let old = Some(Sample { used: 0.2, reset_at: NOW + 3600, fetched_at: NOW - ST - 1 });
        assert!(evaluate(old, LEN_5H, NOW, M, ST).stale);
        let fresh = Some(Sample { used: 0.2, reset_at: NOW + 3600, fetched_at: NOW - ST });
        assert!(!evaluate(fresh, LEN_5H, NOW, M, ST).stale);
        let idle_old = Some(Sample::idle(NOW - ST - 1));
        assert!(evaluate(idle_old, LEN_5H, NOW, M, ST).stale);
    }

    #[test]
    fn merge_same_window_takes_higher_usage_and_newer_time() {
        let api = Sample { used: 0.40, reset_at: NOW + 3600, fetched_at: NOW - 200 };
        let sl = Sample { used: 0.42, reset_at: NOW + 3600 - 1, fetched_at: NOW - 10 };
        assert_eq!(merge(&[Some(api), Some(sl)], NOW), Some(sl));
        // 古いセッションの低い値では上書きしない。取得時刻は新しいほうを引き継ぐ
        let old_sl = Sample { used: 0.30, reset_at: NOW + 3600, fetched_at: NOW };
        let m = merge(&[Some(api), Some(old_sl)], NOW).unwrap();
        assert_eq!(m.used, 0.40);
        assert_eq!(m.fetched_at, NOW);
    }

    #[test]
    fn merge_prefers_newer_window() {
        let prev = Sample { used: 0.9, reset_at: NOW + 100, fetched_at: NOW };
        let next = Sample { used: 0.1, reset_at: NOW + 5 * 3600, fetched_at: NOW - 50 };
        assert_eq!(merge(&[Some(prev), Some(next)], NOW), Some(next));
        assert_eq!(merge(&[Some(next), Some(prev)], NOW), Some(next));
    }

    #[test]
    fn merge_prefers_active_over_expired_or_idle() {
        let expired = Sample { used: 0.9, reset_at: NOW - 10, fetched_at: NOW };
        let active = Sample { used: 0.1, reset_at: NOW + 100, fetched_at: NOW - 500 };
        assert_eq!(merge(&[Some(expired), Some(active)], NOW), Some(active));
        assert_eq!(merge(&[Some(Sample::idle(NOW)), Some(active)], NOW), Some(active));
        // どちらも進行中でなければ新しく取得したほう
        let old_expired = Sample { fetched_at: NOW - 100, ..expired };
        let idle = Sample::idle(NOW);
        assert_eq!(merge(&[Some(old_expired), Some(idle)], NOW), Some(idle));
        assert_eq!(merge(&[Some(idle), Some(old_expired)], NOW), Some(idle));
    }

    #[test]
    fn merge_handles_missing() {
        assert_eq!(merge(&[None, None], NOW), None);
        let a = Sample { used: 0.1, reset_at: NOW + 100, fetched_at: NOW };
        assert_eq!(merge(&[None, Some(a)], NOW), Some(a));
    }
}
