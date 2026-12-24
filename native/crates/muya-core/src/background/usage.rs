//! What is left of the plans behind background work, for the Agents page: the 5-hour and weekly limits. Claude's come from the
//! status line of the Claude sessions in Muya; ChatGPT's are asked from the installed Codex, because OpenAI offers Pi's kind of
//! sign-in no such question. Both are only numbers and times: nothing that names the account is passed on.
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// An older report of a Claude session says too little about now.
const CLAUDE_FRESH_SECS: u64 = 3600;
/// Asking Codex starts a process, and the page asks each time it opens.
const KEEP: Duration = Duration::from_secs(60);

/// `{claude, chatgpt}`: each a list of `{minutes, used, resetsAt}`, or null when not known. Codex is asked only if `chatgpt`.
pub fn usage(chatgpt: bool) -> Value {
    static LAST: Mutex<Option<(Instant, Option<Value>)>> = Mutex::new(None);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let plan = chatgpt.then(|| {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_ref().is_none_or(|(at, _)| at.elapsed() > KEEP) {
            *last = Some((Instant::now(), crate::codex::request("account/rateLimits/read", Value::Null).ok()));
        }
        last.as_ref().and_then(|(_, v)| chatgpt_from(v.as_ref()?, now))
    });
    json!({ "claude": claude_from(&crate::statusline::all_status(), now), "chatgpt": plan.flatten() })
}

/// One limit, unless it is past its reset: then the number is about a window that is over.
fn window(minutes: Option<u64>, used: &Value, resets: &Value, now: u64) -> Option<Value> {
    let (minutes, used, resets) = (minutes?, used.as_f64()?, resets.as_u64()?);
    (resets > now).then(|| json!({ "minutes": minutes, "used": used, "resetsAt": resets }))
}

pub fn chatgpt_from(reply: &Value, now: u64) -> Option<Value> {
    let l = &reply["rateLimits"];
    known([&l["primary"], &l["secondary"]].into_iter().filter_map(|w| window(w["windowDurationMins"].as_u64(), &w["usedPercent"], &w["resetsAt"], now)).collect())
}

/// From the newest status-line report that has limits: `files` = (report, file time in unix seconds).
pub fn claude_from(files: &[(Value, u64)], now: u64) -> Option<Value> {
    let (v, at) = files.iter().filter(|(v, _)| v["rate_limits"].is_object()).max_by_key(|(_, at)| *at)?;
    if now.saturating_sub(*at) > CLAUDE_FRESH_SECS {
        return None;
    }
    let l = &v["rate_limits"];
    known([(300, &l["five_hour"]), (10080, &l["seven_day"])].into_iter().filter_map(|(m, w)| window(Some(m), &w["used_percentage"], &w["resets_at"], now)).collect())
}

fn known(windows: Vec<Value>) -> Option<Value> {
    (!windows.is_empty()).then(|| Value::Array(windows))
}
