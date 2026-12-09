//! 取得元ごとの JSON を `Sample` にする。

use crate::model::Sample;
use crate::timefmt::parse_iso8601;
use serde_json::Value;
use std::collections::HashMap;

/// [5h 枠, 7d 枠]
pub type Pair = [Option<Sample>; 2];

/// 2000年より前のリセット時刻（agy は未開始の枠を 1970-01-01 で返す）は未開始として 0 にそろえる。
fn norm_reset(t: i64) -> i64 {
    if t < 946_684_800 {
        0
    } else {
        t
    }
}

fn reset_of(v: &Value) -> i64 {
    let t = match v {
        Value::String(s) => parse_iso8601(s),
        Value::Number(n) => n.as_f64().map(|x| x as i64),
        _ => None,
    };
    t.map_or(0, norm_reset)
}

/// WSL 側スクリプトの出力を `@@名前` の行で区切る。
pub fn sections(out: &str) -> HashMap<&str, String> {
    let mut map: HashMap<&str, String> = HashMap::new();
    let mut cur: Option<&str> = None;
    for line in out.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(name) = line.strip_prefix("@@") {
            cur = Some(name.trim());
            map.entry(name.trim()).or_default();
        } else if let Some(c) = cur {
            let e = map.entry(c).or_default();
            e.push_str(line);
            e.push('\n');
        }
    }
    map
}

/// `agy -p "/usage" --output-format json` の出力。Gemini の 5h と週の枠だけを取る。
pub fn agy(text: &str, now: i64) -> Result<Pair, String> {
    let (Some(a), Some(b)) = (text.find('{'), text.rfind('}')) else {
        return Err("agy: 出力が空".into());
    };
    let v: Value = serde_json::from_str(&text[a..=b]).map_err(|e| format!("agy: JSON {e}"))?;
    if let Some(st) = v["status"].as_str() {
        if st != "SUCCESS" {
            return Err(format!("agy: status {st}"));
        }
    }
    let groups = v["command"]["data"]["groups"].as_array().ok_or("agy: groups がない")?;
    let mut out: Pair = [None, None];
    for g in groups {
        let gemini = g["name"].as_str().is_some_and(|n| n.to_ascii_lowercase().contains("gemini"));
        for bk in g["buckets"].as_array().into_iter().flatten() {
            let id = bk["id"].as_str().unwrap_or("");
            let win = bk["window"].as_str().unwrap_or("");
            let idx = if id == "gemini-5h" || (gemini && win == "5h") {
                0
            } else if id == "gemini-weekly" || (gemini && win == "weekly") {
                1
            } else {
                continue;
            };
            let Some(rf) = bk["remaining_fraction"].as_f64() else { continue };
            out[idx] = Some(Sample {
                used: (1.0 - rf).clamp(0.0, 1.0),
                reset_at: reset_of(&bk["reset_time"]),
                fetched_at: now,
            });
        }
    }
    if out.iter().all(Option::is_none) {
        return Err("agy: Gemini の枠がない".into());
    }
    Ok(out)
}

/// `claude -p --input-format stream-json` に送った `get_usage` 制御リクエストの応答。
pub fn claude_control(text: &str, now: i64) -> Result<Pair, String> {
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v["type"] != "control_response" {
            continue;
        }
        let resp = &v["response"];
        if resp["subtype"] != "success" {
            return Err(format!("claude: {}", resp["error"].as_str().unwrap_or("get_usage 失敗")));
        }
        let r = &resp["response"];
        if r["rate_limits_available"] == false {
            return Err("claude: rate_limits_available が false".into());
        }
        let rl = &r["rate_limits"];
        if !rl.is_object() {
            return Err("claude: rate_limits がない".into());
        }
        let one = |w: &Value| -> Option<Sample> {
            if w.is_null() {
                return Some(Sample::idle(now));
            }
            let pct = w["utilization_precise"].as_f64().or_else(|| w["utilization"].as_f64())?;
            Some(Sample { used: (pct / 100.0).clamp(0.0, 1.0), reset_at: reset_of(&w["resets_at"]), fetched_at: now })
        };
        return Ok([one(&rl["five_hour"]), one(&rl["seven_day"])]);
    }
    Err("claude: control_response がない".into())
}

/// statusline スクリプト（wsl/usage-bars-statusline.py）が書くファイル。
pub fn statusline_file(text: &str) -> Result<Pair, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("statusline: JSON {e}"))?;
    let one = |w: &Value| -> Option<Sample> {
        let pct = w["used_percentage"].as_f64()?;
        let seen = w["seen_at"].as_f64()? as i64;
        Some(Sample { used: (pct / 100.0).clamp(0.0, 1.0), reset_at: reset_of(&w["resets_at"]), fetched_at: seen })
    };
    Ok([one(&v["five_hour"]), one(&v["seven_day"])])
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_700_000;

    #[test]
    fn agy_real_output() {
        let t = include_str!("../testdata/agy_usage.json");
        let [h5, wk] = agy(t, NOW).unwrap();
        let h5 = h5.unwrap();
        let wk = wk.unwrap();
        assert!((h5.used - (1.0 - 0.5118206739425659)).abs() < 1e-9);
        assert_eq!(h5.reset_at, parse_iso8601("2026-12-08T07:56:49Z").unwrap());
        assert!((wk.used - (1.0 - 0.8779551982879639)).abs() < 1e-9);
        assert_eq!(wk.reset_at, parse_iso8601("2026-12-15T02:56:49Z").unwrap());
        assert_eq!(h5.fetched_at, NOW);
    }

    #[test]
    fn agy_not_started_is_zero_reset() {
        let t = r#"{"status":"SUCCESS","command":{"data":{"groups":[{"name":"Gemini Models","buckets":[
            {"id":"gemini-weekly","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"},
            {"id":"gemini-5h","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}"#;
        let [h5, wk] = agy(t, NOW).unwrap();
        assert_eq!(h5, Some(Sample::idle(NOW)));
        assert_eq!(wk, Some(Sample::idle(NOW)));
    }

    #[test]
    fn agy_ignores_claude_gpt_group() {
        let t = r#"{"command":{"data":{"groups":[{"name":"Claude and GPT models","buckets":[
            {"id":"3p-5h","window":"5h","remaining_fraction":0.1,"reset_time":"2026-12-08T07:56:49Z"}]}]}}}"#;
        assert!(agy(t, NOW).is_err());
    }

    #[test]
    fn agy_errors() {
        assert!(agy("", NOW).is_err());
        assert!(agy("{\"status\":\"ERROR\"}", NOW).is_err());
        assert!(agy("{broken", NOW).is_err());
    }

    #[test]
    fn claude_real_output() {
        let t = include_str!("../testdata/claude_get_usage.jsonl");
        let [h5, wk] = claude_control(t, NOW).unwrap();
        let h5 = h5.unwrap();
        let wk = wk.unwrap();
        assert!((h5.used - 0.047).abs() < 1e-9);
        assert_eq!(h5.reset_at, parse_iso8601("2026-12-08T07:59:59Z").unwrap());
        assert!((wk.used - 0.906).abs() < 1e-9);
        assert_eq!(wk.reset_at, parse_iso8601("2026-12-09T02:59:59Z").unwrap());
    }

    #[test]
    fn claude_variants() {
        let t = r#"{"type":"system","subtype":"init"}
{"type":"control_response","response":{"subtype":"success","request_id":"x","response":{"rate_limits_available":true,"rate_limits":{"five_hour":null,"seven_day":{"utilization":12,"resets_at":"2026-12-09T03:00:00Z"}}}}}"#;
        let [h5, wk] = claude_control(t, NOW).unwrap();
        assert_eq!(h5, Some(Sample::idle(NOW)));
        assert!((wk.unwrap().used - 0.12).abs() < 1e-9);

        let unavailable = r#"{"type":"control_response","response":{"subtype":"success","response":{"rate_limits_available":false,"rate_limits":null}}}"#;
        assert!(claude_control(unavailable, NOW).is_err());
        let error = r#"{"type":"control_response","response":{"subtype":"error","error":"get_usage is not supported in this context"}}"#;
        assert!(claude_control(error, NOW).unwrap_err().contains("not supported"));
        assert!(claude_control("", NOW).is_err());
    }

    #[test]
    fn statusline_written_file() {
        let t = r#"{"five_hour":{"used_percentage":5,"resets_at":1796716800,"seen_at":1796700000},"seven_day":{"used_percentage":91,"resets_at":1796785200,"seen_at":1796699000}}"#;
        let [h5, wk] = statusline_file(t).unwrap();
        assert_eq!(h5, Some(Sample { used: 0.05, reset_at: 1796716800, fetched_at: 1796700000 }));
        assert_eq!(wk.unwrap().fetched_at, 1796699000);
        let [h5, wk] = statusline_file(r#"{"seven_day":{"used_percentage":91,"resets_at":1796785200,"seen_at":1}}"#).unwrap();
        assert_eq!(h5, None);
        assert!(wk.is_some());
    }

    #[test]
    fn split_sections() {
        let out = "profile noise\n@@agy\n{\"a\":1}\n\n@@claude\nline1\nline2\n@@end\n";
        let m = sections(out);
        assert_eq!(m["agy"].trim(), "{\"a\":1}");
        assert_eq!(m["claude"], "line1\nline2\n");
        assert_eq!(m["end"], "");
        let m = sections("@@agy\n@@claude\nx\n");
        assert_eq!(m["agy"], "");
        assert_eq!(m["claude"], "x\n");
    }
}
