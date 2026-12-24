//! What each program's screen is read as (docs/prd-background-agent-notify.md AC-4). `fixtures/screens/README.md` says which are real.
use muyad::ready::{draw, look, Cell, Screen};
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/screens")
}

fn screen(name: &str) -> Screen {
    draw(&std::fs::read_to_string(dir().join(format!("{name}.vt"))).unwrap(), 100, 30)
}

const LINE: &str = "[Muya] Background agent \"build\" (0123456789abcdef0123456789abcdef) finished. Read it with read_background_agents.";

/// Every file, and why nothing may be typed there (empty: ready).
const ALL: &[(&str, &str)] = &[
    ("claude/empty", ""),
    ("claude/cleared", ""),
    ("claude/rebuilt-empty-after-turn", ""),
    ("claude/rebuilt-empty-suggestion", ""),
    ("claude/draft", "text in the box"),
    ("claude/draft-lines", "text in the box"),
    ("claude/line-pasted", "text in the box"),
    ("claude/menu-slash", "text in the box"),
    ("claude/shell-mode", "dialog"),
    ("claude/help", "dialog"),
    ("claude/history-search", "not recognised"),
    ("claude/transcript", "not recognised"),
    ("claude/trust", "not recognised"),
    ("claude/rebuilt-editor", "not recognised"),
    ("claude/rebuilt-busy", "busy"),
    ("claude/rebuilt-permission", "dialog"),
    ("claude/rebuilt-permission-edit", "dialog"),
    ("claude/rebuilt-permission-mcp", "dialog"),
    ("claude/rebuilt-plan", "not recognised"),
    ("claude/rebuilt-question", "dialog"),
    ("codex/empty-placeholder", ""),
    ("codex/draft", "text in the box"),
    ("codex/draft-lines", "dialog"),
    ("codex/line-pasted", "text in the box"),
    ("codex/menu-slash", "dialog"),
    ("codex/shell-mode", "not recognised"),
    ("codex/help", "dialog"),
    ("codex/transcript", "not recognised"),
    ("codex/trust", "not recognised"),
    ("codex/rebuilt-editor", "not recognised"),
    ("codex/rebuilt-busy", "busy"),
    ("codex/rebuilt-permission", "not recognised"),
    ("codex/rebuilt-plan", "not recognised"),
    ("codex/rebuilt-question", "dialog"),
    ("opencode/rebuilt-empty", ""),
    ("opencode/rebuilt-empty-placeholder", ""),
    ("opencode/rebuilt-draft", "text in the box"),
    ("opencode/rebuilt-busy", "busy"),
    ("opencode/rebuilt-permission", "dialog"),
    ("opencode/rebuilt-question", "not recognised"),
    ("opencode/rebuilt-plan", "not recognised"),
    ("opencode/rebuilt-menu", "not recognised"),
    ("opencode/rebuilt-picker", "not recognised"),
    ("opencode/rebuilt-editor", "not recognised"),
];

#[test]
fn only_an_empty_box_is_ready() {
    let mut wrong = vec![];
    for (name, why) in ALL {
        let (program, _) = name.split_once('/').unwrap();
        let l = look(program, &screen(name));
        if l.holds().unwrap_or("") != *why {
            wrong.push(format!("{name}: {l:?}, not {why:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let files: usize = ["claude", "codex", "opencode"].iter().map(|p| std::fs::read_dir(dir().join(p)).unwrap().count()).sum();
    assert_eq!(files, ALL.len(), "a file without an expectation");
}

/// A reader never takes another program's screen for its own, least of all a shell.
#[test]
fn the_screen_of_another_program_is_never_ready() {
    for (name, _) in ALL {
        for p in ["claude", "codex", "opencode", "", "zsh"] {
            assert!(name.starts_with(p) && !p.is_empty() || look(p, &screen(name)).holds().is_some(), "{p} reads {name}");
        }
    }
    for p in ["claude", "codex", "opencode"] {
        for shell in ["", "$ ", "% ls\na  b\n% ", "❯ ", "› "] {
            assert!(look(p, &draw(shell, 100, 30)).holds().is_some(), "{p}: {shell:?}");
        }
    }
}

#[test]
fn a_line_in_the_box_is_told_from_a_line_with_more() {
    for name in ["claude/line-pasted", "codex/line-pasted"] {
        let (program, _) = name.split_once('/').unwrap();
        assert!(look(program, &screen(name)).holds_only(LINE), "{name}");
        assert!(!look(program, &screen(name)).holds_only(&LINE[1..]), "{name}");
    }
    assert_eq!(look("claude", &screen("claude/draft-lines")).text.as_deref(), Some("one\ntwo\nthree"));
}

/// The 874 screens of real Claude versions that the state parser is tested with; they have text only.
#[test]
fn no_real_claude_dialog_menu_or_busy_turn_is_ready() {
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../muya-core/tests/screen-golden.json");
    let all: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(golden).unwrap()).unwrap();
    let (mut ready, mut held, mut wrong) = (0, 0, vec![]);
    for g in &all {
        let name = g["name"].as_str().unwrap();
        let rows = g["lines"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().chars().map(|c| Cell { text: c.to_string(), ..Default::default() }).collect()).collect();
        let holds = look("claude", &Screen { rows, cursor: None }).holds();
        let lines: Vec<&str> = g["lines"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
        let works = name.contains("spinner") && !name.contains("~head") || lines.iter().any(|l| l.contains("esc to interrupt"));
        let never = works || name.contains("dialog") || name.contains("-slash");
        let must = !name.contains('~') && !works && ["-idle", "-done"].iter().any(|w| name.ends_with(w));
        if (never && holds.is_none()) || (must && holds.is_some()) {
            wrong.push(format!("{name}: {holds:?}"));
        }
        if holds.is_none() { ready += 1 } else { held += 1 }
    }
    println!("{ready} ready, {held} held");
    assert!(wrong.is_empty(), "{} wrong\n{}", wrong.len(), wrong.join("\n"));
    assert!(ready > 100 && held > 300);
}
