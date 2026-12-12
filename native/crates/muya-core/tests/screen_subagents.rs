//! Background agents running while Claude's own spinner is absent: the session is still working.
use muya_core::screen::{parse_claude_screen, parse_subagents};

fn l(s: &str) -> Vec<String> {
    s.lines().map(str::to_owned).collect()
}

const FOOTER: &str = "  ⏵⏵ bypass permissions on (shift+tab to cycle)";

#[test]
fn waiting_for_background_agents_counts() {
    let s = l(&format!("✻ Waiting for 2 background agents to finish\n\n> \n{FOOTER}"));
    assert_eq!(parse_claude_screen(&s).subagents, Some(2));
}

#[test]
fn agent_tree_rows_count_but_main_does_not() {
    let s = l(&format!(
        "> \n  ● main\n  ○ general-purpose  Running tests…  1m 15s · ↓ 104.9k tokens\n  ○ general-purpose  Marking …\n{FOOTER}"
    ));
    assert_eq!(parse_subagents(&s), 2);
}

#[test]
fn finished_agents_do_not_keep_it_working() {
    let s = l(&format!(
        "> \n  ● main\n  ✓ general-purpose  Done  2m 3s · ↓ 90k tokens\n  ✓ general-purpose  Completed\n{FOOTER}"
    ));
    assert_eq!(parse_claude_screen(&s).subagents, None);
}

#[test]
fn permission_prompt_wins() {
    let sep = "─".repeat(60);
    let dash = "╌".repeat(60);
    let s = l(&format!(
        "  ○ general-purpose  Running …\n{sep}\n Bash command\n Make a file\n{dash}\n touch x\n{dash}\n Do you want to proceed?\n ❯ 1. Yes\n   2. No\n\n Esc to cancel · Tab to amend"
    ));
    let st = parse_claude_screen(&s);
    assert!(st.permission.is_some());
    assert_eq!(st.subagents, None);
}

#[test]
fn operator_formats_count() {
    let a = l(&format!("> \n  ○ general-purpose  Running muyad daemon tests\n{FOOTER}"));
    assert_eq!(parse_subagents(&a), 1);
    let b = l(&format!("> \n  ○ general-purpose        1m 15s · ↓ 104.9k tokens\n{FOOTER}"));
    assert_eq!(parse_subagents(&b), 1);
    for pre in ["* ", "✻ "] {
        let c = l(&format!("{pre}Waiting for 2 background agents to finish\n{FOOTER}"));
        assert_eq!(parse_subagents(&c), 2);
    }
    let d = l(&format!("> \n  ○ general-purpose  Failed  1m 2s\n  ○ general-purpose  Done\n{FOOTER}"));
    assert_eq!(parse_subagents(&d), 0);
}

/// Claude Code 2.1.345, captured 2026-12-11: idle main prompt, the agent tree under the footer,
/// rows carrying the agent's description instead of "Running…".
#[test]
fn idle_prompt_with_agent_tree_below_footer() {
    let sep = "─".repeat(120);
    let s = l(&format!(
        "* Waiting for 2 background agents to finish\n\n● Agent \"Root-cause\" finished · 13m 43s\n\n● Some answer text.\n{sep} ssh_session_open ve scp yeniden deneme ─\n❯ \n{sep}\n  ⏵⏵ bypass permissions on (shift+tab to cycle) · ← 1 agent · ↓ to manage\n\n  ● main\n  ○ general-purpose  Writing PRD progress file and checks                                   20m 44s · ↓ 256.9k tokens\n  ○ hot-fix          Running Faz4eTests.swift unit tests                                    19m 27s · ↓ 148.5k tokens"
    ));
    assert_eq!(parse_claude_screen(&s).subagents, Some(2));
}

/// Other glyphs and the shorter "Waiting for N agents" wording count too; a quoted sentence does not.
#[test]
fn glyph_and_wording_variants() {
    for g in ["◯", "◦", "⚬"] {
        let s = l(&format!("> \n  ● main\n  {g} general-purpose  Writing notes   3m 2s · ↓ 12k tokens\n{FOOTER}"));
        assert_eq!(parse_subagents(&s), 1, "glyph {g}");
    }
    let w = l(&format!("✻ Waiting for 3 agents to finish\n{FOOTER}"));
    assert_eq!(parse_subagents(&w), 3);
    let q = l(&format!("> \n  The doc says agents run in the background.\n{FOOTER}"));
    assert_eq!(parse_subagents(&q), 0);
}

/// Claude Code 2.1.345 footer pill for background shells and monitors (operator screen 2026-12-11).
#[test]
fn background_shells_and_monitors_pill() {
    use muya_core::screen::{agents_hidden_but_managed, parse_background};
    let s = l("* Brewed for 6s · done 9:33 PM · 1 shell, 2 monitors still running\n\n❯ \n\n  ⏸ manual mode on · 1 shell, 2 monitors · ← 1 agent · ↓ to manage");
    assert_eq!(parse_background(&s).as_deref(), Some("1 shell, 2 monitors"));
    assert_eq!(parse_claude_screen(&s).background.as_deref(), Some("1 shell, 2 monitors"));
    // The "← 1 agent" switcher alone is not background work.
    let v = l("❯ \n  ⏵⏵ bypass permissions on (shift+tab to cycle) · ← 1 agent · ↓ to manage");
    assert_eq!(parse_background(&v), None);
    // Tree scrolled away, footer still offers to manage: hidden. Tree visible: not hidden.
    assert!(agents_hidden_but_managed(&v));
    let t = l("❯ \n  ⏵⏵ bypass permissions on · ← 1 agent · ↓ to manage\n\n  ● main\n  ○ hot-fix  Running tests   1m 2s · ↓ 3k tokens");
    assert!(!agents_hidden_but_managed(&t));
    // Prose mentioning shells is not the footer.
    let p = l("  2 shells were opened earlier.\n❯ \n  ⏵⏵ bypass permissions on (shift+tab to cycle)");
    assert_eq!(parse_background(&p), None);
}
