//! What the VT100 parser hands back besides the screen: answers to terminal
//! queries (crossterm and other TUIs wait for them at start-up), host
//! requests, the window title, OSC 52 copies and the key encodings the
//! program asks for.

use base64::Engine;

/// Private OSC a program inside the terminal writes to ask the editor
/// drawing it for something: `ESC ] 5379 ; ddt ; NAME BEL`.
pub const OSC_CODE: &[u8] = b"5379";
pub const OSC_NAMESPACE: &[u8] = b"ddt";

pub fn request_bytes(name: &str) -> Vec<u8> {
    let mut msg = b"\x1b]".to_vec();
    msg.extend_from_slice(OSC_CODE);
    msg.push(b';');
    msg.extend_from_slice(OSC_NAMESPACE);
    msg.push(b';');
    msg.extend_from_slice(name.as_bytes());
    msg.push(0x07);
    msg
}

#[derive(Default)]
pub struct Hooks {
    /// Bytes to write back to the program (query answers).
    pub replies: Vec<u8>,
    /// Host requests, oldest first.
    pub requests: Vec<String>,
    pub title: Option<String>,
    /// The last text copied with OSC 52 and not yet taken.
    pub clipboard: Option<String>,
    /// Kitty keyboard protocol flags, as a stack (`CSI > f u` pushes).
    pub kitty_stack: Vec<u16>,
    /// xterm modifyOtherKeys level.
    pub modify_other_keys: u16,
    /// Set when the program changes either; the terminal then notes which
    /// program did.
    pub protocol_changed: bool,
}

/// Kitty's stack depth limit; older entries are dropped.
const KITTY_STACK_MAX: usize = 16;

impl Hooks {
    pub fn kitty_flags(&self) -> u16 {
        self.kitty_stack.last().copied().unwrap_or(0)
    }

    pub fn protocol(&self) -> crate::keys::Protocol {
        crate::keys::Protocol {
            kitty: self.kitty_flags(),
            modify_other_keys: self.modify_other_keys,
        }
    }

    /// Back to the legacy encodings (the program that asked is gone).
    pub fn reset_protocol(&mut self) {
        self.kitty_stack.clear();
        self.modify_other_keys = 0;
    }
}

fn first(params: &[&[u16]]) -> u16 {
    params.first().and_then(|p| p.first()).copied().unwrap_or(0)
}

fn nth(params: &[&[u16]], i: usize) -> Option<u16> {
    params.get(i).and_then(|p| p.first()).copied()
}

impl vt100::Callbacks for Hooks {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        match (i1, c, first(params)) {
            // Primary device attributes: a VT220 with ANSI colour.
            (None, 'c', 0) => self.replies.extend_from_slice(b"\x1b[?62;22c"),
            // Secondary device attributes.
            (Some(b'>'), 'c', 0) => self.replies.extend_from_slice(b"\x1b[>1;10;0c"),
            // Kitty keyboard protocol: query, push, pop, set.
            (Some(b'?'), 'u', _) => self
                .replies
                .extend_from_slice(format!("\x1b[?{}u", self.kitty_flags()).as_bytes()),
            (Some(b'>'), 'u', flags) => {
                if self.kitty_stack.len() >= KITTY_STACK_MAX {
                    self.kitty_stack.remove(0);
                }
                self.kitty_stack.push(flags);
                self.protocol_changed = true;
            }
            (Some(b'<'), 'u', n) => {
                let n = (n.max(1) as usize).min(self.kitty_stack.len());
                self.kitty_stack.truncate(self.kitty_stack.len() - n);
                self.protocol_changed = true;
            }
            (Some(b'='), 'u', flags) => {
                let cur = self.kitty_flags();
                let new = match nth(params, 1).unwrap_or(1) {
                    2 => cur | flags,
                    3 => cur & !flags,
                    _ => flags,
                };
                match self.kitty_stack.last_mut() {
                    Some(top) => *top = new,
                    None => self.kitty_stack.push(new),
                }
                self.protocol_changed = true;
            }
            // modifyOtherKeys: CSI > 4 ; n m sets, CSI > 4 m / CSI > 4 n resets.
            (Some(b'>'), 'm', 4) => {
                self.modify_other_keys = nth(params, 1).unwrap_or(0);
                self.protocol_changed = true;
            }
            (Some(b'>'), 'n', 4) => {
                self.modify_other_keys = 0;
                self.protocol_changed = true;
            }
            // Status report: OK.
            (None, 'n', 5) => self.replies.extend_from_slice(b"\x1b[0n"),
            // Cursor position, as the screen is at this point of the output.
            (None, 'n', 6) => {
                let (r, c) = screen.cursor_position();
                self.replies
                    .extend_from_slice(format!("\x1b[{};{}R", r + 1, c + 1).as_bytes());
            }
            _ => {}
        }
    }

    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        if let [code, ns, rest @ ..] = params {
            if *code == OSC_CODE && *ns == OSC_NAMESPACE && !rest.is_empty() {
                let name = rest
                    .iter()
                    .map(|p| String::from_utf8_lossy(p))
                    .collect::<Vec<_>>()
                    .join(";");
                self.requests.push(name);
            }
        }
    }

    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        let t = String::from_utf8_lossy(title).trim().to_string();
        self.title = (!t.is_empty()).then_some(t);
    }

    fn copy_to_clipboard(&mut self, _: &mut vt100::Screen, _ty: &[u8], data: &[u8]) {
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) {
            self.clipboard = Some(String::from_utf8_lossy(&bytes).into_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parser() -> vt100::Parser<Hooks> {
        let n = |v| std::num::NonZeroU16::new(v).unwrap();
        vt100::Parser::new_with_callbacks(n(24), n(80), 0, Hooks::default())
    }

    #[test]
    fn answers_queries_where_they_are() {
        let mut p = parser();
        p.process(b"\x1b[5;10H\x1b[6n");
        assert_eq!(p.callbacks().replies, b"\x1b[5;10R");
        // Output after the query doesn't move the reported position.
        let mut p = parser();
        p.process(b"abc\x1b[6ndefg");
        assert_eq!(p.callbacks().replies, b"\x1b[1;4R");
        assert_eq!(p.screen().cursor_position(), (0, 7));
        // Each query gets its answer, in order.
        let mut p = parser();
        p.process(b"\x1b[c\x1b[2;2H\x1b[6n\x1b[0c");
        assert_eq!(p.callbacks().replies, b"\x1b[?62;22c\x1b[2;2R\x1b[?62;22c");
        let mut p = parser();
        p.process(b"plain text");
        assert!(p.callbacks().replies.is_empty());
    }

    #[test]
    fn tracks_kitty_flags() {
        let mut p = parser();
        p.process(b"\x1b[?u");
        assert_eq!(p.callbacks().replies, b"\x1b[?0u");
        p.process(b"\x1b[>5u");
        assert_eq!(p.callbacks().kitty_flags(), 5);
        assert!(p.callbacks().protocol_changed);
        p.process(b"\x1b[?u");
        assert_eq!(p.callbacks().replies, b"\x1b[?0u\x1b[?5u");
        p.process(b"\x1b[>1u\x1b[=8;2u");
        assert_eq!(p.callbacks().kitty_flags(), 9);
        p.process(b"\x1b[=1;3u");
        assert_eq!(p.callbacks().kitty_flags(), 8);
        p.process(b"\x1b[<u");
        assert_eq!(p.callbacks().kitty_flags(), 5);
        // Popping more than was pushed empties the stack.
        p.process(b"\x1b[<9u");
        assert_eq!(p.callbacks().kitty_flags(), 0);
        // SGR is untouched by all this.
        p.process(b"\x1b[1mx");
        assert!(p.screen().cell(0, 0).unwrap().bold());
    }

    #[test]
    fn tracks_modify_other_keys() {
        let mut p = parser();
        p.process(b"\x1b[>4;2m");
        assert_eq!(p.callbacks().modify_other_keys, 2);
        p.process(b"\x1b[>4m");
        assert_eq!(p.callbacks().modify_other_keys, 0);
        p.process(b"\x1b[>4;1m\x1b[>4n");
        assert_eq!(p.callbacks().modify_other_keys, 0);
    }

    #[test]
    fn finds_host_requests() {
        let mut p = parser();
        p.process(b"abc\x1b]5379;ddt;shell\x07\x1b[2Jx\x1b]5379;ddt;other\x07\x1b]0;t\x07");
        assert_eq!(p.callbacks().requests, vec!["shell", "other"]);
        // Other namespaces are not ours.
        let mut p = parser();
        p.process(b"\x1b]5379;devcontainer-hx;shell\x07");
        assert!(p.callbacks().requests.is_empty());
    }

    #[test]
    fn host_request_split_across_reads() {
        let msg = [b"xx".as_slice(), &request_bytes("shell"), b"yy"].concat();
        for cut in 1..msg.len() {
            let mut p = parser();
            p.process(&msg[..cut]);
            p.process(&msg[cut..]);
            assert_eq!(p.callbacks().requests, vec!["shell"], "cut at {cut}");
        }
    }

    #[test]
    fn title_and_clipboard() {
        let mut p = parser();
        p.process(b"\x1b]2;vim main.rs\x07\x1b]52;c;aGVsbG8=\x07");
        assert_eq!(p.callbacks().title.as_deref(), Some("vim main.rs"));
        assert_eq!(p.callbacks().clipboard.as_deref(), Some("hello"));
    }
}
