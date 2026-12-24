//! Records what an agent program really draws, for `tests/fixtures/screens/<program>` (docs/prd-background-agent-notify.md AC-4). Run it when a
//! program changed its looks; see the README beside the screens. It types only what the steps say.
//!
//!     MUYA_RECORD_COMMAND='exec /bin/sh /tmp/x/run.sh' MUYA_RECORD_STEPS=/tmp/x/steps.json MUYA_RECORD_OUT=/tmp/x/out \
//!       cargo test -p muyad --features test-hooks --test screens_record -- --ignored --nocapture
//!
//! Steps: `{"text": "…"}`, `{"paste": "…"}`, `{"key": "enter", "mods": 0}`, `{"for": "text on the screen", "ms": 20000}`, `{"ms": 500}`,
//! `{"save": "name"}`, `{"run": "command"}`.

mod common;

use common::*;
use muya_proto::Control;
use muyad::ready::{Cell, Color, Screen};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Escape sequences that draw `s` again on a cleared terminal of the same size.
fn vt(s: &Screen) -> String {
    let color = |c: Color, n: u8| match c {
        Color::None => String::new(),
        Color::Palette(i) => format!(";{n};5;{i}"),
        Color::Rgb(r, g, b) => format!(";{n};2;{r};{g};{b}"),
    };
    let style = |c: &Cell| format!("\x1b[0{}{}{}{}{}m", if c.bold { ";1" } else { "" }, if c.faint { ";2" } else { "" }, if c.inverse { ";7" } else { "" }, color(c.fg, 38), color(c.bg, 48));
    let mut out = String::new();
    for (y, row) in s.rows.iter().enumerate() {
        let used = row.iter().rposition(|c| *c != Cell::default()).map_or(0, |i| i + 1);
        let mut last = "\x1b[0m".to_string();
        let mut x = 0;
        let mut line = String::new();
        while x < used {
            let c = &row[x];
            let now = style(c);
            if now != last {
                line += if now == "\x1b[0m" { "\x1b[0m" } else { &now };
                last = now;
            }
            // Nothing after a wide character: the terminal takes two cells for it.
            let wide = c.wide;
            line += if c.text.is_empty() { " " } else { &c.text };
            x += if wide { 2 } else { 1 };
        }
        if last != "\x1b[0m" {
            line += "\x1b[0m";
        }
        if !line.is_empty() {
            out += &format!("\x1b[{};1H{line}\n", y + 1);
        }
    }
    out + &s.cursor.map_or("\x1b[?25l".into(), |(x, y)| format!("\x1b[{};{}H", y + 1, x + 1))
}

#[test]
#[ignore = "starts a real program; see the head of this file"]
fn record() {
    fake_home();
    let need = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("set {k}"));
    let (command, out) = (need("MUYA_RECORD_COMMAND"), PathBuf::from(need("MUYA_RECORD_OUT")));
    let steps: Vec<Value> = serde_json::from_slice(&std::fs::read(need("MUYA_RECORD_STEPS")).unwrap()).unwrap();
    let size = std::env::var("MUYA_RECORD_SIZE").unwrap_or("100x30".into());
    let (cols, rows) = size.split_once('x').map(|(c, r)| (c.parse().unwrap(), r.parse().unwrap())).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    let dir = PathBuf::from(format!("/tmp/mrec-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("p.sock");
    let _ptyd = Ptyd::start(&Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ptyd"), &sock, &[]);
    let m = muyad::Muyad::connect(&sock, "0.1.0+0.0.0").unwrap();
    let (id, _) = m.spawn(vec!["/bin/sh".into(), "-c".into(), command], "/tmp".into(), vec![], cols, rows).unwrap();
    let mut app = App::connect(&m, 1);
    for s in &steps {
        let ms = Duration::from_millis(s["ms"].as_u64().unwrap_or(400));
        if let Some(t) = s["text"].as_str() {
            app.input(id, t.as_bytes());
        }
        if let Some(t) = s["paste"].as_str() {
            app.send(Control::Paste { id, text: t.into() });
        }
        if let Some(k) = s["key"].as_str() {
            app.send(Control::Key { id, key: k.into(), mods: s["mods"].as_u64().unwrap_or(0) as u16, text: None });
        }
        if let Some(c) = s["run"].as_str() {
            let o = std::process::Command::new("/bin/sh").args(["-c", c]).output().unwrap();
            println!("{c}\n{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        }
        if let Some(t) = s["for"].as_str() {
            let end = std::time::Instant::now() + ms;
            while !text(&m, id).contains(t) {
                if std::time::Instant::now() > end {
                    println!("never seen: {t:?}");
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            std::thread::sleep(Duration::from_millis(300));
        } else {
            std::thread::sleep(ms);
        }
        app.pump(Duration::from_millis(10));
        if let Some(n) = s["save"].as_str() {
            let (screen, state) = m.screen_cells(id).unwrap();
            std::fs::write(out.join(format!("{n}.vt")), vt(&screen)).unwrap();
            println!("=== {n} cursor {:?} state {state}\n{}", screen.cursor, screen.lines().join("\n"));
        }
    }
    let _ = m.close_terminal(id);
    std::thread::sleep(Duration::from_millis(300));
    let _ = std::fs::remove_dir_all(&dir);
}
