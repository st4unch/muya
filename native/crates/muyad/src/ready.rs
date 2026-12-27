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
    /// Claude keeps a draft that was put aside. It has room for one.
    pub aside: bool,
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

/// How much of `line` is in the box, counted without spaces, if that is its beginning and nothing else.
pub fn rest_of(text: &str, line: &str) -> Option<usize> {
    let t = squeeze(text);
    squeeze(line).starts_with(&t).then(|| t.chars().count())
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
    let mut out = Look { text: None, busy: seen.busy == Some(true) || seen.activity.is_some(), asks: seen.permission.is_some(), aside: false };
    let rule = |l: &String| l.starts_with(&"─".repeat(10));
    let Some(end) = lines.iter().rposition(rule) else { return out };
    let Some(start) = lines[..end].iter().rposition(rule) else { return out };
    out.aside = start > 0 && lines[start - 1].contains("draft stashed");
    // A line of status that the operator chose can stand in the place of "esc to interrupt".
    out.busy |= lines[..start].iter().rev().take(12).any(|l| l.starts_with(['·', '✢', '✳', '✶', '✻', '✽', '*']) && l.contains('…'));
    let below = lines[end + 1..].join("\n").to_lowercase();
    out.asks |= ["to cancel", "to confirm", "to select", "to clear input", "again to", "shell mode", "-- normal", "-- visual"].iter().any(|w| below.contains(w));
    let rows: Vec<&[Cell]> = s.rows[start + 1..end].iter().enumerate().map(|(i, r)| if i == 0 { r.get(1..).unwrap_or_default() } else { &r[..] }).collect();
    // Claude draws its cursor itself, as an inverse cell, and none while the terminal has no focus: so a box without one can be right,
    // but not one with the cursor somewhere else.
    let inverse = |from: usize, to: usize| s.rows[from..to].iter().flatten().any(|c| c.inverse);
    let elsewhere = s.cursor.is_some_and(|(_, y)| !(start + 1..end).contains(&usize::from(y))) || !inverse(start + 1, end) && inverse(end + 1, s.rows.len());
    if !elsewhere && s.rows[start + 1..end].first().and_then(|r| r.first()).is_some_and(|c| c.text == "❯") {
        out.text = Some(typed(&rows));
    }
    out
}

/// Codex's box is the last bold `›` with the cursor in it, over at most one line of status.
fn codex(s: &Screen) -> Look {
    let lines = s.lines();
    let all = lines.join("\n").to_lowercase();
    let mut out = Look { text: None, busy: lines.iter().any(|l| l.contains("esc to interrupt")), asks: false, aside: false };
    let Some(top) = s.rows.iter().rposition(|r| r.first().is_some_and(|c| c.text == "›" && c.bold)) else { return out };
    let end = top + lines[top..].iter().position(|l| l.trim().is_empty()).unwrap_or(lines.len() - top);
    let below: Vec<&String> = lines[end..].iter().filter(|l| !l.trim().is_empty()).collect();
    let status = below.iter().map(|l| l.to_lowercase()).collect::<Vec<_>>().join("\n");
    // Whole words: the row also names the folder, which can be `data-center`.
    out.asks = below.len() > 1 || status.split_whitespace().any(|w| ["enter", "esc", "normal"].contains(&w)) || ["again to", "shell mode"].iter().any(|w| status.contains(w)) || all.contains("press enter to");
    if s.cursor.is_some_and(|(x, y)| x >= 2 && (top..end).contains(&usize::from(y))) {
        let rows: Vec<&[Cell]> = s.rows[top..end].iter().map(|r| r.get(1..).unwrap_or_default()).collect();
        out.text = Some(typed(&rows));
    }
    out
}

/// opencode's box, by its form (read from the code inside opencode 2.4.6; the excerpts of 1.18.32 have the same): a line `┃` on the left, an
/// empty row, the text, an empty row, a row about the agent, the edge `╹▀▀▀`, and a row of hints. The agent can have any name. The box
/// has the cursor only while nothing else takes the keys: a dialog, a viewer or a question takes it away.
/// Its shell mode and its search box are drawn the same, and there Enter runs a command. So the box counts only with proof that it is the
/// one for prompts: what tells the others apart can be cut off in a narrow window, and then nothing is known.
fn opencode(s: &Screen) -> Look {
    let lines = s.lines();
    let seen = muya_core::opencode::parse_screen(&lines);
    let lost = ["Reconnecting to the server automatically.", "Your session will resume automatically."];
    let mut out = Look { text: None, busy: seen.busy, asks: seen.permission.is_some() || lines.iter().any(|l| lost.iter().any(|w| l.contains(w))), aside: false };
    let Some((cx, cy)) = s.cursor.map(|(x, y)| (usize::from(x), usize::from(y))) else { return out };
    let cell = |x: usize, y: usize| s.rows.get(y).and_then(|r| r.get(x)).map_or("", |c| c.text.as_str());
    let blank = |x: usize, y: usize| cell(x, y).trim().is_empty();
    let Some((x, end)) = (0..cx).filter(|x| cell(*x, cy) == "┃").find_map(|x| {
        let end = (cy..s.rows.len()).find(|y| cell(x, *y) != "┃")?;
        (cell(x, end) == "╹" && cell(x + 1, end) == "▀").then_some((x, end))
    }) else {
        return out;
    };
    let top = (0..cy).rev().find(|y| cell(x, *y) != "┃").map_or(0, |y| y + 1);
    // What stands beside the box is not in it: the edge is as wide as the box.
    let right = x + 1 + s.rows[end][x + 1..].iter().take_while(|c| c.text == "▀").count();
    let empty = |y: usize| (x + 1..right).all(|x| blank(x, y));
    let hints = s.rows.get(end + 1).map(|r| text(&r[x.min(r.len())..right.min(r.len())])).unwrap_or_default();
    let mut words = hints.split_whitespace();
    // The same row says `esc interrupt`, `esc again to interrupt`, `esc exit shell mode`, or `esc close` below the search box, which is
    // drawn like this one. The blocks are what moves during a turn; the words can be cut off in a narrow window.
    if words.clone().any(|w| w == "esc") {
        out.asks |= !hints.contains("interrupt");
        out.busy |= hints.contains("interrupt");
    }
    out.busy |= words.next().is_some_and(|w| w.starts_with(['■', '⬝']) || w == "[⋯]");
    if end < top + 4 || !empty(top) || !empty(end - 2) || empty(end - 1) || !(top + 1..end - 2).contains(&cy) {
        return out;
    }
    // Shell mode has no model beside its name. While it is busy nothing is typed, and the hints may be others.
    let about = lines[end - 1].contains(" · ");
    if !out.busy && !(about && for_prompts(&hints)) {
        return out;
    }
    let rows: Vec<&[Cell]> = s.rows[top + 1..end - 2].iter().map(|r| r.get(x + 1..right.min(r.len())).unwrap_or_default()).collect();
    out.text = Some(typed(&rows));
    out
}

/// The row ends with the key for the list of commands, whole, after what stands on its left. opencode shows it only below the box for prompts.
fn for_prompts(hints: &str) -> bool {
    let Some((left, key)) = hints.strip_suffix(" commands").and_then(|h| h.rsplit_once("  ")) else { return false };
    let chord = ["ctrl+", "alt+", "shift+", "super+", "meta+", "cmd+"].iter().any(|m| key.strip_prefix(m).is_some_and(|k| !k.is_empty()));
    chord && !key.contains(' ') && !left.trim().is_empty()
}
