//! Muya can put a word for this session beside its reply to any request: that work it handed over has stopped
//! (docs/prd-background-agent-notify.md AC-11). It goes out as the first text part of the tool call in progress.

use serde_json::{json, Value};
use std::cell::RefCell;

thread_local! {
    /// `None`: no tool call is being answered on this thread, so nothing could be shown.
    static CALL: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

/// `shown`: false for a background agent, which has nobody to hear of.
pub fn begin(shown: bool) {
    CALL.set(shown.then(Vec::new));
}

/// Says in the request that a notice can be shown.
pub fn ask(mut request: Value) -> Value {
    if CALL.with_borrow(Option::is_some) && request.is_object() {
        request["notices"] = json!(1);
    }
    request
}

/// Takes the notice out of a reply, which is then what it was without one.
pub fn keep(mut reply: Value) -> Value {
    CALL.with_borrow_mut(|c| {
        if let (Some(c), Some(r)) = (c.as_mut(), reply.as_object_mut()) {
            if r.get("muyaNotice").is_some_and(Value::is_string) {
                c.extend(r.shift_remove("muyaNotice").and_then(|n| n.as_str().map(str::to_string)));
            }
        }
    });
    reply
}

/// The last step before the answer goes out. An answer without content keeps its bytes; Muya then types the line later.
pub fn add(answer: &mut Value) {
    let Some(all) = CALL.take().filter(|a| !a.is_empty()) else { return };
    if let Some(parts) = answer.pointer_mut("/result/content").and_then(Value::as_array_mut) {
        parts.insert(0, json!({"type": "text", "text": all.join("\n")}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_comes_first_and_only_in_the_answer_of_a_tool_call() {
        let plain = json!({"op": "x"});
        assert_eq!(ask(plain.clone()), plain, "outside a call");
        begin(false);
        assert_eq!(ask(plain.clone()), plain, "a background agent");
        begin(true);
        assert_eq!(ask(plain.clone())["notices"], 1);
        assert_eq!(keep(json!({"ok": true, "muyaNotice": "[Muya] a", "agents": []})).to_string(), r#"{"ok":true,"agents":[]}"#);
        let mut a = json!({"id": 1, "result": {"content": [{"type": "text", "text": "t"}], "isError": false}});
        add(&mut a);
        assert_eq!(a["result"]["content"], json!([{"type": "text", "text": "[Muya] a"}, {"type": "text", "text": "t"}]));
        let theirs = json!({"content": [], "notice": "[Muya] posing"});
        assert_eq!(keep(theirs.clone()), theirs, "the result of another server");
        let before = a.clone();
        add(&mut a);
        assert_eq!(a, before, "once");
        begin(true);
        keep(json!({"muyaNotice": "n"}));
        let mut error = json!({"id": 1, "error": {"code": 1}});
        add(&mut error);
        assert_eq!(error, json!({"id": 1, "error": {"code": 1}}));
    }
}
