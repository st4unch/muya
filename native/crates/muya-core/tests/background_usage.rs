//! What is left of the plans behind background work: from Codex's answer and from what Claude's status line reported.
use muya_core::background::usage::{chatgpt_from, claude_from};
use serde_json::json;

#[test]
fn only_the_numbers_of_the_chatgpt_plan_are_kept() {
    let v = json!({"accountId": "secret", "rateLimits": {"planType": "plus", "primary": {"usedPercent": 99, "windowDurationMins": 300, "resetsAt": 2000}, "secondary": {"usedPercent": 89, "windowDurationMins": 10080, "resetsAt": 9000}}});
    assert_eq!(chatgpt_from(&v, 1000), Some(json!([{"minutes": 300, "used": 99.0, "resetsAt": 2000}, {"minutes": 10080, "used": 89.0, "resetsAt": 9000}])));
    assert_eq!(chatgpt_from(&v, 2000), Some(json!([{"minutes": 10080, "used": 89.0, "resetsAt": 9000}])), "a window past its reset says nothing");
    assert_eq!(chatgpt_from(&json!({"rateLimits": {"primary": null, "secondary": null}}), 1000), None);
    assert_eq!(chatgpt_from(&json!({}), 1000), None);
}

#[test]
fn claude_uses_the_newest_report_unless_it_is_old() {
    let r = |used: f64| json!({"rate_limits": {"five_hour": {"used_percentage": used, "resets_at": 9000}, "seven_day": {"used_percentage": 10.0, "resets_at": 90000}}});
    let files = vec![(r(5.0), 4000), (r(98.6), 4900), (json!({"cwd": "/x"}), 4990)];
    assert_eq!(claude_from(&files, 5000), Some(json!([{"minutes": 300, "used": 98.6, "resetsAt": 9000}, {"minutes": 10080, "used": 10.0, "resetsAt": 90000}])));
    assert_eq!(claude_from(&files, 4900 + 3601), None, "more than an hour old");
    assert_eq!(claude_from(&[], 5000), None);
}

#[test]
#[ignore = "asks the installed Codex"]
fn the_real_codex_reports_the_plan() {
    let v = muya_core::background::usage::usage(true);
    println!("{v}");
    assert!(v["chatgpt"][0]["used"].is_number(), "{v}");
}
