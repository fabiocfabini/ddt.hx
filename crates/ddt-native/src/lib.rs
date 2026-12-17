//! ddt native module: a PTY plus a VT100 screen (vt100) that a Steel
//! component draws inside Helix. Exposed to Scheme as `ddt/native` via
//! `#%require-dylib "libddt_native"`.

use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex};

use abi_stable::std_types::RString;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use steel::rvals::Custom;
use steel::steel_vm::ffi::{FFIModule, FFIValue, RegisterFFIFn};

pub mod hooks;
pub mod keys;
pub mod mouse;

use hooks::Hooks;

/// Lines of history kept per terminal.
const SCROLLBACK: usize = 5000;

steel::declare_module!(create_module);

fn create_module() -> FFIModule {
    let mut module = FFIModule::new("ddt/native");
    module
        .register_fn("term-spawn", Term::spawn)
        .register_fn("term-key!", Term::key)
        .register_fn("term-mouse!", Term::mouse)
        .register_fn("term-paste!", Term::paste)
        .register_fn("term-write!", Term::write_text)
        .register_fn("term-resize!", Term::resize)
        .register_fn("term-take-dirty!", Term::take_dirty)
        .register_fn("term-exit-code", Term::exit_code)
        .register_fn("term-cursor", Term::cursor)
        .register_fn("term-runs", Term::runs)
        .register_fn("term-kill!", Term::kill)
        .register_fn("term-scroll!", Term::scroll)
        .register_fn("term-scroll-offset", Term::scroll_offset)
        .register_fn("term-wheel-mode", Term::wheel_mode)
        .register_fn("term-title", Term::title)
        .register_fn("term-take-request!", Term::take_request)
        .register_fn("term-take-clipboard!", Term::take_clipboard)
        .register_fn("term-select!", Term::select)
        .register_fn("term-select-clear!", Term::select_clear)
        .register_fn("term-selection-text", Term::selection_text)
        .register_fn("ddt-request-host!", host_request);
    module
}

/// `(ddt-request-host! name)`: ask the editor drawing this terminal (a host
/// Helix running ddt) for `name`, e.g. "shell". Writes a private OSC to the
/// controlling terminal; other terminals ignore it.
fn host_request(name: String) -> bool {
    std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/tty")
        .and_then(|mut tty| {
            tty.write_all(&hooks::request_bytes(&name))?;
            tty.flush()
        })
        .is_ok()
}

struct State {
    parser: vt100::Parser<Hooks>,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn portable_pty::ChildKiller + Send + Sync>,
    dirty: bool,
    exit: Option<i32>,
    /// Set by the reader at EOF; the exit code is reported only after it.
    eof: bool,
    /// The foreground process group that last changed the key protocol.
    /// The protocol holds only while it stays in the foreground: a program
    /// that dies without popping its kitty flags doesn't leave the shell
    /// with them.
    protocol_owner: Option<i32>,
    /// Selected text on the visible screen: first and last cell (row, col),
    /// both included, in reading order. Drawn reversed.
    selection: Option<((u16, u16), (u16, u16))>,
}

impl State {
    fn send(&mut self, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return false;
        }
        // Typing ends a selection and snaps the view back to the live screen.
        self.clear_selection();
        if self.parser.screen().scrollback() > 0 {
            self.parser.screen_mut().set_scrollback(0);
            self.dirty = true;
        }
        self.writer.write_all(bytes).is_ok() && self.writer.flush().is_ok()
    }

    fn clear_selection(&mut self) {
        if self.selection.take().is_some() {
            self.dirty = true;
        }
    }

    /// Note who changed the key protocol, after output was processed.
    fn note_protocol_owner(&mut self) {
        let hooks = self.parser.callbacks_mut();
        if std::mem::take(&mut hooks.protocol_changed) {
            self.protocol_owner = self.master.process_group_leader();
        }
    }

    /// The key protocol in force: the requested one while its owner is in
    /// the foreground, else the legacy encoding.
    fn protocol(&mut self) -> keys::Protocol {
        let proto = self.parser.callbacks().protocol();
        if proto != keys::Protocol::default()
            && self.master.process_group_leader() != self.protocol_owner
        {
            self.parser.callbacks_mut().reset_protocol();
            return keys::Protocol::default();
        }
        proto
    }
}

/// Lines of history the parser holds. vt100 only exposes this through
/// `set_scrollback`, which clamps: callers restore the offset afterwards.
fn history_len(parser: &mut vt100::Parser<Hooks>) -> usize {
    parser.screen_mut().set_scrollback(usize::MAX);
    parser.screen().scrollback()
}

fn nz(n: usize) -> NonZeroU16 {
    NonZeroU16::new(n.clamp(1, u16::MAX as usize) as u16).unwrap()
}

#[derive(Clone)]
pub struct Term(Arc<Mutex<State>>);

impl Custom for Term {}

impl Term {
    /// `(term-spawn (list "prog" "arg" ...) rows cols cwd env)`: cwd "" is
    /// Helix's current directory; env is a list of "NAME=value" added to
    /// Helix's environment.
    fn spawn(
        argv: Vec<String>,
        rows: usize,
        cols: usize,
        cwd: String,
        env: Vec<String>,
    ) -> Result<Term, String> {
        let cwd = if cwd.is_empty() {
            std::env::current_dir().ok()
        } else {
            Some(cwd.into())
        };
        Self::spawn_in(argv, rows, cols, cwd, &env)
    }

    fn spawn_in(
        argv: Vec<String>,
        rows: usize,
        cols: usize,
        cwd: Option<std::path::PathBuf>,
        env: &[String],
    ) -> Result<Term, String> {
        let (prog, args) = argv.split_first().ok_or("empty command")?;
        let (rows, cols) = (nz(rows), nz(cols));
        let size = PtySize {
            rows: rows.get(),
            cols: cols.get(),
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = native_pty_system()
            .openpty(size)
            .map_err(|e| format!("openpty: {e}"))?;
        let path = std::env::var_os("PATH");
        let program = resolve_program(prog, path.as_deref())
            .ok_or_else(|| format!("`{prog}` wasn't found on your PATH"))?;
        let mut cmd = CommandBuilder::new(program);
        cmd.args(args);
        if let Some(cwd) = cwd {
            cmd.cwd(cwd);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("HX_DDT", "1");
        for kv in env {
            if let Some((k, v)) = kv.split_once('=') {
                cmd.env(k, v);
            }
        }
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("spawn {prog}: {e}"))?;
        drop(pair.slave);
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("pty reader: {e}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("pty writer: {e}"))?;
        let killer = child.clone_killer();
        let state = Arc::new(Mutex::new(State {
            parser: vt100::Parser::new_with_callbacks(rows, cols, SCROLLBACK, Hooks::default()),
            writer,
            master: pair.master,
            killer,
            dirty: true,
            exit: None,
            eof: false,
            protocol_owner: None,
            selection: None,
        }));

        let st = state.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 65536];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut s = st.lock().unwrap();
                        // Keep the lines the user scrolled to in view while
                        // output flows.
                        let offset = s.parser.screen().scrollback();
                        let before = if offset > 0 {
                            history_len(&mut s.parser)
                        } else {
                            0
                        };
                        s.parser.process(&buf[..n]);
                        if offset > 0 {
                            let added = history_len(&mut s.parser).saturating_sub(before);
                            s.parser.screen_mut().set_scrollback(offset + added);
                        }
                        s.note_protocol_owner();
                        let replies = std::mem::take(&mut s.parser.callbacks_mut().replies);
                        if !replies.is_empty() {
                            let _ = s.writer.write_all(&replies);
                            let _ = s.writer.flush();
                        }
                        s.dirty = true;
                    }
                }
            }
            let mut s = st.lock().unwrap();
            s.eof = true;
            s.dirty = true;
        });

        let st = state.clone();
        std::thread::spawn(move || {
            let code = wait_code(&mut *child);
            let mut s = st.lock().unwrap();
            s.exit = Some(code);
            s.dirty = true;
        });

        Ok(Term(state))
    }

    /// `(term-key! t name char mods)`: name is "char", "enter", "f5", ...;
    /// mods are Helix's KeyModifiers bits.
    fn key(&self, name: String, ch: String, mods: isize) -> bool {
        let mut s = self.0.lock().unwrap();
        let app_cursor = s.parser.screen().application_cursor();
        let proto = s.protocol();
        let bytes = keys::encode(&name, ch.chars().next(), mods as u8, app_cursor, proto);
        s.send(&bytes)
    }

    /// `(term-mouse! t kind row col mods)`: kind as Helix's `event-mouse-kind`,
    /// row/col 0-based inside the terminal. #f when the program didn't ask
    /// for mouse reports (or not for this kind).
    fn mouse(&self, kind: isize, row: isize, col: isize, mods: isize) -> bool {
        let mut s = self.0.lock().unwrap();
        let screen = s.parser.screen();
        let bytes = mouse::encode(
            kind as u8,
            row.max(0) as u16,
            col.max(0) as u16,
            mods as u8,
            screen.mouse_protocol_mode(),
            screen.mouse_protocol_encoding(),
        );
        s.send(&bytes)
    }

    fn paste(&self, text: String) -> bool {
        let mut s = self.0.lock().unwrap();
        let bracketed = s.parser.screen().bracketed_paste();
        let mut out = Vec::new();
        if bracketed {
            out.extend_from_slice(b"\x1b[200~");
        }
        out.extend_from_slice(text.replace("\r\n", "\r").replace('\n', "\r").as_bytes());
        if bracketed {
            out.extend_from_slice(b"\x1b[201~");
        }
        s.send(&out)
    }

    /// `(term-write! t text)`: type `text` as is (newlines become Enter).
    fn write_text(&self, text: String) -> bool {
        let mut s = self.0.lock().unwrap();
        let bytes = text.replace("\r\n", "\r").replace('\n', "\r");
        s.send(bytes.as_bytes())
    }

    fn resize(&self, rows: usize, cols: usize) {
        let mut s = self.0.lock().unwrap();
        let (rows, cols) = (nz(rows), nz(cols));
        if s.parser.screen().size() == (rows, cols) {
            return;
        }
        s.parser.set_size(rows, cols);
        s.selection = None;
        let _ = s.master.resize(PtySize {
            rows: rows.get(),
            cols: cols.get(),
            pixel_width: 0,
            pixel_height: 0,
        });
        s.dirty = true;
    }

    fn take_dirty(&self) -> bool {
        let mut s = self.0.lock().unwrap();
        std::mem::replace(&mut s.dirty, false)
    }

    /// Exit code once the program has exited and its output is drained.
    fn exit_code(&self) -> Option<isize> {
        let s = self.0.lock().unwrap();
        match (s.exit, s.eof) {
            (Some(c), true) => Some(c as isize),
            _ => None,
        }
    }

    fn kill(&self) {
        let _ = self.0.lock().unwrap().killer.kill();
    }

    /// `(term-scroll! t delta)`: move the view `delta` lines into history
    /// (negative: back towards the live screen). Returns the new offset.
    fn scroll(&self, delta: isize) -> isize {
        let mut s = self.0.lock().unwrap();
        let cur = s.parser.screen().scrollback() as isize;
        let want = (cur + delta).max(0) as usize;
        // The selection is of the cells on screen: they change.
        s.selection = None;
        s.parser.screen_mut().set_scrollback(want);
        s.dirty = true;
        s.parser.screen().scrollback() as isize
    }

    /// Lines the view is scrolled back (0: the live screen).
    fn scroll_offset(&self) -> isize {
        self.0.lock().unwrap().parser.screen().scrollback() as isize
    }

    /// What the mouse wheel should do: "report" (the program wants mouse
    /// events), "arrows" (a full-screen program without mouse support, like
    /// `less`) or "history" (scroll back through the output).
    fn wheel_mode(&self) -> String {
        let s = self.0.lock().unwrap();
        let screen = s.parser.screen();
        if screen.mouse_protocol_mode() != vt100::MouseProtocolMode::None {
            "report".into()
        } else if screen.alternate_screen() {
            "arrows".into()
        } else {
            "history".into()
        }
    }

    /// The window title the program set (OSC 0/2), or #f.
    fn title(&self) -> Option<String> {
        self.0.lock().unwrap().parser.callbacks().title.clone()
    }

    /// `(term-take-request! t)`: the oldest pending host request, or #f.
    fn take_request(&self) -> Option<String> {
        let mut s = self.0.lock().unwrap();
        let reqs = &mut s.parser.callbacks_mut().requests;
        (!reqs.is_empty()).then(|| reqs.remove(0))
    }

    /// `(term-take-clipboard! t)`: text the program copied (OSC 52), or #f.
    fn take_clipboard(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap()
            .parser
            .callbacks_mut()
            .clipboard
            .take()
    }

    /// `(term-select! t row col row col)`: select from one cell to another
    /// (either order, both included; clamped to the screen).
    fn select(&self, r0: isize, c0: isize, r1: isize, c1: isize) {
        let mut s = self.0.lock().unwrap();
        let (rows, cols) = s.parser.screen().size();
        let clamp = |r: isize, c: isize| {
            (
                r.clamp(0, rows.get() as isize - 1) as u16,
                c.clamp(0, cols.get() as isize - 1) as u16,
            )
        };
        let (a, b) = (clamp(r0, c0), clamp(r1, c1));
        s.selection = Some(if a <= b { (a, b) } else { (b, a) });
        s.dirty = true;
    }

    fn select_clear(&self) {
        self.0.lock().unwrap().clear_selection();
    }

    /// The selected text (trailing blanks of each line dropped), or #f.
    fn selection_text(&self) -> Option<String> {
        let s = self.0.lock().unwrap();
        let ((r0, c0), (r1, c1)) = s.selection?;
        let text = selected_text(s.parser.screen(), (r0, c0), (r1, c1));
        (!text.is_empty()).then_some(text)
    }

    /// `#(row col visible?)`. Hidden while scrolled back.
    fn cursor(&self) -> Vec<FFIValue> {
        let s = self.0.lock().unwrap();
        let screen = s.parser.screen();
        let (r, c) = screen.cursor_position();
        vec![
            FFIValue::IntV(r as isize),
            FFIValue::IntV(c as isize),
            FFIValue::BoolV(!screen.hide_cursor() && screen.scrollback() == 0),
        ]
    }

    /// The visible screen as styled runs: a flat vector of
    /// `#(row col text fg bg flags)`. Colours: -1 default, 0-255 indexed,
    /// 256 + 0xRRGGBB truecolour. Flags: 1 bold, 2 italic, 4 underline,
    /// 8 inverse, 16 dim.
    fn runs(&self) -> Vec<FFIValue> {
        let s = self.0.lock().unwrap();
        render::runs(s.parser.screen(), s.selection)
            .into_iter()
            .map(|r| {
                FFIValue::Vector(
                    vec![
                        FFIValue::IntV(r.row as isize),
                        FFIValue::IntV(r.col as isize),
                        FFIValue::StringV(RString::from(r.text)),
                        FFIValue::IntV(r.fg as isize),
                        FFIValue::IntV(r.bg as isize),
                        FFIValue::IntV(r.flags as isize),
                    ]
                    .into(),
                )
            })
            .collect()
    }
}

/// `prog` as a path: as given if it has a `/`, else the first executable
/// file of that name on `path`. portable-pty would look in the current
/// directory first, so a project with a `docker` folder would run that.
fn resolve_program(prog: &str, path: Option<&std::ffi::OsStr>) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    if prog.contains('/') {
        return Some(prog.into());
    }
    std::env::split_paths(path?)
        .map(|dir| dir.join(prog))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

fn selected_text(screen: &vt100::Screen, (r0, c0): (u16, u16), (r1, c1): (u16, u16)) -> String {
    // contents_between stops before its end column; a wide character's
    // second half counts as the character.
    let text = screen.contents_between(r0, c0, r1, c1 + 1);
    let lines: Vec<&str> = text.split('\n').map(str::trim_end).collect();
    // Blank rows past the end of the text are not part of it.
    lines.join("\n").trim_end_matches('\n').to_string()
}

fn wait_code(child: &mut (dyn Child + Send + Sync)) -> i32 {
    match child.wait() {
        Ok(status) => status.exit_code() as i32,
        Err(_) => 1,
    }
}

pub mod render {
    pub struct Run {
        pub row: u16,
        pub col: u16,
        pub text: String,
        pub fg: i64,
        pub bg: i64,
        pub flags: u8,
    }

    fn color(c: vt100::Color) -> i64 {
        match c {
            vt100::Color::Default => -1,
            vt100::Color::Idx(i) => i as i64,
            vt100::Color::Rgb(r, g, b) => 256 + ((r as i64) << 16 | (g as i64) << 8 | b as i64),
        }
    }

    type Selection = Option<((u16, u16), (u16, u16))>;

    fn selected(sel: Selection, row: u16, col: u16) -> bool {
        sel.is_some_and(|(a, b)| a <= (row, col) && (row, col) <= b)
    }

    /// `selection`: cells drawn reversed.
    pub fn runs(screen: &vt100::Screen, selection: Selection) -> Vec<Run> {
        let (rows, cols) = screen.size();
        let mut out = Vec::new();
        for row in 0..rows.get() {
            let mut cur: Option<Run> = None;
            for col in 0..cols.get() {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let flags = (cell.bold() as u8)
                    | (cell.italic() as u8) << 1
                    | (cell.underline() as u8) << 2
                    | (cell.inverse() as u8) << 3
                    | (cell.dim() as u8) << 4;
                let flags = if selected(selection, row, col) {
                    flags ^ 8
                } else {
                    flags
                };
                let (fg, bg) = (color(cell.fgcolor()), color(cell.bgcolor()));
                let contents = cell.contents();
                let text: &str = if contents.is_empty() { " " } else { contents };
                match &mut cur {
                    Some(r) if r.fg == fg && r.bg == bg && r.flags == flags => {
                        r.text.push_str(text)
                    }
                    _ => {
                        if let Some(r) = cur.take() {
                            out.push(r);
                        }
                        cur = Some(Run {
                            row,
                            col,
                            text: text.to_string(),
                            fg,
                            bg,
                            flags,
                        });
                    }
                }
            }
            if let Some(r) = cur {
                out.push(r);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_exit(t: &Term) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while t.exit_code().is_none() {
            assert!(Instant::now() < deadline, "no exit");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn sh(script: &str, rows: usize, env: &[String]) -> Term {
        let dir = std::env::temp_dir();
        Term::spawn_in(
            vec!["sh".into(), "-c".into(), script.into()],
            rows,
            40,
            Some(dir),
            env,
        )
        .unwrap()
    }

    #[test]
    fn resolves_programs_on_path_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            dir.path().join("a"),
            dir.path().join("b"),
            dir.path().join("c"),
        );
        // a: a directory of that name, b: a file that isn't executable,
        // c: the program.
        std::fs::create_dir_all(a.join("prog")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("prog"), "").unwrap();
        std::fs::create_dir_all(&c).unwrap();
        std::fs::write(c.join("prog"), "").unwrap();
        std::fs::set_permissions(c.join("prog"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::join_paths([&a, &b, &c]).unwrap();
        assert_eq!(resolve_program("prog", Some(&path)), Some(c.join("prog")));
        assert_eq!(resolve_program("nope", Some(&path)), None);
        assert_eq!(resolve_program("nope", None), None);
        assert_eq!(
            resolve_program("/usr/bin/env", None),
            Some("/usr/bin/env".into())
        );
    }

    /// A program the terminal runs is found on PATH, even when the current
    /// directory has an entry of that name.
    #[test]
    fn programs_are_not_taken_from_the_current_directory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sh")).unwrap();
        let t = Term::spawn_in(
            vec!["sh".into(), "-c".into(), "echo started-ok".into()],
            5,
            40,
            Some(dir.path().to_path_buf()),
            &[],
        )
        .unwrap();
        wait_exit(&t);
        let screen = t.0.lock().unwrap().parser.screen().contents();
        assert!(screen.contains("started-ok"), "{screen}");
        assert_eq!(t.exit_code(), Some(0));
    }

    #[test]
    fn env_and_marker_reach_the_program() {
        let t = sh("echo \"$HX_DDT:$DDT_TEST\"", 5, &["DDT_TEST=hello".into()]);
        wait_exit(&t);
        let screen = t.0.lock().unwrap().parser.screen().contents();
        assert!(screen.contains("1:hello"), "{screen}");
    }

    #[test]
    fn scrolls_back_through_history() {
        let t = sh(
            "i=1; while [ $i -le 30 ]; do echo line$i; i=$((i+1)); done",
            5,
            &[],
        );
        wait_exit(&t);
        // The live screen holds the last lines only.
        assert!(!t
            .0
            .lock()
            .unwrap()
            .parser
            .screen()
            .contents()
            .contains("line10\n"));
        // Further back than one screen height (vt100 0.15 panicked here).
        assert_eq!(t.scroll(20), 20);
        let screen = t.0.lock().unwrap().parser.screen().contents();
        assert!(screen.contains("line10"), "{screen}");
        assert!(matches!(t.cursor()[2], FFIValue::BoolV(false)));
        // Clamped at the oldest line, and back to the live screen.
        assert!(t.scroll(1000) < 1000);
        assert_eq!(t.scroll(-10_000), 0);
        assert_eq!(t.scroll_offset(), 0);
    }

    #[test]
    fn title_and_host_requests() {
        let t = sh(
            "printf '\\033]2;my-title\\007\\033]5379;ddt;shell\\007'; echo done",
            5,
            &[],
        );
        wait_exit(&t);
        assert_eq!(t.title().as_deref(), Some("my-title"));
        assert_eq!(t.take_request().as_deref(), Some("shell"));
        assert_eq!(t.take_request(), None);
    }

    fn wait_for(t: &Term, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let screen = t.0.lock().unwrap().parser.screen().contents();
            if screen.contains(what) {
                return;
            }
            assert!(Instant::now() < deadline, "no {what:?} in {screen}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A program that turns on the kitty protocol gets Shift+Enter as
    /// CSI 13;2u; once it is gone (without popping its flags), the shell
    /// gets a plain Enter again. `set -m`: job control, as in an
    /// interactive shell, puts each program in its own process group.
    #[test]
    fn key_protocol_follows_the_foreground_program() {
        let t = sh(
            "set -m; sh -c 'printf \"\\033[>1u\"; echo ready; read x; echo got'; echo back; read y; echo done",
            12,
            &[],
        );
        let shift_enter = || assert!(t.key("enter".into(), String::new(), keys::SHIFT as isize));
        wait_for(&t, "ready");
        shift_enter();
        // The tty echoes the escape as ^[.
        wait_for(&t, "^[[13;2u");
        assert!(t.write_text("\n".into()));
        wait_for(&t, "back");
        shift_enter();
        wait_for(&t, "done");
        wait_exit(&t);
    }

    #[test]
    fn selection_text_and_drawing() {
        let t = sh("printf 'first line   \\nsecond\\nthird'", 4, &[]);
        wait_exit(&t);
        assert_eq!(t.selection_text(), None);
        // Backwards, from row 1 col 2 to row 0 col 6: "line" onwards.
        t.select(1, 2, 0, 6);
        assert_eq!(t.selection_text().as_deref(), Some("line\nsec"));
        // Clamped to the screen.
        t.select(2, 0, 99, 99);
        assert_eq!(t.selection_text().as_deref(), Some("third"));
        // A single cell.
        t.select(0, 0, 0, 0);
        assert_eq!(t.selection_text().as_deref(), Some("f"));
        {
            let s = t.0.lock().unwrap();
            let runs = render::runs(s.parser.screen(), s.selection);
            assert_eq!(runs[0].text, "f");
            assert_eq!(runs[0].flags & 8, 8);
            assert_eq!(runs[1].flags & 8, 0);
        }
        // Scrolling and typing end it.
        t.scroll(1);
        assert_eq!(t.selection_text(), None);
        t.select(0, 0, 0, 3);
        assert!(t.selection_text().is_some());
        t.select_clear();
        assert_eq!(t.selection_text(), None);
    }

    #[test]
    fn runs_carry_dim_and_colours() {
        let t = sh("printf '\\033[2;31mdim\\033[0m plain'", 3, &[]);
        wait_exit(&t);
        let s = t.0.lock().unwrap();
        let runs = render::runs(s.parser.screen(), None);
        let dim = runs.iter().find(|r| r.text.starts_with("dim")).unwrap();
        assert_eq!(dim.fg, 1);
        assert_eq!(dim.flags & 16, 16);
    }
}
