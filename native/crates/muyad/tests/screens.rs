//! What each program's screen is read as (docs/prd-background-agent-notify.md AC-4). `fixtures/screens/README.md` says which are real.
use muyad::ready::{draw, look, Cell, Screen};
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/screens")
}

fn screen(name: &str) -> Screen {
    // The width stands at the end of the name where it is not 100.
    let cols = name.rsplit('-').next().and_then(|n| n.parse().ok()).unwrap_or(100);
    draw(&std::fs::read_to_string(dir().join(format!("{name}.vt"))).unwrap(), cols, if cols < 100 { 24 } else { 30 })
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
    ("claude/empty-light", ""),
    ("claude/empty-unfocused", ""),
    ("claude/empty-80", ""),
    ("claude/empty-60", ""),
    ("claude/empty-status-line", ""),
    ("claude/line-pasted-60", "text in the box"),
    ("claude/vim-insert", ""),
    // Claude does not say that it is in this mode; a paste goes into the box all the same.
    ("claude/vim-normal", ""),
    ("claude/vim-visual", "dialog"),
    ("codex/empty-unfocused", ""),
    ("codex/empty-80", ""),
    ("codex/empty-60", ""),
    ("codex/empty-no-status-line", ""),
    ("codex/empty-status-line", ""),
    ("codex/empty-folder", ""),
    ("codex/line-pasted-60", "text in the box"),
    ("codex/vim-normal", "dialog"),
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
    ("opencode/rebuilt-empty-custom-agent", ""),
    ("opencode/rebuilt-2.4.6-empty", ""),
    ("opencode/rebuilt-2.4.6-empty-80", ""),
    ("opencode/rebuilt-2.4.6-empty-60", ""),
    ("opencode/rebuilt-2.4.6-empty-42", "not recognised"),
    ("opencode/rebuilt-2.4.6-empty-no-hints", "not recognised"),
    ("opencode/rebuilt-2.4.6-empty-no-background", "not recognised"),
    ("opencode/rebuilt-2.4.6-empty-sidebar-140", ""),
    ("opencode/rebuilt-2.4.6-draft", "text in the box"),
    ("opencode/rebuilt-2.4.6-home", "text in the box"),
    ("opencode/rebuilt-2.4.6-busy", "busy"),
    ("opencode/rebuilt-2.4.6-busy-armed", "busy"),
    ("opencode/rebuilt-2.4.6-busy-cut-42", "busy"),
    ("opencode/rebuilt-2.4.6-shell-mode", "dialog"),
    ("opencode/rebuilt-2.4.6-menu", "text in the box"),
    ("opencode/rebuilt-2.4.6-find", "dialog"),
    ("opencode/rebuilt-2.4.6-permission", "dialog"),
    ("opencode/rebuilt-2.4.6-permission-reject", "not recognised"),
    ("opencode/rebuilt-2.4.6-question", "not recognised"),
    ("opencode/rebuilt-2.4.6-question-own-answer", "not recognised"),
    ("opencode/rebuilt-2.4.6-composer", "text in the box"),
    ("opencode/rebuilt-2.4.6-picker", "not recognised"),
    ("opencode/rebuilt-2.4.6-dialog", "not recognised"),
    ("opencode/rebuilt-2.4.6-reconnecting", "dialog"),
    ("opencode/rebuilt-2.4.6-shell-mode-42", "dialog"),
    ("opencode/rebuilt-2.4.6-shell-mode-cut-42", "not recognised"),
    ("opencode/rebuilt-2.4.6-shell-mode-no-hints", "not recognised"),
    ("opencode/rebuilt-2.4.6-shell-mode-long-folder", "not recognised"),
    ("opencode/rebuilt-2.4.6-shell-mode-folder-named-as-a-hint", "not recognised"),
    ("opencode/rebuilt-2.4.6-find-42", "dialog"),
    ("opencode/rebuilt-2.4.6-find-cut-42", "not recognised"),
    ("opencode/rebuilt-2.4.6-find-no-hints", "not recognised"),
    ("opencode/rebuilt-2.4.6-find-long-folder", "not recognised"),
    ("opencode/rebuilt-2.4.6-empty-long-folder", "not recognised"),
    ("claude/empty-42", ""),
    ("claude/shell-mode-80", "dialog"),
    ("claude/shell-mode-60", "dialog"),
    ("claude/shell-mode-42", "dialog"),
    ("claude/hash-42", "text in the box"),
    ("claude/history-search-80", "not recognised"),
    ("claude/history-search-60", "not recognised"),
    ("claude/history-search-42", "not recognised"),
    ("claude/vim-visual-42", "dialog"),
    ("codex/empty-42", ""),
    ("codex/shell-mode-80", "not recognised"),
    ("codex/shell-mode-60", "not recognised"),
    ("codex/shell-mode-42", "not recognised"),
    ("codex/shell-mode-bare-42", "not recognised"),
    ("codex/hash-42", "text in the box"),
    ("codex/history-search-80", "not recognised"),
    ("codex/history-search-60", "not recognised"),
    ("codex/history-search-42", "not recognised"),
    ("codex/vim-normal-42", "dialog"),
    ("codex/vim-normal-bare-42", "dialog"),
    ("codex/vim-visual-42", "dialog"),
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
    for name in ["claude/line-pasted", "codex/line-pasted", "claude/line-pasted-60", "codex/line-pasted-60"] {
        let (program, _) = name.split_once('/').unwrap();
        assert!(look(program, &screen(name)).holds_only(LINE), "{name}");
        assert!(!look(program, &screen(name)).holds_only(&LINE[1..]), "{name}");
    }
    assert_eq!(look("claude", &screen("claude/draft-lines")).text.as_deref(), Some("one\ntwo\nthree"));
}

/// What a program prints below Claude is set in by two columns; whoever prints past that has the cursor of the real screen against it.
#[test]
fn a_box_that_a_program_printed_is_not_claudes() {
    let rule = "─".repeat(100);
    let look = |vt: String| look("claude", &draw(&vt, 100, 30)).holds();
    let boxed = |x: usize, after: &str| format!("\x1b[?25l\x1b[5;{x}H{rule}\x1b[6;{x}H❯ \x1b[7;{x}H{rule}{after}");
    assert_eq!(look(boxed(1, "")), None, "the control: as Claude draws it without focus");
    assert_eq!(look(boxed(3, "")), Some("not recognised"));
    assert_eq!(look(boxed(1, "\x1b[12;3Hname: \x1b[7m \x1b[0m")), Some("not recognised"), "Claude's own cursor is in another field");
    assert_eq!(look(boxed(1, "\x1b[12;3H\x1b[?25h")), Some("not recognised"), "the terminal's cursor is elsewhere");
}

/// The mark that tells opencode's shell mode and search box from the box for prompts can be cut off at any column.
#[test]
fn an_opencode_box_whose_hints_are_cut_is_never_ready() {
    let (row, wide) = ("\x1b[24;1H", 80);
    let screen = |about: &str, hints: &str| {
        draw(&format!("\x1b[19;3H┃\x1b[20;3H┃\x1b[21;3H┃\x1b[22;3H┃  {about}\x1b[23;3H╹{}{row}  {hints}\x1b[20;6H", "▀".repeat(70)), wide, 24)
    };
    let holds = |about: &str, hints: &str| look("opencode", &screen(about, hints)).holds();
    let prompts = "/tmp/w:main  8.2K (4%)  tab agents  ctrl+p commands";
    assert_eq!(holds("Reviewer · Big Pickle", prompts), None, "the control");
    for (about, hints) in [("Shell", "/tmp/w:main  esc exit shell mode"), ("Find · 1 of 3", "enter next  shift+enter previous  esc close"), ("Reviewer · Big Pickle", prompts)] {
        for n in 0..hints.len() - usize::from(hints == prompts) {
            assert!(holds(about, &hints[..n]).is_some(), "{about}: {}", &hints[..n]);
        }
    }
    // A theme without a background draws no edge; any block with an empty row above and below would do.
    let bare = |about: &str| look("opencode", &draw(&format!("\x1b[19;3H┃\x1b[20;3H┃\x1b[21;3H┃\x1b[22;3H┃  {about}{row}  {prompts}\x1b[20;6H"), wide, 24)).holds();
    assert_eq!((bare("Reviewer · Big Pickle"), bare("enter submit")), (Some("not recognised"), Some("not recognised")));
}

/// opencode's agents are named by whoever uses it, and a name says nothing about whether a line may be typed.
#[test]
fn the_name_of_an_opencode_agent_decides_nothing() {
    for (name, why) in ALL.iter().filter(|(n, _)| n.starts_with("opencode/")) {
        let vt = std::fs::read_to_string(dir().join(format!("{name}.vt"))).unwrap();
        for agent in ["Build", "Find", "Shell", "esc", "日本", "Permission granted"] {
            let cols = name.rsplit('-').next().and_then(|n| n.parse().ok()).unwrap_or(100);
            let s = draw(&["Reviewer", "Build", "Release notes"].iter().fold(vt.clone(), |v, a| v.replace(&format!("{a} · "), &format!("{agent} · "))), cols, if cols < 100 { 24 } else { 30 });
            assert_eq!(look("opencode", &s).holds().unwrap_or(""), *why, "{name} with {agent}");
        }
    }
    assert_eq!(look("opencode", &screen("opencode/rebuilt-2.4.6-draft")).text.as_deref(), Some("half a sentence\nand more"));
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
