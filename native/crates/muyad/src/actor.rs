//! One thread per session owning its libghostty-vt terminal (the authoritative state, PRD §5).
//! Everything that reads or changes the terminal goes through this thread's channel, so a
//! snapshot and the start of live output for a new subscriber are atomic.

use crate::screen_copy::Screen;
use libghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use libghostty_vt::screen::CellWide;
use libghostty_vt::style;
use libghostty_vt::terminal::{Mode, ModeKind, Options, Point, PointCoordinate, Terminal};
use libghostty_vt::{key, mouse};
use muya_proto::Frame;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

/// Scrollback kept per session in muyad (bytes, not lines: `max_scrollback` is bytes, Faz 0).
/// ~5,500 rows at 120 columns, the size today's xterm keeps (5000 lines).
pub const SCROLLBACK_BYTES: usize = 5_500_000;

/// Longest a changed Claude screen waits before it is parsed again.
const SCREEN_EVERY: std::time::Duration = std::time::Duration::from_millis(100);
/// One more look this long after the output stopped: the process lists behind it are up to 2 s old, so an agent that drew
/// its screen once and waits (or that just quit) would otherwise be judged by the list from before.
const SCREEN_SETTLE: std::time::Duration = std::time::Duration::from_millis(2500);

/// Somewhere to send frames for an attached app.
pub type Sink = Arc<dyn Fn(&Frame) -> bool + Send + Sync>;

pub enum Cmd {
    Output {
        seq: u64,
        data: Vec<u8>,
    },
    /// Ring replay finished: apply the tracked modes, then stop suppressing terminal replies.
    Replayed {
        modes: String,
    },
    Exited(i32),
    /// P1.7: the full VT snapshot with the sequence number it reflects, taken in one step so no output falls between.
    /// `None` on the alternate screen: the snapshot holds only the active screen, the raw ring holds both.
    Park {
        reply: Sender<Option<(u64, Vec<u8>)>>,
    },
    /// P1.7: a parked snapshot rebuilds the terminal; live output continues after `seq`.
    Restore {
        seq: u64,
        data: Vec<u8>,
    },
    /// Sends `Attached` and a snapshot through the sink, then live output: all from this thread,
    /// so nothing overtakes the snapshot.
    Subscribe {
        key: usize,
        sink: Sink,
        reply: Sender<()>,
    },
    /// Output stops for this connection; Screen/Exited keep coming (inserts a screen-only sink).
    Detach {
        key: usize,
        sink: Sink,
        reply: Sender<()>,
    },
    Resize {
        cols: u16,
        rows: u16,
    },
    Key {
        key: String,
        mods: u16,
        text: Option<String>,
        reply: Sender<Vec<u8>>,
    },
    Paste {
        text: String,
        reply: Sender<Vec<u8>>,
    },
    Mouse {
        col: u16,
        row: u16,
        button: String,
        action: String,
        mods: u16,
        reply: Sender<Vec<u8>>,
    },
    Modes {
        reply: Sender<String>,
    },
    Screen {
        reply: Sender<String>,
    },
    Fingerprint {
        reply: Sender<String>,
    },
    /// The visible screen lines (secret gate, retype guard).
    Lines {
        reply: Sender<Vec<String>>,
    },
    /// The visible screen with its attributes, and the agent state parsed from it last (`ready`).
    Cells {
        reply: Sender<(crate::ready::Screen, String)>,
    },
    /// Everything the terminal still holds (scrollback + screen) as plain text, trailing blanks trimmed (`read_session` on a shell).
    Text {
        reply: Sender<String>,
    },
    Stop,
    /// Explicit Close; `Stop` keeps the stored output because a restore may need it.
    Discard,
    /// `Stop`, then a reply once this actor will write nothing more (a restore of its UUID reads the file next).
    Retire {
        reply: Sender<()>,
    },
}

pub struct Persist {
    pub hub: Arc<crate::scrollback_host::Hub>,
    pub uuid: String,
}

/// Decides on the session thread; the hub's I/O thread writes, so an fsync never stalls output.
struct Persisting {
    p: Persist,
    policy: muya_core::scrollback::FlushPolicy,
    started: bool,
    epoch: u64,
    last_rebase: Option<std::time::Instant>,
}

impl Persisting {
    fn base(&mut self, term: &Screen, end_seq: u64) {
        let snap = muya_core::scrollback::bound_base(&snapshot(term), muya_core::scrollback::SCROLLBACK_PERSIST_BYTES);
        self.policy.based_at(end_seq);
        self.epoch = self.p.hub.epoch();
        self.last_rebase = Some(std::time::Instant::now());
        if self.p.hub.submit(crate::scrollback_host::Job::Base { uuid: self.p.uuid.clone(), seq: end_seq, snapshot: snap }) {
            self.p.hub.rebased(&self.p.uuid);
        }
    }

    fn apply(&mut self, f: Option<muya_core::scrollback::Flush>, term: &Screen, end_seq: u64) {
        match f {
            // After a dropped write the file has a gap: nothing is appended until a new base is queued.
            Some(muya_core::scrollback::Flush::Segment { .. }) if self.p.hub.needs_rebase(&self.p.uuid) => {}
            Some(muya_core::scrollback::Flush::Segment { seq, data }) => {
                self.p.hub.submit(crate::scrollback_host::Job::Segment { uuid: self.p.uuid.clone(), seq, data });
            }
            Some(muya_core::scrollback::Flush::Base) => self.base(term, end_seq),
            None => {}
        }
    }

    /// The first base waits for replay: an existing file is what a restore reads, so it is replaced only then.
    fn tick(&mut self, term: &Screen, replaying: bool, end_seq: u64) {
        use crate::scrollback_host::KeyState;
        if self.p.hub.session_failed(&self.p.uuid) {
            return;
        }
        if !self.started {
            if !replaying && self.p.hub.key_state() == KeyState::Ready {
                self.started = true;
                self.base(term, end_seq);
            }
            return;
        }
        let retry = self.last_rebase.is_none_or(|t| t.elapsed() >= muya_core::scrollback::FLUSH_IDLE);
        if self.p.hub.epoch() != self.epoch || (self.p.hub.needs_rebase(&self.p.uuid) && retry) {
            return self.base(term, end_seq);
        }
        let f = self.policy.tick(std::time::Instant::now());
        self.apply(f, term, end_seq);
    }

    /// The bytes kept so far were written for another size; a restore replays the file into one terminal of one size.
    fn resized(&mut self, term: &Screen, end_seq: u64) {
        if self.started && !self.p.hub.session_failed(&self.p.uuid) {
            self.base(term, end_seq);
        }
    }

    fn output(&mut self, seq: u64, data: &[u8], term: &Screen, end_seq: u64) {
        if !self.started || self.p.hub.session_failed(&self.p.uuid) {
            return;
        }
        for f in self.policy.push(seq, data, std::time::Instant::now()) {
            self.apply(Some(f), term, end_seq);
        }
    }

    fn flush(&mut self, term: &Screen, end_seq: u64) {
        if self.started && !self.p.hub.session_failed(&self.p.uuid) {
            let f = self.policy.flush_now();
            self.apply(f, term, end_seq);
        }
    }
}

/// Runs the actor. `to_pty` receives terminal replies (DA, DSR, Kitty queries) for the program.
pub fn run(
    id: u64,
    pid: i32,
    cols: u16,
    rows: u16,
    rx: Receiver<Cmd>,
    to_pty: impl Fn(&[u8]) + 'static,
    replaying: bool,
    persist: Option<Persist>,
) {
    let mut persisting = persist.map(|p| Persisting { p, policy: Default::default(), started: false, epoch: 0, last_rebase: None });
    let mut term = Terminal::new(Options {
        cols,
        rows,
        max_scrollback: SCROLLBACK_BYTES,
    })
    .expect("terminal");
    // Grapheme clustering on, like the Ghostty app (keeps 👍🏽 and 🇹🇷 in one cell; S1).
    let _ = term.set_mode(Mode::new(2027, ModeKind::Dec), true);
    let mut term = Screen::new(term);
    // While the ring is replayed, the program's old queries must not be answered again: the
    // replies would reach it as unexpected input.
    let replay = Rc::new(Cell::new(replaying));
    let gate = replay.clone();
    let _ = term.on_pty_write(move |_, data| {
        if !gate.get() {
            to_pty(data);
        }
    });
    // (connection key, sink, wants output frames)
    let mut sinks: Vec<(usize, Sink, bool)> = Vec::new();
    let mut end_seq = 0u64;
    let mut exited: Option<i32> = None;
    let (mut cols, mut rows) = (cols, rows);
    // Screen state (Claude mode/activity/dialog) is parsed at most every SCREEN_EVERY while output
    // keeps coming, and pushed to subscribers only when it changes.
    let mut screen_dirty = false;
    let mut codex_probe_until = None;
    let mut settle_at: Option<std::time::Instant> = None;
    let mut screen_state = String::new();
    let mut last_parse = std::time::Instant::now() - SCREEN_EVERY;
    let mut last_subagents: Option<u32> = None;
    loop {
        let cmd = match rx.recv_timeout(SCREEN_EVERY) {
            Ok(c) => Some(c),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        };
        if settle_at.is_some_and(|at| std::time::Instant::now() >= at) {
            settle_at = None;
            screen_dirty = true;
        }
        let probing_codex = codex_probe_until.is_some_and(|deadline| std::time::Instant::now() < deadline);
        if (screen_dirty || probing_codex) && last_parse.elapsed() >= SCREEN_EVERY {
            screen_dirty = false;
            last_parse = std::time::Instant::now();
            let lines = visible_lines(&term);
            let codex = muya_core::codex::terminal(pid);
            if codex.is_none() && codex_probe_until.is_none() && lines.iter().any(|line| line.contains("OpenAI Codex") || line.contains("Welcome to Codex")) {
                codex_probe_until = Some(last_parse + std::time::Duration::from_secs(3));
            }
            let opencode = if codex.is_none() { muya_core::opencode::terminal(pid) } else { None };
            let state = if let Some(oc) = opencode {
                // Never pass an opencode dialog to the Claude auto-allow parser: its answer keys are not Claude's.
                let scr = muya_core::opencode::parse_screen(&lines);
                let mut v = serde_json::json!({"agentKind": "opencode", "agentSessionId": oc.session_id, "busy": scr.busy, "mode": scr.agent.as_deref().unwrap_or("default")});
                if let Some(target) = scr.permission {
                    v["permission"] = serde_json::json!({"tool": "opencode", "target": target, "question": "Permission required", "options": []});
                }
                v.to_string()
            } else if let Some(codex) = codex {
                codex_probe_until = None;
                // Never pass a Codex prompt to the Claude auto-allow parser.
                let busy = lines.iter().any(|line| line.contains("Working (") && line.contains("esc to interrupt"));
                serde_json::json!({"agentKind": "codex", "agentSessionId": codex.thread_id, "busy": busy}).to_string()
            } else {
                let mut parsed = muya_core::screen::parse_claude_screen(&lines);
                // Claude hides the agent tree while its transcript is scrolled but keeps "↓ to manage"
                // in the footer: keep the count seen last instead of reporting the agents as finished.
                if parsed.subagents.is_none() && parsed.permission.is_none() && muya_core::screen::agents_hidden_but_managed(&lines) {
                    parsed.subagents = last_subagents;
                }
                last_subagents = parsed.subagents;
                serde_json::to_string(&parsed).unwrap_or_default()
            };
            if state != screen_state {
                screen_state = state;
                let frame = Frame::Control(muya_proto::Control::Screen {
                    id,
                    state: screen_state.clone(),
                });
                sinks.retain(|s| (s.1)(&frame));
            }
        }
        if let Some(p) = persisting.as_mut() {
            p.tick(&term, replay.get(), end_seq);
        }
        let Some(cmd) = cmd else { continue };
        match cmd {
            Cmd::Output { seq, data } => {
                term.vt_write(&data);
                end_seq = seq + data.len() as u64;
                screen_dirty = true;
                settle_at = Some(std::time::Instant::now() + SCREEN_SETTLE);
                if let Some(p) = persisting.as_mut() {
                    p.output(seq, &data, &term, end_seq);
                }
                let frame = Frame::Output {
                    session: id,
                    seq,
                    data,
                };
                sinks.retain(|s| !s.2 || (s.1)(&frame));
            }
            Cmd::Park { reply } => {
                let primary = term.active_screen().is_ok_and(|s| s == libghostty_vt::screen::Screen::Primary);
                let _ = reply.send(primary.then(|| (end_seq, snapshot(&term))));
            }
            Cmd::Restore { seq, data } => {
                term.vt_write(&data);
                end_seq = seq;
                screen_dirty = true;
                settle_at = Some(std::time::Instant::now() + SCREEN_SETTLE);
            }
            Cmd::Replayed { modes } => {
                term.insert(modes.as_bytes());
                replay.set(false);
            }
            Cmd::Exited(status) => {
                exited = Some(status);
                if let Some(p) = persisting.as_mut() {
                    p.flush(&term, end_seq);
                }
                let frame = Frame::Control(muya_proto::Control::Exited { id, status });
                sinks.retain(|s| (s.1)(&frame));
            }
            Cmd::Detach { key, sink, reply } => {
                if let Some(e) = sinks.iter_mut().find(|e| e.0 == key) {
                    e.2 = false;
                } else {
                    if !screen_state.is_empty() {
                        sink(&Frame::Control(muya_proto::Control::Screen { id, state: screen_state.clone() }));
                    }
                    if let Some(status) = exited {
                        sink(&Frame::Control(muya_proto::Control::Exited { id, status }));
                    }
                    sinks.push((key, sink, false));
                }
                let _ = reply.send(());
            }
            Cmd::Subscribe { key, sink, reply } => {
                sinks.retain(|e| e.0 != key);
                sink(&Frame::Control(muya_proto::Control::Resized { id, cols, rows }));
                // The snapshot is the first output frame after Attached; live output continues
                // from end_seq.
                sink(&Frame::Control(muya_proto::Control::Attached {
                    id,
                    start_seq: end_seq,
                    end_seq,
                    modes: String::new(),
                }));
                sink(&Frame::Output {
                    session: id,
                    seq: end_seq,
                    data: snapshot(&term),
                });
                if !screen_state.is_empty() {
                    sink(&Frame::Control(muya_proto::Control::Screen {
                        id,
                        state: screen_state.clone(),
                    }));
                }
                let _ = reply.send(());
                if let Some(status) = exited {
                    sink(&Frame::Control(muya_proto::Control::Exited { id, status }));
                }
                sinks.push((key, sink, true));
            }
            Cmd::Resize { cols: c, rows: r } => {
                if (c, r) == (cols, rows) {
                    continue;
                }
                (cols, rows) = (c, r);
                let _ = term.resize(c, r, 8, 16);
                // The app's copy takes the size here, between the same two bytes as this terminal: a wrapped line is
                // broken differently when output for the old width arrives on the other side of the change.
                let sized = Frame::Control(muya_proto::Control::Resized { id, cols, rows });
                sinks.retain(|s| !s.2 || (s.1)(&sized));
                screen_dirty = true;
                if let Some(p) = persisting.as_mut() {
                    p.resized(&term, end_seq);
                }
            }
            Cmd::Key {
                key,
                mods,
                text,
                reply,
            } => {
                let _ = reply.send(encode_key(&term, &key, mods, text.as_deref()));
            }
            Cmd::Paste { text, reply } => {
                let bracketed = term.mode(Mode::BRACKETED_PASTE).unwrap_or(false);
                let mut data = text.into_bytes();
                let mut buf = vec![0u8; data.len() * 2 + 16];
                let n = libghostty_vt::paste::encode(&mut data, bracketed, &mut buf).unwrap_or(0);
                buf.truncate(n);
                let _ = reply.send(buf);
            }
            Cmd::Mouse {
                col,
                row,
                button,
                action,
                mods,
                reply,
            } => {
                let _ = reply.send(encode_mouse(
                    &term, cols, rows, col, row, &button, &action, mods,
                ));
            }
            Cmd::Screen { reply } => {
                let _ = reply.send(screen_state.clone());
            }
            Cmd::Modes { reply } => {
                let _ = reply.send(format!(
                    "bracketed_paste={} mouse={} kitty={}",
                    term.mode(Mode::BRACKETED_PASTE).unwrap_or(false) as u8,
                    term.is_mouse_tracking().unwrap_or(false) as u8,
                    term.kitty_keyboard_flags().map(|f| f.bits()).unwrap_or(0)
                ));
            }
            Cmd::Fingerprint { reply } => {
                let _ = reply.send(fingerprint(&term));
            }
            Cmd::Lines { reply } => {
                let _ = reply.send(visible_lines(&term));
            }
            Cmd::Cells { reply } => {
                let _ = reply.send((cells(&term), screen_state.clone()));
            }
            Cmd::Text { reply } => {
                let _ = reply.send(plain_text(&term));
            }
            Cmd::Stop => {
                if let Some(p) = persisting.as_mut() {
                    p.flush(&term, end_seq);
                }
                return;
            }
            Cmd::Discard => {
                if let Some(p) = persisting.as_ref() {
                    p.p.hub.discard(&p.p.uuid);
                }
                return;
            }
            Cmd::Retire { reply } => {
                if let Some(p) = persisting.as_mut() {
                    p.flush(&term, end_seq);
                }
                let _ = reply.send(());
                return;
            }
        }
    }
}

/// Scrollback and screen as plain text (no escape sequences), with trailing blank space trimmed.
fn plain_text(term: &Terminal) -> String {
    let opts = FormatterOptions::new().with_format(Format::Plain).with_trim(true);
    match Formatter::new(term, opts).and_then(|mut f| f.format_alloc(None).map(|b| b.to_vec())) {
        Ok(v) => String::from_utf8_lossy(&v).trim_end().to_string(),
        Err(_) => String::new(),
    }
}

/// A VT stream that rebuilds the terminal (screen, scrollback, styles, modes, cursor, the sequence under way) on a fresh
/// replica: what the app's renderer starts from when it attaches.
fn snapshot(term: &Screen) -> Vec<u8> {
    let opts = FormatterOptions::new()
        .with_format(Format::Vt)
        // A soft-wrapped line goes out as one line, so the replica wraps it itself and joins it again when it gets wider.
        // Not with autowrap off: the modes come first in the stream, and the replica would drop the rest of the line.
        .with_unwrap(term.mode(Mode::WRAPAROUND).unwrap_or(false))
        .with_trim(false)
        .with_modes(true)
        .with_scrolling_region(true)
        .with_tabstops(true)
        .with_keyboard(true)
        .with_cursor(true)
        .with_style(true)
        .with_hyperlink(true)
        .with_kitty_keyboard(true)
        .with_charsets(true);
    match Formatter::new(term, opts).and_then(|mut f| f.format_alloc(None).map(|b| b.to_vec())) {
        Ok(v) => {
            let mut out = [b"\x1bc".as_slice(), &v].concat();
            out.extend_from_slice(&blank_row_padding(term, &out));
            out.extend_from_slice(&term.save_cursor_again());
            out.extend_from_slice(&final_cursor_position(term));
            out.extend_from_slice(term.unfinished());
            out
        }
        Err(_) => Vec::new(),
    }
}

/// The formatter stops at the last row that has something in it, so a replica that replays the stream
/// ends with that row at the bottom (scrolling the screen up) while the source still has blank rows
/// under it: the replica's content then sits LOWER than the source's, and the cursor row, which the
/// source gives as an absolute row, lands one or more rows above its text. Every later cursor move
/// ("up N", erase line) of a TUI then hits the wrong row. This returns the newlines at the bottom row
/// that scroll the replayed content up by exactly the blank rows the replica is missing, measured by
/// replaying `stream` into a scratch terminal of the same size and comparing the trailing blank rows.
fn blank_row_padding(term: &Terminal, stream: &[u8]) -> Vec<u8> {
    let (Ok(cols), Ok(rows)) = (term.cols(), term.rows()) else { return Vec::new() };
    if rows < 2 || term.mode(Mode::ORIGIN).unwrap_or(false) {
        return Vec::new();
    }
    let Ok(mut scratch) = Terminal::new(Options { cols, rows, max_scrollback: SCROLLBACK_BYTES }) else { return Vec::new() };
    scratch.vt_write(stream);
    let trailing_blank = |t: &Terminal| visible_lines(t).iter().rev().take_while(|l| l.is_empty()).count();
    let missing = trailing_blank(term).saturating_sub(trailing_blank(&scratch));
    if missing == 0 {
        return Vec::new();
    }
    let cursor_style = term.cursor_style().unwrap_or_default();
    let mut out = format!("\x1b[0m\x1b[{rows};1H").into_bytes();
    out.extend(std::iter::repeat_n(*b"\r\n", missing).flatten());
    out.extend_from_slice(sgr(&cursor_style).as_bytes());
    out
}

/// The formatter emits the cursor position before the tab stops (`ESC[3g`, `ESC[nG ESC H`…), and
/// setting a tab stop moves the cursor, so a replica would end on the last stop. A CUP as the very
/// last thing puts the cursor back. Left out under origin mode (CUP is margin-relative there and
/// the formatter's own position is the best that can be said) or with no known position.
fn final_cursor_position(term: &Terminal) -> Vec<u8> {
    if term.mode(Mode::ORIGIN).unwrap_or(false) {
        return Vec::new();
    }
    match (term.cursor_y(), term.cursor_x()) {
        (Ok(y), Ok(x)) => {
            let mut out = format!("\x1b[{};{}H", y as u32 + 1, x as u32 + 1).into_bytes();
            out.extend_from_slice(&pending_wrap_suffix(term, x, y));
            out
        }
        _ => Vec::new(),
    }
}

/// A CUP clears the deferred-wrap flag a full-width line leaves behind (cursor on the last column,
/// the wrap not yet taken). The replica must keep it, or the next printed character overwrites the
/// last column instead of wrapping and every Ink "cursor up N" after it lands a row off (Claude's
/// input box drew over its own bottom rule). Printing the cell's own character again, in its own
/// style, sets the flag without changing the screen; then the cursor style is put back.
fn pending_wrap_suffix(term: &Terminal, x: u16, y: u16) -> Vec<u8> {
    if !term.is_cursor_pending_wrap().unwrap_or(false) {
        return Vec::new();
    }
    let point = Point::Active(PointCoordinate { x, y: y as u32 });
    let Ok(cell_ref) = term.grid_ref(point) else { return Vec::new() };
    let Ok(cell) = cell_ref.cell() else { return Vec::new() };
    if cell.wide().map(|w| w != CellWide::Narrow).unwrap_or(true) {
        return Vec::new();
    }
    let mut chars = ['\0'; 16];
    let n = cell_ref.graphemes(&mut chars).unwrap_or(0);
    let text: String = if n == 0 { " ".into() } else { chars[..n].iter().collect() };
    let cell_style = cell_ref.style().unwrap_or_default();
    let cursor_style = term.cursor_style().unwrap_or_default();
    let mut out = sgr(&cell_style).into_bytes();
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(sgr(&cursor_style).as_bytes());
    out
}

/// A full SGR sequence for `st`: reset, then every attribute that is set.
pub(crate) fn sgr(st: &style::Style) -> String {
    let mut p: Vec<String> = vec!["0".into()];
    for (on, code) in [
        (st.bold, "1"),
        (st.faint, "2"),
        (st.italic, "3"),
        (st.blink, "5"),
        (st.inverse, "7"),
        (st.invisible, "8"),
        (st.strikethrough, "9"),
        (st.overline, "53"),
    ] {
        if on {
            p.push(code.into());
        }
    }
    match st.underline {
        style::Underline::None => {}
        style::Underline::Single => p.push("4".into()),
        style::Underline::Double => p.push("4:2".into()),
        style::Underline::Curly => p.push("4:3".into()),
        style::Underline::Dotted => p.push("4:4".into()),
        style::Underline::Dashed => p.push("4:5".into()),
        _ => {}
    }
    let color = |c: style::StyleColor, ext: &str, p: &mut Vec<String>| match c {
        style::StyleColor::None => {}
        style::StyleColor::Palette(i) => p.push(format!("{ext};5;{}", i.0)),
        style::StyleColor::Rgb(c) => p.push(format!("{ext};2;{};{};{}", c.r, c.g, c.b)),
    };
    color(st.fg_color, "38", &mut p);
    color(st.bg_color, "48", &mut p);
    color(st.underline_color, "58", &mut p);
    format!("\x1b[{}m", p.join(";"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(cols: u16, rows: u16) -> Screen<'static, 'static> {
        Screen::new(Terminal::new(Options { cols, rows, max_scrollback: 10_000 }).expect("terminal"))
    }

    fn cursor(t: &Terminal) -> (u16, u16) {
        (t.cursor_y().unwrap(), t.cursor_x().unwrap())
    }

    /// Scrollback and screen, row by row.
    fn all_rows(t: &Terminal) -> Vec<String> {
        plain_text(t).lines().map(|l| l.trim_end().to_string()).collect()
    }

    /// The transcript of a program at `cols`: numbered rows almost as wide as the terminal, each ending in `|`.
    fn transcript(cols: u16) -> Vec<String> {
        (1..=30).map(|i| format!("<{i:02}{}|", "-".repeat(cols as usize - 7))).collect()
    }

    /// A program that repaints itself in the normal screen after each resize, as Claude 2.1.358 does without its full-screen
    /// mode (home, `CSI 2 K` on each row, its last rows for the new width), leaves no row that holds two of its rows. Needs
    /// native/patches/ghostty-soft-wrap.patch: the plain library keeps the wrap of the erased rows and joins them.
    #[test]
    fn a_repaint_after_a_resize_never_joins_unrelated_rows() {
        let mut seed = 7u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n
        };
        for round in 0..200 {
            let mut t = Terminal::new(Options { cols: 100, rows: 12, max_scrollback: 1_000_000 }).unwrap();
            t.vt_write(transcript(100).join("\r\n").as_bytes());
            let mut sizes = vec![(100, 12)];
            for _ in 0..6 {
                let (cols, rows) = (40 + next(120) as u16, 6 + next(20) as u16);
                sizes.push((cols, rows));
                t.resize(cols, rows, 8, 16).unwrap();
                if next(4) == 0 {
                    // "/clear": the rows of the erased scrollback are used again
                    t.vt_write(b"\x1b[2J\x1b[3J\x1b[H");
                    t.vt_write(transcript(cols).join("\r\n").as_bytes());
                    continue;
                }
                let all = transcript(cols);
                let erase = vec!["\x1b[2K"; rows as usize].join("\x1b[1B");
                t.vt_write(format!("\x1b[H{erase}\x1b[H{}", all[all.len() - rows as usize..].join("\r\n")).as_bytes());
            }
            for row in all_rows(&t) {
                assert!(row.matches('<').count() <= 1 && !row.contains("|<"), "round {round}, sizes {sizes:?}: {row}");
            }
        }
    }

    #[test]
    fn the_snapshot_keeps_long_lines_with_autowrap_off() {
        let mut src = term(20, 6);
        src.vt_write(format!("{}\r\n\x1b[?7l$ ", "n".repeat(50)).as_bytes());
        let mut replica = term(20, 6);
        replica.vt_write(&snapshot(&src));
        assert_eq!((visible_lines(&replica), cursor(&replica)), (visible_lines(&src), cursor(&src)));
    }

    /// A replica that starts from the snapshot breaks and joins wrapped lines like the terminal it was taken from.
    #[test]
    fn the_snapshot_keeps_soft_wraps_for_later_resizes() {
        for script in [
            format!("one\r\n{}\r\nexactly twenty chars\r\nnext\r\nlast\r\nz", "y".repeat(50)),
            format!("{}\r\n\x1b[31m{}\x1b[0m\r\n$ ", "ab ".repeat(30), "c d".repeat(12)),
            format!("{}\r\nend\r\n{}", "\u{4e2d}\u{6587}x".repeat(11), "w".repeat(45)),
            format!("{}\x1b[2;1H", "q".repeat(70)),
        ] {
            let mut src = term(20, 6);
            src.vt_write(script.as_bytes());
            let mut replica = term(20, 6);
            replica.vt_write(&snapshot(&src));
            assert_eq!((visible_lines(&replica), cursor(&replica)), (visible_lines(&src), cursor(&src)), "{script:?}");
            for cols in [60, 33, 20, 11] {
                for t in [&mut src, &mut replica] {
                    t.resize(cols, 6, 8, 16).unwrap();
                }
                assert_eq!(all_rows(&replica), all_rows(&src), "{cols} columns, {script:?}");
                assert_eq!(cursor(&replica), cursor(&src), "{cols} columns, {script:?}");
            }
        }
    }

    /// Replaying the attach snapshot into a fresh terminal lands the cursor where the source's is,
    /// custom tab stops or not (they used to drag it to the last stop).
    #[test]
    fn the_snapshot_leaves_the_cursor_where_the_source_has_it() {
        for script in [
            // default tab stops, cursor mid-screen
            "hello\r\nworld\x1b[2;4H",
            // custom tab stops (clear all, set at 5/20/37), cursor before them
            "\x1b[3g\x1b[1;6H\x1bH\x1b[1;21H\x1bH\x1b[1;38H\x1bH\x1b[3;7Hxyz\x1b[3;2H",
            // styled text, cursor after it
            "\x1b[1;31mred\x1b[0m plain\x1b[5;10H",
        ] {
            let mut src = term(80, 24);
            src.vt_write(script.as_bytes());
            let snap = snapshot(&src);
            let mut replica = term(80, 24);
            replica.vt_write(&snap);
            assert_eq!(cursor(&replica), cursor(&src), "script {script:?}");
        }
    }

    /// With scrollback and blank rows under the cursor (a TUI that drew in the middle of the screen, a
    /// prompt after `clear`-less output), the snapshot must rebuild the SAME rows, not just the same
    /// cursor: a replica whose content sits one row lower than the source's draws every later
    /// cursor move (Ink's "cursor up N") on the wrong row.
    #[test]
    fn the_snapshot_keeps_the_rows_when_blank_rows_follow_the_cursor() {
        let mut script = String::new();
        for i in 1..=30 {
            script.push_str(&format!("line {i}\r\n"));
        }
        // Rows 4..6 blank, the cursor on row 3 (wrapped-line rows and a styled row above it).
        script.push_str("\x1b[1;31mred\x1b[0m\x1b[3;1H\x1b[Jprompt % \x1b[3;9H");
        for script in [script.as_str(), "a\r\nb\x1b[2J\x1b[H", "x\r\n\r\n\r\n\r\n\r\n\r\n\r\ny\x1b[2;1H\x1b[J"] {
            let mut src = term(40, 6);
            src.vt_write(script.as_bytes());
            let snap = snapshot(&src);
            let mut replica = term(40, 6);
            replica.vt_write(&snap);
            assert_eq!(visible_lines(&replica), visible_lines(&src), "rows differ for {script:?}");
            assert_eq!(cursor(&replica), cursor(&src), "cursor differs for {script:?}");
        }
    }

    /// A copy may be taken between any two bytes, also in the middle of an escape sequence or a character: the rest must
    /// not come out as text ("107;128m" on the operator's screen) and nothing it did may be missing.
    #[test]
    fn a_copy_taken_at_any_byte_goes_on_like_the_source() {
        let full_screen = concat!(
            "$ claude\r\n\x1b]0;\u{2733} title\x07\x1b[?1049h\x1b[2J\x1b[H\x1b[?2026h\x1b[38;2;255;107;128m-316\x1b[0m one\r\n\u{23bf} ",
            "\x1b[1mDeleted\x1b[22m \u{e7}al\u{131}\u{15f} \u{1f44d}\u{1f3fd}\x1b[?2026l\x1b[2;6r\x1b[6;1H\r\nscrolled\x1b[2S\x1b[r\x1b[8;1H",
            "\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\\x1b7\x1b[3;5H\x1b[38;5;9mred\x1b8 back\x1b[4;1H\x1b[2L\x1b[1;4H\x1b[3P",
            "\x1bP+q544e\x1b\\\x1b[7;1Hab\x1b[4b\x1b[7;30H\x1b[1K\x1b(0qqq\x1b(B end"
        );
        let normal = concat!("one\r\ntwo\x1b[31m red\x1b[0m\r\n", "\u{2500}\u{2500}\x1b[1A\x1b[2K\r\x1b[38;2;1;2;3mx\x1b[4;12Hy\x1b[0m\r\n");
        for script in [full_screen, normal] {
            let bytes = script.as_bytes();
            let mut bad = Vec::new();
            for cut in 0..=bytes.len() {
                let mut src = term(40, 9);
                src.vt_write(&bytes[..cut]);
                let mut replica = term(40, 9);
                replica.vt_write(&snapshot(&src));
                for t in [&mut src, &mut replica] {
                    t.vt_write(&bytes[cut..]);
                }
                if (visible_lines(&replica), cursor(&replica)) != (visible_lines(&src), cursor(&src)) {
                    bad.push((cut, String::from_utf8_lossy(&bytes[cut.saturating_sub(12)..cut]).into_owned()));
                }
            }
            assert!(bad.is_empty(), "{} of {} cuts differ: {bad:?}", bad.len(), bytes.len() + 1);
        }
    }

    /// Claude's input box: a full-width rule leaves the cursor in the deferred-wrap state. A replica
    /// attached from the snapshot must behave exactly like the source for whatever comes next, or
    /// an Ink redraw (cursor up N, erase line) lands one row off.
    #[test]
    fn the_snapshot_keeps_the_pending_wrap_state() {
        for style in ["", "\x1b[2;38;5;240m", "\x1b[1;48;2;10;20;30m"] {
        let rule = format!("{style}{}\x1b[0m", "\u{2500}".repeat(40));
        let script = format!("{rule}\r\n\u{276f} \r\n{rule}\x1b[2A\x1b[2K\r{rule}");
        let mut src = term(40, 10);
        src.vt_write(script.as_bytes());
        let snap = snapshot(&src);
        let mut replica = term(40, 10);
        replica.vt_write(&snap);
        assert_eq!(cursor(&replica), cursor(&src));
        for next in ["x", "\r\nx", "\u{131}\u{11f}\u{fc}"] {
            src.vt_write(next.as_bytes());
            replica.vt_write(next.as_bytes());
            assert_eq!(cursor(&replica), cursor(&src), "after {next:?}");
        }
        }
    }
}

fn mods_from(bits: u16) -> key::Mods {
    let mut m = key::Mods::empty();
    if bits & muya_proto::MOD_SHIFT != 0 {
        m |= key::Mods::SHIFT;
    }
    if bits & muya_proto::MOD_ALT != 0 {
        m |= key::Mods::ALT;
    }
    if bits & muya_proto::MOD_CTRL != 0 {
        m |= key::Mods::CTRL;
    }
    if bits & muya_proto::MOD_SUPER != 0 {
        m |= key::Mods::SUPER;
    }
    m
}

fn key_from(name: &str) -> Option<(key::Key, Option<char>)> {
    use key::Key as K;
    let k = match name {
        "enter" => K::Enter,
        "tab" => K::Tab,
        "backspace" => K::Backspace,
        "escape" => K::Escape,
        "space" => K::Space,
        "up" => K::ArrowUp,
        "down" => K::ArrowDown,
        "left" => K::ArrowLeft,
        "right" => K::ArrowRight,
        "home" => K::Home,
        "end" => K::End,
        "page_up" => K::PageUp,
        "page_down" => K::PageDown,
        "delete" => K::Delete,
        "insert" => K::Insert,
        "f1" => K::F1,
        "f2" => K::F2,
        "f3" => K::F3,
        "f4" => K::F4,
        "f5" => K::F5,
        "f6" => K::F6,
        "f7" => K::F7,
        "f8" => K::F8,
        "f9" => K::F9,
        "f10" => K::F10,
        "f11" => K::F11,
        "f12" => K::F12,
        _ => {
            let mut chars = name.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            let k = match c.to_ascii_lowercase() {
                'a'..='z' => {
                    let i = (c.to_ascii_lowercase() as u8 - b'a') as usize;
                    [
                        K::A,
                        K::B,
                        K::C,
                        K::D,
                        K::E,
                        K::F,
                        K::G,
                        K::H,
                        K::I,
                        K::J,
                        K::K,
                        K::L,
                        K::M,
                        K::N,
                        K::O,
                        K::P,
                        K::Q,
                        K::R,
                        K::S,
                        K::T,
                        K::U,
                        K::V,
                        K::W,
                        K::X,
                        K::Y,
                        K::Z,
                    ][i]
                }
                _ => K::Unidentified,
            };
            return Some((k, Some(c)));
        }
    };
    Some((k, None))
}

fn encode_key(term: &Terminal, name: &str, mods: u16, text: Option<&str>) -> Vec<u8> {
    let Some((k, ch)) = key_from(name) else {
        return text.map(|t| t.as_bytes().to_vec()).unwrap_or_default();
    };
    let (Ok(mut enc), Ok(mut ev)) = (key::Encoder::new(), key::Event::new()) else {
        return Vec::new();
    };
    enc.set_options_from_terminal(term);
    ev.set_action(key::Action::Press)
        .set_key(k)
        .set_mods(mods_from(mods));
    if let Some(c) = ch {
        ev.set_unshifted_codepoint(c.to_ascii_lowercase());
    }
    let utf8 = text.map(str::to_owned).or_else(|| {
        ch.filter(|_| mods & (muya_proto::MOD_CTRL | muya_proto::MOD_SUPER) == 0)
            .map(String::from)
    });
    ev.set_utf8(utf8);
    let mut out = Vec::new();
    let _ = enc.encode_to_vec(&ev, &mut out);
    out
}

#[allow(clippy::too_many_arguments)]
fn encode_mouse(
    term: &Terminal,
    cols: u16,
    rows: u16,
    col: u16,
    row: u16,
    button: &str,
    action: &str,
    mods: u16,
) -> Vec<u8> {
    // Cells are addressed in a virtual 10x20 px grid; only the cell matters for the encoding.
    let (cw, ch) = (10u32, 20u32);
    let (Ok(mut enc), Ok(mut ev)) = (mouse::Encoder::new(), mouse::Event::new()) else {
        return Vec::new();
    };
    enc.set_options_from_terminal(term);
    enc.set_size(mouse::EncoderSize {
        screen_width: cols as u32 * cw,
        screen_height: rows as u32 * ch,
        cell_width: cw,
        cell_height: ch,
        padding_top: 0,
        padding_bottom: 0,
        padding_right: 0,
        padding_left: 0,
    });
    let action = match action {
        "release" => mouse::Action::Release,
        "motion" => mouse::Action::Motion,
        _ => mouse::Action::Press,
    };
    let button = match button {
        "left" => Some(mouse::Button::Left),
        "middle" => Some(mouse::Button::Middle),
        "right" => Some(mouse::Button::Right),
        "wheel_up" => Some(mouse::Button::Four),
        "wheel_down" => Some(mouse::Button::Five),
        _ => None,
    };
    ev.set_action(action)
        .set_button(button)
        .set_mods(mods_from(mods))
        .set_position(mouse::Position {
            x: (col as u32 * cw + cw / 2) as f32,
            y: (row as u32 * ch + ch / 2) as f32,
        });
    let mut out = Vec::new();
    let _ = enc.encode_to_vec(&ev, &mut out);
    out
}

/// The visible rows as text, right-trimmed (what `readScreenLines` gives the TypeScript parser).
fn visible_lines(term: &Terminal) -> Vec<String> {
    use libghostty_vt::render::{CellIterator, RenderState, RowIterator};
    let mut out = Vec::new();
    let (Ok(mut st), Ok(mut rows), Ok(mut cells)) =
        (RenderState::new(), RowIterator::new(), CellIterator::new())
    else {
        return out;
    };
    let Ok(snap) = st.update(term) else {
        return out;
    };
    let Ok(mut it) = rows.update(&snap) else {
        return out;
    };
    while let Some(row) = it.next() {
        let mut line = String::new();
        if let Ok(mut ci) = cells.update(row) {
            while let Some(c) = ci.next() {
                let g = c.graphemes().unwrap_or_default();
                if g.is_empty() {
                    line.push(' ');
                } else {
                    line.extend(g);
                }
            }
        }
        out.push(line.trim_end().to_owned());
    }
    out
}

/// The visible screen as `ready` reads it.
pub fn cells(term: &Terminal) -> crate::ready::Screen {
    use crate::ready::{Cell, Color, Screen};
    use libghostty_vt::render::{CellIterator, RenderState, RowIterator};
    let mut out = Screen::default();
    let (Ok(mut st), Ok(mut rows), Ok(mut cells)) = (RenderState::new(), RowIterator::new(), CellIterator::new()) else { return out };
    let Ok(snap) = st.update(term) else { return out };
    out.cursor = snap.cursor_viewport().ok().flatten().filter(|_| snap.cursor_visible().unwrap_or(false)).map(|c| (c.x, c.y));
    let Ok(mut it) = rows.update(&snap) else { return out };
    let color = |c: style::StyleColor| match c {
        style::StyleColor::None => Color::None,
        style::StyleColor::Palette(i) => Color::Palette(i.0),
        style::StyleColor::Rgb(c) => Color::Rgb(c.r, c.g, c.b),
    };
    while let Some(row) = it.next() {
        let mut line = Vec::new();
        if let Ok(mut ci) = cells.update(row) {
            while let Some(c) = ci.next() {
                let st = c.style().unwrap_or_default();
                line.push(Cell { text: c.graphemes().unwrap_or_default().into_iter().collect(), wide: c.raw_cell().and_then(|r| r.wide()).is_ok_and(|w| w == CellWide::Wide), bold: st.bold, faint: st.faint, inverse: st.inverse, fg: color(st.fg_color), bg: color(st.bg_color) });
            }
        }
        out.rows.push(line);
    }
    out
}

/// Fingerprint of the visible screen (cells: text, colors, style; cursor) for tests and
/// `muyactl doctor`.
fn fingerprint(term: &Terminal) -> String {
    use libghostty_vt::render::{CellIterator, RenderState, RowIterator};
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let (Ok(mut st), Ok(mut rows), Ok(mut cells)) =
        (RenderState::new(), RowIterator::new(), CellIterator::new())
    else {
        return String::new();
    };
    let Ok(snap) = st.update(term) else {
        return String::new();
    };
    format!(
        "{:?}",
        snap.cursor_viewport().ok().flatten().map(|c| (c.x, c.y))
    )
    .hash(&mut h);
    let Ok(mut it) = rows.update(&snap) else {
        return String::new();
    };
    while let Some(row) = it.next() {
        let Ok(mut ci) = cells.update(row) else { break };
        while let Some(c) = ci.next() {
            c.graphemes().unwrap_or_default().hash(&mut h);
            format!(
                "{:?}{:?}{:?}",
                c.fg_color().ok().flatten(),
                c.bg_color().ok().flatten(),
                c.style().ok()
            )
            .hash(&mut h);
        }
    }
    format!("{:016x}", h.finish())
}

/// Shared slot for the actor's channel; dropped sessions leave `None`.
pub type Handle = Arc<Mutex<Sender<Cmd>>>;
