use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub plain: bool,
}

pub const ASCII_BORDER: border::Set<'static> = border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Dim,
    Good,
    Warn,
    Bad,
    Accent,
}

impl Theme {
    pub fn detect(force_plain: bool) -> Theme {
        let term = std::env::var("TERM").unwrap_or_default();
        let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        Theme {
            plain: force_plain || term.is_empty() || term == "dumb" || no_color,
        }
    }

    fn color(self, c: Color) -> Style {
        if self.plain {
            Style::new()
        } else {
            Style::new().fg(c)
        }
    }

    pub fn normal(self) -> Style {
        Style::new()
    }

    pub fn tone(self, t: Tone) -> Style {
        match t {
            Tone::Normal => self.normal(),
            Tone::Dim => self.dim(),
            Tone::Good => self.color(Color::Green),
            Tone::Warn => self.color(Color::Yellow),
            Tone::Bad => {
                if self.plain {
                    Style::new().add_modifier(Modifier::BOLD)
                } else {
                    Style::new().fg(Color::Red).add_modifier(Modifier::BOLD)
                }
            }
            Tone::Accent => self.color(Color::Cyan),
        }
    }

    pub fn dim(self) -> Style {
        self.color(Color::DarkGray)
    }

    pub fn heading(self) -> Style {
        self.color(Color::Cyan).add_modifier(Modifier::BOLD)
    }

    pub fn bold(self) -> Style {
        Style::new().add_modifier(Modifier::BOLD)
    }

    pub fn focus(self) -> Style {
        Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD)
    }

    pub fn key(self) -> Style {
        self.color(Color::Cyan).add_modifier(Modifier::BOLD)
    }

    pub fn border(self) -> Style {
        self.color(Color::DarkGray)
    }

    pub fn border_set(self) -> border::Set<'static> {
        if self.plain {
            ASCII_BORDER
        } else {
            border::PLAIN
        }
    }

    pub fn check(self, on: bool) -> &'static str {
        if on { "[x]" } else { "[ ]" }
    }

    pub fn radio(self, on: bool) -> &'static str {
        if on { "(*)" } else { "( )" }
    }

    pub fn tag(self, t: &str) -> String {
        if self.plain {
            format!("({t})")
        } else {
            t.to_string()
        }
    }

    pub fn pointer(self) -> &'static str {
        "> "
    }

    pub fn bullet(self) -> &'static str {
        if self.plain { "-" } else { "•" }
    }

    pub fn secret_char(self) -> char {
        if self.plain { '*' } else { '•' }
    }

    pub fn bar(self) -> (&'static str, &'static str) {
        if self.plain {
            ("#", ".")
        } else {
            ("█", "░")
        }
    }

    pub fn arrows(self) -> (&'static str, &'static str) {
        if self.plain {
            ("^", "v")
        } else {
            ("▲", "▼")
        }
    }

    pub fn track(self) -> (&'static str, &'static str) {
        if self.plain {
            ("|", "#")
        } else {
            ("│", "█")
        }
    }
}
