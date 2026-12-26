//! A terminal that can be copied between any two bytes of its output. The formatter gives what is on the screen; it knows
//! nothing of an escape sequence or character that has only half arrived, nor of the cursor a program saved. A copy without
//! them prints the second half as text (`107;128m`) and loses what the sequence did, and a program that repaints only what
//! changed (Claude's full screen) never corrects it.

use libghostty_vt::terminal::{Mode, ModeKind};
use libghostty_vt::{style::Style, Terminal};

/// Longer strings (images) keep their start only: the copy skips the rest of the string instead of printing it.
const KEEP: usize = 256 * 1024;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum State {
    #[default]
    Ground,
    /// Bytes of the character still to come.
    Char(u8),
    Escape,
    Csi,
    /// OSC (`true`, a BEL ends it too), DCS, APC, PM, SOS.
    Text(bool),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mark {
    SaveCursor,
    /// `CSI s`: the same, unless left and right margins are on.
    SaveCursorCsi,
    Reset,
}

/// The bytes since the last complete sequence or character.
#[derive(Default)]
struct Unfinished {
    state: State,
    bytes: Vec<u8>,
}

impl Unfinished {
    fn end(&mut self) {
        self.state = State::Ground;
        self.bytes.clear();
    }

    fn start(&mut self, state: State, b: u8) {
        self.state = state;
        self.bytes.clear();
        self.bytes.push(b);
    }

    /// Takes one byte; answers what the sequence it ends does to the saved cursor.
    fn push(&mut self, b: u8) -> Option<Mark> {
        match (self.state, b) {
            (_, 0x1b) => self.start(State::Escape, b),
            (State::Escape | State::Csi | State::Text(_), 0x18 | 0x1a) => self.end(),
            (State::Char(1), 0x80..=0xbf) => self.end(),
            (State::Char(n), 0x80..=0xbf) => {
                self.state = State::Char(n - 1);
                self.bytes.push(b);
            }
            (State::Ground | State::Char(_), 0xc2..=0xdf) => self.start(State::Char(1), b),
            (State::Ground | State::Char(_), 0xe0..=0xef) => self.start(State::Char(2), b),
            (State::Ground | State::Char(_), 0xf0..=0xf4) => self.start(State::Char(3), b),
            (State::Ground, _) => {}
            (State::Char(_), _) => self.end(),
            // Control characters inside a sequence have already taken effect.
            (State::Escape | State::Csi, 0..=0x1f | 0x7f) => {}
            (State::Escape, _) => {
                self.bytes.push(b);
                match (self.bytes.len(), b) {
                    (2, b'[') => self.state = State::Csi,
                    (2, b']') => self.state = State::Text(true),
                    (2, b'P' | b'X' | b'^' | b'_') => self.state = State::Text(false),
                    (_, 0x20..=0x2f) => {}
                    (len, _) => {
                        self.end();
                        return match (len, b) {
                            (2, b'7') => Some(Mark::SaveCursor),
                            (2, b'c') => Some(Mark::Reset),
                            _ => None,
                        };
                    }
                }
            }
            (State::Csi, 0x40..=0x7e) => {
                let save = b == b's' && self.bytes.len() == 2;
                self.end();
                return save.then_some(Mark::SaveCursorCsi);
            }
            (State::Csi, _) => self.keep(b),
            (State::Text(true), 0x07) => self.end(),
            (State::Text(_), _) => self.keep(b),
        }
        None
    }

    fn keep(&mut self, b: u8) {
        if self.bytes.len() < KEEP {
            self.bytes.push(b);
        }
    }
}

struct Saved {
    x: u16,
    y: u16,
    style: Style,
}

pub(crate) struct Screen<'a, 'b> {
    term: Terminal<'a, 'b>,
    unfinished: Unfinished,
    /// Per screen: the normal one, the alternate one.
    saved: [Option<Saved>; 2],
}

impl<'a, 'b> std::ops::Deref for Screen<'a, 'b> {
    type Target = Terminal<'a, 'b>;
    fn deref(&self) -> &Self::Target {
        &self.term
    }
}

impl std::ops::DerefMut for Screen<'_, '_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.term
    }
}

impl<'a, 'b> Screen<'a, 'b> {
    pub(crate) fn new(term: Terminal<'a, 'b>) -> Self {
        Screen { term, unfinished: Unfinished::default(), saved: [None, None] }
    }

    pub(crate) fn vt_write(&mut self, data: &[u8]) {
        let (mut from, mut i) = (0, 0);
        while i < data.len() {
            if self.unfinished.state == State::Ground {
                match data[i..].iter().position(|&b| b == 0x1b || b >= 0x80) {
                    Some(n) => i += n,
                    None => break,
                }
            }
            let mark = self.unfinished.push(data[i]);
            i += 1;
            if let Some(mark) = mark {
                self.term.vt_write(&data[from..i]);
                from = i;
                self.mark(mark);
            }
        }
        self.term.vt_write(&data[from..]);
    }

    /// Bytes that are not the program's own, between two of the program's: a sequence that is under way goes on after them.
    pub(crate) fn insert(&mut self, data: &[u8]) {
        let rest = std::mem::take(&mut self.unfinished.bytes);
        self.unfinished.end();
        self.vt_write(data);
        self.vt_write(&rest);
    }

    fn mark(&mut self, mark: Mark) {
        let alternate = !self.term.active_screen().is_ok_and(|s| s == libghostty_vt::screen::Screen::Primary);
        match mark {
            Mark::Reset => self.saved = [None, None],
            Mark::SaveCursorCsi if self.term.mode(Mode::new(69, ModeKind::Dec)).unwrap_or(false) => {}
            Mark::SaveCursor | Mark::SaveCursorCsi => {
                if let (Ok(x), Ok(y)) = (self.term.cursor_x(), self.term.cursor_y()) {
                    self.saved[alternate as usize] = Some(Saved { x, y, style: self.term.cursor_style().unwrap_or_default() });
                }
            }
        }
    }

    /// The stream that saves the cursor again where the program did; the cursor's own place and style must follow it.
    pub(crate) fn save_cursor_again(&self) -> Vec<u8> {
        let alternate = !self.term.active_screen().is_ok_and(|s| s == libghostty_vt::screen::Screen::Primary);
        let Some(s) = &self.saved[alternate as usize] else { return Vec::new() };
        if self.term.mode(Mode::ORIGIN).unwrap_or(false) {
            return Vec::new();
        }
        let now = self.term.cursor_style().unwrap_or_default();
        format!("\x1b[{};{}H{}\x1b7{}", s.y as u32 + 1, s.x as u32 + 1, crate::actor::sgr(&s.style), crate::actor::sgr(&now)).into_bytes()
    }

    /// What has arrived of a sequence or character that is not complete; it ends a copy, so the next byte completes it there too.
    pub(crate) fn unfinished(&self) -> &[u8] {
        &self.unfinished.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(bytes: &[u8]) -> Vec<u8> {
        let mut u = Unfinished::default();
        for &b in bytes {
            u.push(b);
        }
        u.bytes
    }

    #[test]
    fn only_what_is_not_complete_is_kept() {
        for (stream, rest) in [
            (&b"abc"[..], &b""[..]),
            (b"a\x1b", b"\x1b"),
            (b"a\x1b[38;2;255;", b"\x1b[38;2;255;"),
            (b"a\x1b[38;2;255;107;128m-3", b""),
            (b"\x1b[1\r\n;2", b"\x1b[1;2"),
            (b"\x1b[1;\x18x", b""),
            (b"\x1b(", b"\x1b("),
            (b"\x1b(B", b""),
            (b"\x1b]0;ti", b"\x1b]0;ti"),
            (b"\x1b]0;ti\x07", b""),
            (b"\x1b]0;ti\x1b\\", b""),
            (b"\x1bPq\x07x", b"\x1bPq\x07x"),
            (b"\xe2\x94", b"\xe2\x94"),
            (b"\xe2\x94\x80", b""),
            (b"\xe2\x1b[", b"\x1b["),
            (b"\xf0\x9f\x91", b"\xf0\x9f\x91"),
            (b"\xe2x", b""),
            (b"\xff\x80", b""),
        ] {
            assert_eq!(left(stream), rest, "{:?}", String::from_utf8_lossy(stream));
        }
        assert_eq!(left(&[b"\x1b_G".as_slice(), &vec![b'A'; KEEP * 2]].concat()).len(), KEEP);
    }
}
