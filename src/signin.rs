//! Signing in without a terminal: a server address, a user name and a password, typed with
//! the remote (an on-screen keyboard) or a real keyboard. Also used on its own to change the
//! server when none was found on the network.

use crate::i18n::tr;

/// The on-screen keyboard: four rows of ten, then a row of wide keys.
pub const LETTERS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm.-_"];
pub const SYMBOLS: [&str; 4] = ["1234567890", "!#$%&*+=?/", ":;'\"()[]{}", "~^`|\\<>,._"];
pub const COLS: usize = 10;
/// The bottom row: each key spans two columns.
pub const WIDE: [&str; 5] = ["shift", "symbols", "space", "del", "done"];
const N_KEYS: usize = 4 * COLS + WIDE.len();

pub const SERVER: usize = 0;
pub const USER: usize = 1;
pub const PASSWORD: usize = 2;
pub const BUTTON: usize = 3;

#[derive(Debug, PartialEq)]
pub enum Step {
    Typing,
    Submit,
    Cancel,
}

#[derive(Default)]
pub struct SignIn {
    /// server, user name, password
    pub fields: [String; 3],
    /// a field, or BUTTON (Sign in / Connect)
    pub focus: usize,
    /// the on-screen keyboard, open on a key
    pub kb: Option<usize>,
    pub upper: bool,
    pub symbols: bool,
    /// only the server (no server was found, or "Change server")
    pub server_only: bool,
    pub error: String,
    pub busy: bool,
}

impl SignIn {
    pub fn new(server: &str, server_only: bool) -> SignIn {
        let mut s = SignIn { server_only, ..Default::default() };
        s.fields[SERVER] = server.to_string();
        // with a server already filled in, start on the user name
        s.focus = if server.is_empty() || server_only { SERVER } else { USER };
        s
    }

    fn rows(&self) -> &'static [usize] {
        if self.server_only { &[SERVER, BUTTON] } else { &[SERVER, USER, PASSWORD, BUTTON] }
    }

    fn step_focus(&mut self, d: i32) {
        let rows = self.rows();
        let i = rows.iter().position(|r| *r == self.focus).unwrap_or(0) as i32;
        self.focus = rows[(i + d).clamp(0, rows.len() as i32 - 1) as usize];
    }

    /// The key under the on-screen cursor.
    pub fn key_at(&self, i: usize) -> String {
        if i >= 4 * COLS {
            return WIDE[(i - 4 * COLS).min(WIDE.len() - 1)].to_string();
        }
        let rows = if self.symbols { SYMBOLS } else { LETTERS };
        let c = rows[i / COLS].chars().nth(i % COLS).unwrap_or(' ');
        if self.upper { c.to_uppercase().to_string() } else { c.to_string() }
    }

    fn type_text(&mut self, t: &str) {
        if self.focus < BUTTON {
            self.fields[self.focus].push_str(t);
            self.error.clear();
        }
    }

    pub fn press(&mut self, k: &str) -> Step {
        if self.busy {
            return Step::Typing;
        }
        // a real keyboard types into the focused field directly
        if let Some(c) = k.strip_prefix("char:") {
            if c == "\t" {
                self.step_focus(1);
            } else if !c.is_empty() && c.chars().all(|ch| !ch.is_control()) {
                self.type_text(c);
            }
            return Step::Typing;
        }
        if k == "delete" {
            if self.focus < BUTTON {
                self.fields[self.focus].pop();
            }
            return Step::Typing;
        }
        if let Some(i) = self.kb {
            let bottom = i >= 4 * COLS;
            let col = if bottom { (i - 4 * COLS) * 2 } else { i % COLS };
            match k {
                "left" if bottom && i > 4 * COLS => self.kb = Some(i - 1),
                "left" if !bottom && col > 0 => self.kb = Some(i - 1),
                "right" if bottom && i + 1 < N_KEYS => self.kb = Some(i + 1),
                "right" if !bottom && col + 1 < COLS => self.kb = Some(i + 1),
                "up" if bottom => self.kb = Some(3 * COLS + col),
                "up" if i >= COLS => self.kb = Some(i - COLS),
                "down" if !bottom && i + COLS < 4 * COLS => self.kb = Some(i + COLS),
                "down" if !bottom => self.kb = Some(4 * COLS + col / 2),
                "back" => self.kb = None,
                "ok" => match self.key_at(i).as_str() {
                    "shift" => self.upper = !self.upper,
                    "symbols" => self.symbols = !self.symbols,
                    "space" => self.type_text(" "),
                    "del" => {
                        if self.focus < BUTTON {
                            self.fields[self.focus].pop();
                        }
                    }
                    "done" => {
                        self.kb = None;
                        self.step_focus(1);
                    }
                    c => {
                        let c = c.to_string();
                        self.type_text(&c);
                        self.upper = false; // like a phone: one capital, then lower case
                    }
                },
                _ => {}
            }
            return Step::Typing;
        }
        match k {
            "up" => self.step_focus(-1),
            "down" => self.step_focus(1),
            "ok" if self.focus == BUTTON => {
                if let Some(e) = self.problem() {
                    self.error = e;
                } else {
                    return Step::Submit;
                }
            }
            "ok" => self.kb = Some(COLS), // the keyboard opens on "q"
            "back" | "home" => return Step::Cancel,
            _ => {}
        }
        Step::Typing
    }

    fn problem(&self) -> Option<String> {
        if self.fields[SERVER].trim().is_empty() {
            return Some(tr("Type the server's address first").into());
        }
        if !self.server_only && self.fields[USER].trim().is_empty() {
            return Some(tr("Type your user name").into());
        }
        None
    }

    /// The server address as Couchfin needs it: `jellyfin.lan` → `http://jellyfin.lan:8096`.
    pub fn server_url(&self) -> String {
        normalize_server(&self.fields[SERVER])
    }
}

pub fn normalize_server(s: &str) -> String {
    let s = s.trim().trim_end_matches('/');
    if s.contains("://") {
        return s.to_string();
    }
    // a bare host gets Jellyfin's default port; a host with a port or a path stays as typed
    let host = s.split('/').next().unwrap_or(s);
    if host.contains(':') || s.contains('/') { format!("http://{s}") } else { format!("http://{s}:8096") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press_all(s: &mut SignIn, keys: &str) -> Step {
        let mut last = Step::Typing;
        for k in keys.split_whitespace() {
            last = s.press(k);
        }
        last
    }

    #[test]
    fn a_real_keyboard_types_into_the_focused_field() {
        let mut s = SignIn::new("http://nas:8096", false);
        assert_eq!(s.focus, USER, "the server is already filled in");
        press_all(&mut s, "char:A char:l char:i delete char:i");
        s.press("char:\t"); // Tab: the next field
        press_all(&mut s, "char:P char:@ char:5");
        assert_eq!(s.fields[USER], "Ali");
        assert_eq!(s.fields[PASSWORD], "P@5");
        assert_eq!(press_all(&mut s, "down ok"), Step::Submit);
    }

    #[test]
    fn the_remote_types_with_the_on_screen_keyboard() {
        let mut s = SignIn::new("http://nas:8096", false);
        s.press("ok"); // opens on "q"
        assert_eq!(s.kb, Some(COLS));
        // q, then down-right to "s", then shift and "a" for a capital
        press_all(&mut s, "ok down right ok");
        assert_eq!(s.fields[USER], "qs");
        // to the bottom row: shift, then up to the letters row and pick "z"
        press_all(&mut s, "down down");
        assert_eq!(s.key_at(s.kb.unwrap()), "shift");
        press_all(&mut s, "ok up ok");
        assert_eq!(s.fields[USER], "qsZ", "one capital, then lower case again");
        assert!(!s.upper);
        // Done closes the keyboard and moves on to the password
        press_all(&mut s, "down right right right right ok");
        assert_eq!((s.kb, s.focus), (None, PASSWORD));
    }

    #[test]
    fn symbols_are_one_key_away() {
        let mut s = SignIn::new("", true);
        press_all(&mut s, "ok down down down down right ok");
        assert!(s.symbols);
        assert_eq!(s.key_at(COLS + 1), "#");
    }

    #[test]
    fn nothing_is_sent_without_a_server_and_user() {
        let mut s = SignIn::new("", false);
        assert_eq!(press_all(&mut s, "down down down ok"), Step::Typing);
        assert_eq!(s.error, "Type the server's address first");
        let mut s = SignIn::new("nas", true);
        assert_eq!(press_all(&mut s, "down ok"), Step::Submit, "changing the server needs only the address");
    }

    #[test]
    fn back_closes_the_keyboard_then_the_form() {
        let mut s = SignIn::new("nas", false);
        s.press("ok");
        assert_eq!(s.press("back"), Step::Typing);
        assert!(s.kb.is_none());
        assert_eq!(s.press("back"), Step::Cancel);
    }

    #[test]
    fn a_typed_server_gets_a_scheme_and_jellyfins_port() {
        assert_eq!(normalize_server("nas.lan"), "http://nas.lan:8096");
        assert_eq!(normalize_server("192.168.1.61:8096/"), "http://192.168.1.61:8096");
        assert_eq!(normalize_server("https://jf.example.com"), "https://jf.example.com");
        assert_eq!(normalize_server("example.com/jellyfin"), "http://example.com/jellyfin");
    }
}
