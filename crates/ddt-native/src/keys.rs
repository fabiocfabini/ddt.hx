//! Helix key events → xterm input sequences.
//!
//! Plain xterm encoding by default. A program can ask for more: the kitty
//! keyboard protocol (`CSI > flags u`) or xterm's modifyOtherKeys
//! (`CSI > 4 ; n m`). Both tell Shift+Enter from Enter, which is how Claude
//! Code and other TUIs offer a newline key.

pub const SHIFT: u8 = 1;
pub const CTRL: u8 = 2;
pub const ALT: u8 = 4;
pub const SUPER: u8 = 8;

/// The key encodings the program in the terminal asked for.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Protocol {
    /// Kitty keyboard protocol flags (0: off). Only "disambiguate" (1) is
    /// acted on; the other flags ask for more than ddt reports.
    pub kitty: u16,
    /// xterm modifyOtherKeys level (0: off).
    pub modify_other_keys: u16,
}

/// xterm/kitty modifier parameter: 1 + shift + 2*alt + 4*ctrl + 8*super.
fn param(mods: u8) -> u8 {
    1 + (mods & SHIFT != 0) as u8
        + 2 * (mods & ALT != 0) as u8
        + 4 * (mods & CTRL != 0) as u8
        + 8 * (mods & SUPER != 0) as u8
}

fn has_mods(mods: u8) -> bool {
    mods & (SHIFT | ALT | CTRL | SUPER) != 0
}

/// Kitty's `CSI code ; mods u` (the mods left out when there are none).
fn csi_u(code: u32, mods: u8) -> Vec<u8> {
    if has_mods(mods) {
        format!("\x1b[{code};{}u", param(mods)).into_bytes()
    } else {
        format!("\x1b[{code}u").into_bytes()
    }
}

/// The code kitty reports for a character key: the unshifted character.
fn kitty_code(c: char) -> u32 {
    c.to_lowercase().next().unwrap_or(c) as u32
}

/// The key as the requested protocol has it, or None for the legacy
/// encoding (which kitty keeps for arrows, F-keys and unmodified keys).
fn encode_protocol(name: &str, ch: Option<char>, mods: u8, proto: Protocol) -> Option<Vec<u8>> {
    let code = match name {
        "enter" => 13,
        "tab" => 9,
        "backspace" => 127,
        "escape" => 27,
        "char" => kitty_code(ch?),
        _ => return None,
    };
    if proto.kitty & 1 != 0 {
        return match name {
            // Esc is the key the protocol exists for: always unambiguous.
            "escape" => Some(csi_u(code, mods)),
            // Shift alone is in the character.
            "char" if mods & (CTRL | ALT | SUPER) == 0 => None,
            _ if !has_mods(mods) => None,
            _ => Some(csi_u(code, mods)),
        };
    }
    // modifyOtherKeys: only the keys whose modified forms the legacy
    // encoding loses (Shift+Enter is a plain CR there). Shift+Tab keeps
    // its own CSI Z.
    let ambiguous = matches!(name, "enter" | "backspace" | "escape")
        || (name == "tab" && mods & (CTRL | ALT | SUPER) != 0);
    if proto.modify_other_keys > 0 && ambiguous && has_mods(mods) {
        return Some(format!("\x1b[27;{};{code}~", param(mods)).into_bytes());
    }
    None
}

fn csi_letter(letter: char, mods: u8, app: bool) -> Vec<u8> {
    if mods & (SHIFT | ALT | CTRL) == 0 {
        let intro = if app { "\x1bO" } else { "\x1b[" };
        format!("{intro}{letter}").into_bytes()
    } else {
        format!("\x1b[1;{}{letter}", param(mods)).into_bytes()
    }
}

fn csi_tilde(n: u8, mods: u8) -> Vec<u8> {
    if mods & (SHIFT | ALT | CTRL) == 0 {
        format!("\x1b[{n}~").into_bytes()
    } else {
        format!("\x1b[{n};{}~", param(mods)).into_bytes()
    }
}

fn alt(mods: u8, mut bytes: Vec<u8>) -> Vec<u8> {
    if mods & ALT != 0 {
        bytes.insert(0, 0x1b);
    }
    bytes
}

/// `name` is "char" (with `ch`), a key name ("enter", "left", "page-up",
/// ...), or "f1".."f12". `app_cursor` is DECCKM (application cursor keys).
/// `proto` is what the program asked for (see `Protocol`).
pub fn encode(
    name: &str,
    ch: Option<char>,
    mods: u8,
    app_cursor: bool,
    proto: Protocol,
) -> Vec<u8> {
    if let Some(bytes) = encode_protocol(name, ch, mods, proto) {
        return bytes;
    }
    match name {
        "char" => {
            let Some(c) = ch else { return Vec::new() };
            if mods & CTRL != 0 {
                let b = match c.to_ascii_lowercase() {
                    l @ 'a'..='z' => Some(l as u8 - b'a' + 1),
                    ' ' | '@' | '2' => Some(0),
                    '[' | '3' => Some(0x1b),
                    '\\' | '4' => Some(0x1c),
                    ']' | '5' => Some(0x1d),
                    '^' | '6' => Some(0x1e),
                    '_' | '-' | '7' => Some(0x1f),
                    '?' | '8' => Some(0x7f),
                    _ => None,
                };
                if let Some(b) = b {
                    return alt(mods, vec![b]);
                }
            }
            let mut buf = [0u8; 4];
            alt(mods, c.encode_utf8(&mut buf).as_bytes().to_vec())
        }
        "enter" => alt(mods, b"\r".to_vec()),
        "tab" if mods & SHIFT != 0 => b"\x1b[Z".to_vec(),
        "tab" => alt(mods, b"\t".to_vec()),
        "backspace" if mods & CTRL != 0 => alt(mods, vec![0x08]),
        "backspace" => alt(mods, vec![0x7f]),
        "escape" => alt(mods, vec![0x1b]),
        "up" => csi_letter('A', mods, app_cursor),
        "down" => csi_letter('B', mods, app_cursor),
        "right" => csi_letter('C', mods, app_cursor),
        "left" => csi_letter('D', mods, app_cursor),
        "home" => csi_letter('H', mods, app_cursor),
        "end" => csi_letter('F', mods, app_cursor),
        "insert" => csi_tilde(2, mods),
        "delete" => csi_tilde(3, mods),
        "page-up" => csi_tilde(5, mods),
        "page-down" => csi_tilde(6, mods),
        f if f.starts_with('f') => match f[1..].parse::<u8>() {
            Ok(n @ 1..=4) => {
                let letter = (b'P' + n - 1) as char;
                if mods & (SHIFT | ALT | CTRL) == 0 {
                    format!("\x1bO{letter}").into_bytes()
                } else {
                    format!("\x1b[1;{}{letter}", param(mods)).into_bytes()
                }
            }
            Ok(n @ 5..=12) => {
                let code = [15, 17, 18, 19, 20, 21, 23, 24][(n - 5) as usize];
                csi_tilde(code, mods)
            }
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, ch: Option<char>, mods: u8) -> Vec<u8> {
        encode(name, ch, mods, false, Protocol::default())
    }

    const KITTY: Protocol = Protocol {
        kitty: 1,
        modify_other_keys: 0,
    };
    const MOK: Protocol = Protocol {
        kitty: 0,
        modify_other_keys: 2,
    };

    fn k(name: &str, ch: Option<char>, mods: u8) -> Vec<u8> {
        encode(name, ch, mods, false, KITTY)
    }

    #[test]
    fn legacy_loses_shift_enter() {
        assert_eq!(e("enter", None, SHIFT), b"\r");
        assert_eq!(e("enter", None, ALT), b"\x1b\r");
    }

    #[test]
    fn kitty_disambiguates() {
        assert_eq!(k("enter", None, 0), b"\r");
        assert_eq!(k("enter", None, SHIFT), b"\x1b[13;2u");
        assert_eq!(k("enter", None, CTRL), b"\x1b[13;5u");
        assert_eq!(k("tab", None, SHIFT), b"\x1b[9;2u");
        assert_eq!(k("backspace", None, ALT), b"\x1b[127;3u");
        assert_eq!(k("escape", None, 0), b"\x1b[27u");
        assert_eq!(k("char", Some('x'), 0), b"x");
        assert_eq!(k("char", Some('X'), SHIFT), b"X");
        assert_eq!(k("char", Some('c'), CTRL), b"\x1b[99;5u");
        assert_eq!(k("char", Some('A'), CTRL | SHIFT), b"\x1b[97;6u");
        assert_eq!(k("char", Some('x'), ALT), b"\x1b[120;3u");
        // Arrows and F-keys keep their legacy forms.
        assert_eq!(k("up", None, 0), b"\x1b[A");
        assert_eq!(k("left", None, CTRL), b"\x1b[1;5D");
        assert_eq!(k("f5", None, 0), b"\x1b[15~");
        // Flags without "disambiguate" change nothing.
        let other = Protocol {
            kitty: 8,
            modify_other_keys: 0,
        };
        assert_eq!(encode("enter", None, SHIFT, false, other), b"\r");
    }

    #[test]
    fn modify_other_keys() {
        let m = |name, mods| encode(name, None, mods, false, MOK);
        assert_eq!(m("enter", SHIFT), b"\x1b[27;2;13~");
        assert_eq!(m("enter", 0), b"\r");
        assert_eq!(m("tab", SHIFT), b"\x1b[Z");
        assert_eq!(m("tab", CTRL), b"\x1b[27;5;9~");
        // Control characters keep their legacy bytes (Ctrl+C still interrupts).
        assert_eq!(encode("char", Some('c'), CTRL, false, MOK), [0x03]);
    }

    #[test]
    fn chars_and_control() {
        assert_eq!(e("char", Some('x'), 0), b"x");
        assert_eq!(e("char", Some('é'), 0), "é".as_bytes());
        assert_eq!(e("char", Some('w'), CTRL), [0x17]);
        assert_eq!(e("char", Some('c'), CTRL), [0x03]);
        assert_eq!(e("char", Some(' '), CTRL), [0x00]);
        assert_eq!(e("char", Some('x'), ALT), b"\x1bx");
        assert_eq!(e("char", Some('w'), CTRL | ALT), [0x1b, 0x17]);
    }

    #[test]
    fn special_keys() {
        assert_eq!(e("enter", None, 0), b"\r");
        assert_eq!(e("tab", None, SHIFT), b"\x1b[Z");
        assert_eq!(e("backspace", None, 0), [0x7f]);
        assert_eq!(e("escape", None, 0), [0x1b]);
        assert_eq!(e("up", None, 0), b"\x1b[A");
        assert_eq!(encode("up", None, 0, true, Protocol::default()), b"\x1bOA");
        assert_eq!(e("left", None, CTRL), b"\x1b[1;5D");
        assert_eq!(e("page-up", None, 0), b"\x1b[5~");
        assert_eq!(e("delete", None, SHIFT), b"\x1b[3;2~");
        assert_eq!(e("f1", None, 0), b"\x1bOP");
        assert_eq!(e("f5", None, 0), b"\x1b[15~");
        assert_eq!(e("f12", None, CTRL), b"\x1b[24;5~");
        assert!(e("caps-lock", None, 0).is_empty());
    }
}
