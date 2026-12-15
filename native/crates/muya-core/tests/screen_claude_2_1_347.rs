//! Claude Code 2.1.347 permission prompt, captured from a real `claude` PTY (rendered with
//! pyte, 140 cols). The footer changed from "Esc to cancel · Tab to amend" to lower-case
//! "tab to amend · ctrl+x r to report unwanted prompt · esc to cancel"; the parser required
//! the capitalised text, so no prompt was seen and auto-allow never fired.
use muya_core::screen::{parse_claude_screen, PermissionKind};

#[test]
fn the_2_1_347_prompt_with_a_lower_case_footer_is_seen() {
    let sep = "─".repeat(130);
    let dash = "╌".repeat(130);
    let screen = format!(
        "❯ Run this bash command: touch x.txt\n  ⎿  $ touch x.txt\n{sep}\n Bash command\n Create empty file x.txt in the working directory\n{dash}\n touch x.txt\n{dash}\n Do you want to proceed?\n ❯ 1. Yes\n   2. Yes, and always allow access to /tmp/work from this project\n   3. Yes, and switch to auto mode · auto mode handles these prompts for you\n   4. No\n\n tab to amend · ctrl+x r to report unwanted prompt · esc to cancel"
    );
    let lines: Vec<String> = screen.lines().map(str::to_owned).collect();
    let p = parse_claude_screen(&lines).permission.expect("prompt must be detected");
    assert_eq!(p.options.len(), 4);
    assert_eq!(p.options[0].kind, PermissionKind::Approve);
    assert_eq!(p.options[0].key, "1");
    assert_eq!(p.options[3].kind, PermissionKind::Deny);
    assert_eq!(p.tool, "Bash");
}
