//! Can a line be typed into an agent's tab right now? Decided from what its program shows, by one reader per program
//! (docs/prd-background-agent-notify.md AC-4). What is not recognised is never ready: a program that is drawn in a new way gets no line.
//! Every screen this was written from is a file in `tests/fixtures/screens/<program>`.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Color {
    #[default]
    None,
    Palette(u8),
    Rgb(u8, u8, u8),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cell {
    /// Empty: nothing was written there, or it is the second half of a wide character.
    pub text: String,
    /// It takes the next cell too.
    pub wide: bool,
    pub bold: bool,
    pub faint: bool,
    pub inverse: bool,
    pub fg: Color,
    pub bg: Color,
}

/// What a terminal shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Screen {
    pub rows: Vec<Vec<Cell>>,
    /// Column and row, if it is shown.
    pub cursor: Option<(u16, u16)>,
}

impl Screen {
    pub fn lines(&self) -> Vec<String> {
        self.rows.iter().map(|r| text(r)).collect()
    }
}

/// Cells as text, without the blank space after them.
fn text(cells: &[Cell]) -> String {
    let mut s = String::new();
    for c in cells {
        s.push_str(if c.text.is_empty() { " " } else { &c.text });
    }
    s.truncate(s.trim_end().len());
    s
}

/// Reads terminal output into a screen (a recorded file, or what a stand-in should draw).
pub fn draw(vt: &str, cols: u16, rows: u16) -> Screen {
    let Ok(mut t) = libghostty_vt::Terminal::new(libghostty_vt::TerminalOptions { cols, rows, max_scrollback: 0 }) else { return Screen::default() };
    // In a recorded file a line break only separates the rows for the reader.
    t.vt_write(vt.replace('\n', "").as_bytes());
    crate::actor::cells(&t)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Look {
    /// What stands in the input box, a placeholder left out. `None`: the box is not seen.
    pub text: Option<String>,
    pub busy: bool,
    /// Something is open that takes keys.
    pub asks: bool,
}

impl Look {
    /// Why nothing may be typed; `None` when the tab is ready.
    pub fn holds(&self) -> Option<&'static str> {
        match &self.text {
            _ if self.asks => Some("dialog"),
            _ if self.busy => Some("busy"),
            None => Some("not recognised"),
            Some(t) if !t.trim().is_empty() => Some("text in the box"),
            _ => None,
        }
    }

    /// The box holds exactly `line`; the program breaks it into rows where it likes.
    pub fn holds_only(&self, line: &str) -> bool {
        self.text.as_deref().is_some_and(|t| squeeze(t) == squeeze(line))
    }
}

fn squeeze(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

pub fn look(program: &str, s: &Screen) -> Look {
    match program {
        "claude" => claude(s),
        "codex" => codex(s),
        "opencode" => opencode(s),
        _ => Look::default(),
    }
}

/// The text of a box. A placeholder is no text: it is faint, except for the cell under a drawn cursor.
fn typed(rows: &[&[Cell]]) -> String {
    let mut seen = rows.iter().flat_map(|r| r.iter()).filter(|c| !c.text.trim().is_empty());
    let hint = seen.clone().any(|c| c.faint) && seen.all(|c| c.faint || c.inverse);
    if hint { String::new() } else { rows.iter().map(|r| text(r).trim().to_string()).collect::<Vec<_>>().join("\n").trim().to_string() }
}

/// Claude's box stands between two lines and starts with `❯`; `!` there is its shell mode.
fn claude(s: &Screen) -> Look {
    let lines = s.lines();
    let seen = muya_core::screen::parse_claude_screen(&lines);
    let mut out = Look { text: None, busy: seen.busy == Some(true) || seen.activity.is_some(), asks: seen.permission.is_some() };
    let rule = |l: &String| l.starts_with(&"─".repeat(10));
    let Some(end) = lines.iter().rposition(rule) else { return out };
    let Some(start) = lines[..end].iter().rposition(rule) else { return out };
    // A line of status that the operator chose can stand in the place of "esc to interrupt".
    out.busy |= lines[..start].iter().rev().take(12).any(|l| l.starts_with(['·', '✢', '✳', '✶', '✻', '✽', '*']) && l.contains('…'));
    let below = lines[end + 1..].join("\n").to_lowercase();
    out.asks |= ["to cancel", "to confirm", "to select", "to clear input", "again to", "shell mode", "normal", "visual"].iter().any(|w| below.contains(w));
    let rows: Vec<&[Cell]> = s.rows[start + 1..end].iter().enumerate().map(|(i, r)| if i == 0 { r.get(1..).unwrap_or_default() } else { &r[..] }).collect();
    if s.rows[start + 1..end].first().and_then(|r| r.first()).is_some_and(|c| c.text == "❯") {
        out.text = Some(typed(&rows));
    }
    out
}

/// Codex's box is the last bold `›` with the cursor in it, over at most one line of status.
fn codex(s: &Screen) -> Look {
    let lines = s.lines();
    let all = lines.join("\n").to_lowercase();
    let mut out = Look { text: None, busy: lines.iter().any(|l| l.contains("esc to interrupt")), asks: false };
    let Some(top) = s.rows.iter().rposition(|r| r.first().is_some_and(|c| c.text == "›" && c.bold)) else { return out };
    let end = top + lines[top..].iter().position(|l| l.trim().is_empty()).unwrap_or(lines.len() - top);
    let below: Vec<&String> = lines[end..].iter().filter(|l| !l.trim().is_empty()).collect();
    let status = below.iter().map(|l| l.to_lowercase()).collect::<Vec<_>>().join("\n");
    out.asks = below.len() > 1 || ["enter", "esc", "again to", "shell mode", "normal"].iter().any(|w| status.contains(w)) || all.contains("press enter to");
    if s.cursor.is_some_and(|(x, y)| x >= 2 && (top..end).contains(&usize::from(y))) {
        let rows: Vec<&[Cell]> = s.rows[top..end].iter().map(|r| r.get(1..).unwrap_or_default()).collect();
        out.text = Some(typed(&rows));
    }
    out
}

/// opencode's box is the last block with a line on its left; its last row names the agent, and `╹` closes it.
fn opencode(s: &Screen) -> Look {
    let lines = s.lines();
    let seen = muya_core::opencode::parse_screen(&lines);
    let mut out = Look { text: None, busy: seen.busy, asks: seen.permission.is_some() };
    let Some(end) = lines.iter().rposition(|l| l.trim_start().starts_with("╹▀")) else { return out };
    let start = lines[..end].iter().rposition(|l| !l.trim_start().starts_with('┃')).map_or(0, |i| i + 1);
    let names_agent = |l: &String| ["Build · ", "Plan · "].iter().any(|w| l.trim_start().trim_start_matches('┃').trim_start().starts_with(w));
    // Nothing may stand below but the footer; a dialog or a list has keys of its own there or no such footer.
    let below: Vec<&String> = lines[end + 1..].iter().filter(|l| !l.trim().is_empty()).collect();
    let rest = below.len() == 1 && below[0].contains("ctrl+p commands");
    if end < start + 2 || !names_agent(&lines[end - 1]) || !rest || s.cursor.is_some_and(|(_, y)| !(start..end - 1).contains(&usize::from(y))) {
        return out;
    }
    let rows: Vec<&[Cell]> = s.rows[start..end - 1].iter().map(|r| r.iter().position(|c| c.text == "┃").and_then(|i| r.get(i + 1..)).unwrap_or_default()).collect();
    out.text = Some(typed(&rows));
    out
}
