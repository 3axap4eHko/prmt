use std::ffi::OsStr;
use std::fmt::Write;
use std::str::FromStr;
use std::sync::atomic::{AtomicU8, Ordering};

const COLOR_UNKNOWN: u8 = 0;
const COLOR_FALSE: u8 = 1;
const COLOR_TRUE: u8 = 2;

static NO_COLOR_STATE: AtomicU8 = AtomicU8::new(COLOR_UNKNOWN);

/// Per <https://no-color.org>, an empty `NO_COLOR` counts as unset.
fn no_color_requested(value: Option<&OsStr>) -> bool {
    value.is_some_and(|value| !value.is_empty())
}

pub fn global_no_color() -> bool {
    match NO_COLOR_STATE.load(Ordering::Relaxed) {
        COLOR_TRUE => true,
        COLOR_FALSE => false,
        _ => {
            let detected = no_color_requested(std::env::var_os("NO_COLOR").as_deref());
            NO_COLOR_STATE.store(
                if detected { COLOR_TRUE } else { COLOR_FALSE },
                Ordering::Relaxed,
            );
            detected
        }
    }
}

#[cfg(test)]
pub fn reset_global_no_color_for_tests() {
    NO_COLOR_STATE.store(COLOR_UNKNOWN, Ordering::Relaxed);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shell {
    #[default]
    None,
    Zsh,
    Bash,
}

impl Shell {
    pub(crate) fn write_module_value(self, output: &mut String, mut value: &str) {
        if self == Shell::Zsh {
            while let Some((before, after)) = value.split_once('%') {
                output.push_str(before);
                output.push_str("%%");
                value = after;
            }
        }
        output.push_str(value);
    }

    fn delimiters(self) -> (&'static str, &'static str) {
        match self {
            Shell::Zsh => ("%{", "%}"),
            Shell::Bash => ("\x01", "\x02"),
            Shell::None => ("", ""),
        }
    }
}

impl FromStr for Shell {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "zsh" => Ok(Shell::Zsh),
            "bash" => Ok(Shell::Bash),
            "none" | "" => Ok(Shell::None),
            other => Err(format!(
                "Unknown shell: {} (supported values: bash, zsh, none)",
                other
            )),
        }
    }
}

pub trait ModuleStyle: Sized {
    fn parse(style_str: &str) -> Result<Self, String>;
    fn apply(&self, text: &str) -> String;

    fn apply_with_shell(&self, text: &str, shell: Shell) -> String {
        let _ = shell;
        self.apply(text)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Color {
    Black,
    Red,
    Green,
    Yellow,
    Blue,
    Purple,
    Cyan,
    White,
    Rgb(u8, u8, u8),
}

impl Color {
    fn push_ansi_code(&self, buf: &mut String) {
        match self {
            Color::Black => buf.push_str("\x1b[30m"),
            Color::Red => buf.push_str("\x1b[31m"),
            Color::Green => buf.push_str("\x1b[32m"),
            Color::Yellow => buf.push_str("\x1b[33m"),
            Color::Blue => buf.push_str("\x1b[34m"),
            Color::Purple => buf.push_str("\x1b[35m"),
            Color::Cyan => buf.push_str("\x1b[36m"),
            Color::White => buf.push_str("\x1b[37m"),
            Color::Rgb(r, g, b) => {
                let _ = write!(buf, "\x1b[38;2;{};{};{}m", r, g, b);
            }
        }
    }

    fn push_ansi_bg_code(&self, buf: &mut String) {
        match self {
            Color::Black => buf.push_str("\x1b[40m"),
            Color::Red => buf.push_str("\x1b[41m"),
            Color::Green => buf.push_str("\x1b[42m"),
            Color::Yellow => buf.push_str("\x1b[43m"),
            Color::Blue => buf.push_str("\x1b[44m"),
            Color::Purple => buf.push_str("\x1b[45m"),
            Color::Cyan => buf.push_str("\x1b[46m"),
            Color::White => buf.push_str("\x1b[47m"),
            Color::Rgb(r, g, b) => {
                let _ = write!(buf, "\x1b[48;2;{};{};{}m", r, g, b);
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnsiStyle {
    pub color: Option<Color>,
    pub background: Option<Color>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub dim: bool,
    pub reverse: bool,
    pub strikethrough: bool,
}

impl ModuleStyle for AnsiStyle {
    fn parse(style_str: &str) -> Result<Self, String> {
        let mut style = AnsiStyle::default();

        if style_str.is_empty() {
            return Ok(style);
        }

        for part in style_str.split('.') {
            match part {
                "bold" => style.bold = true,
                "italic" => style.italic = true,
                "underline" => style.underline = true,
                "dim" => style.dim = true,
                "reverse" => style.reverse = true,
                "strikethrough" => style.strikethrough = true,
                _ => {
                    if part.contains('+') {
                        let mut split = part.splitn(2, '+');
                        let fg = split.next().unwrap_or("");
                        let bg = split.next().unwrap_or("");
                        if !fg.is_empty() {
                            style.color = Some(parse_color(fg)?);
                        }
                        if bg.is_empty() {
                            return Err(format!("Unknown style component: {}", part));
                        }
                        style.background = Some(parse_color(bg)?);
                    } else {
                        style.color = Some(parse_color(part)?);
                    }
                }
            }
        }

        Ok(style)
    }

    fn apply(&self, text: &str) -> String {
        self.apply_with_shell(text, Shell::None)
    }

    fn apply_with_shell(&self, text: &str, shell: Shell) -> String {
        if !self.has_style() {
            return text.to_string();
        }

        let mut output = String::with_capacity(text.len() + 16);
        self.write_start_codes(&mut output, shell);
        output.push_str(text);
        self.write_reset(&mut output, shell);
        output
    }
}

fn parse_hex_color(hex: &str) -> Result<(u8, u8, u8), String> {
    let hex = hex.trim_start_matches('#');

    if hex.len() != 6 || hex.starts_with('+') {
        return Err(format!("Invalid hex color: {}", hex));
    }

    let rgb = u32::from_str_radix(hex, 16).map_err(|_| format!("Invalid hex color: {}", hex))?;
    let [_, r, g, b] = rgb.to_be_bytes();
    Ok((r, g, b))
}

impl AnsiStyle {
    fn has_style(&self) -> bool {
        self.color.is_some()
            || self.background.is_some()
            || self.bold
            || self.italic
            || self.underline
            || self.dim
            || self.reverse
            || self.strikethrough
    }

    fn write_raw_codes(&self, buf: &mut String) {
        if let Some(ref color) = self.color {
            color.push_ansi_code(buf);
        }
        if let Some(ref background) = self.background {
            background.push_ansi_bg_code(buf);
        }
        if self.bold {
            buf.push_str("\x1b[1m");
        }
        if self.dim {
            buf.push_str("\x1b[2m");
        }
        if self.italic {
            buf.push_str("\x1b[3m");
        }
        if self.underline {
            buf.push_str("\x1b[4m");
        }
        if self.reverse {
            buf.push_str("\x1b[7m");
        }
        if self.strikethrough {
            buf.push_str("\x1b[9m");
        }
    }

    pub fn write_start_codes(&self, buf: &mut String, shell: Shell) {
        if !self.has_style() {
            return;
        }

        if shell == Shell::None {
            self.write_raw_codes(buf);
        } else {
            let (start, end) = shell.delimiters();
            buf.push_str(start);
            self.write_raw_codes(buf);
            buf.push_str(end);
        }
    }

    pub fn write_reset(&self, buf: &mut String, shell: Shell) {
        if !self.has_style() {
            return;
        }

        if shell == Shell::None {
            buf.push_str("\x1b[0m");
        } else {
            let (start, end) = shell.delimiters();
            buf.push_str(start);
            buf.push_str("\x1b[0m");
            buf.push_str(end);
        }
    }
}

fn parse_color(value: &str) -> Result<Color, String> {
    match value {
        "black" => Ok(Color::Black),
        "red" => Ok(Color::Red),
        "green" => Ok(Color::Green),
        "yellow" => Ok(Color::Yellow),
        "blue" => Ok(Color::Blue),
        "purple" | "magenta" => Ok(Color::Purple),
        "cyan" => Ok(Color::Cyan),
        "white" => Ok(Color::White),
        hex if hex.starts_with('#') => {
            let (r, g, b) = parse_hex_color(hex)?;
            Ok(Color::Rgb(r, g, b))
        }
        _ => Err(format!("Unknown style component: {}", value)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;
    use std::env;

    #[test]
    fn no_color_requires_a_non_empty_value() {
        assert!(!no_color_requested(None));
        assert!(!no_color_requested(Some(OsStr::new(""))));
        assert!(no_color_requested(Some(OsStr::new("1"))));
        assert!(no_color_requested(Some(OsStr::new("0"))));
    }

    fn unset_no_color() {
        unsafe {
            env::remove_var("NO_COLOR");
        }
    }

    fn set_no_color() {
        unsafe {
            env::set_var("NO_COLOR", "1");
        }
    }

    #[test]
    fn test_parse_simple_color() {
        let style = AnsiStyle::parse("red").unwrap();
        assert_eq!(style.color, Some(Color::Red));
        assert!(!style.bold);
    }

    #[test]
    fn test_parse_color_with_modifiers() {
        let style = AnsiStyle::parse("cyan.bold.italic").unwrap();
        assert_eq!(style.color, Some(Color::Cyan));
        assert!(style.bold);
        assert!(style.italic);
    }

    #[test]
    fn test_parse_hex_color() {
        let style = AnsiStyle::parse("#00ff00").unwrap();
        assert!(matches!(style.color, Some(Color::Rgb(0, 255, 0))));
    }

    #[test]
    fn hex_color_rejects_multibyte_input_across_first_channel_boundary() {
        assert_eq!(
            AnsiStyle::parse("#a\u{e9}bcd").unwrap_err(),
            "Invalid hex color: a\u{e9}bcd"
        );
    }

    #[test]
    fn hex_color_rejects_multibyte_input_across_second_channel_boundary() {
        assert_eq!(
            AnsiStyle::parse("red+#abc\u{e9}d").unwrap_err(),
            "Invalid hex color: abc\u{e9}d"
        );
    }

    #[test]
    fn hex_color_requires_six_hex_digits() {
        for invalid in ["abcde", "abcdef0", "abczef", "+12345"] {
            assert_eq!(
                AnsiStyle::parse(&format!("red+#{invalid}")).unwrap_err(),
                format!("Invalid hex color: {invalid}")
            );
        }
        let style = AnsiStyle::parse("#01aBfF").unwrap();
        assert_eq!(style.color, Some(Color::Rgb(1, 171, 255)));
    }

    #[test]
    fn test_parse_fg_bg_colors() {
        let style = AnsiStyle::parse("red+#00ff00").unwrap();
        assert_eq!(style.color, Some(Color::Red));
        assert_eq!(style.background, Some(Color::Rgb(0, 255, 0)));
    }

    #[test]
    fn test_parse_bg_only() {
        let style = AnsiStyle::parse("+#112233").unwrap();
        assert_eq!(style.color, None);
        assert_eq!(style.background, Some(Color::Rgb(0x11, 0x22, 0x33)));
    }

    #[test]
    fn test_apply_style() {
        let style = AnsiStyle::parse("red.bold").unwrap();
        let result = style.apply("test");
        assert!(result.starts_with("\x1b[31m"));
        assert!(result.contains("\x1b[1m"));
        assert!(result.ends_with("test\x1b[0m"));
    }

    #[test]
    fn test_empty_style() {
        let style = AnsiStyle::parse("").unwrap();
        let result = style.apply("test");
        assert_eq!(result, "test");
    }

    #[test]
    fn test_apply_with_background() {
        let style = AnsiStyle::parse("red+#00ff00").unwrap();
        let result = style.apply("test");
        assert!(result.contains("\x1b[31m"));
        assert!(result.contains("\x1b[48;2;0;255;0m"));
        assert!(result.ends_with("test\x1b[0m"));
    }

    #[test]
    fn test_apply_with_shell_wraps_bash_sequences() {
        let style = AnsiStyle::parse("red.bold").unwrap();
        let result = style.apply_with_shell("ok", Shell::Bash);
        assert!(result.starts_with("\x01\x1b[31m\x1b[1m\x02"));
        assert!(result.ends_with("ok\x01\x1b[0m\x02"));
    }

    #[test]
    fn test_shell_from_str() {
        assert_eq!(Shell::from_str("bash").unwrap(), Shell::Bash);
        assert_eq!(Shell::from_str("ZSH").unwrap(), Shell::Zsh);
        assert_eq!(Shell::from_str("none").unwrap(), Shell::None);
        assert!(Shell::from_str("fish").is_err());
    }

    #[test]
    #[serial]
    fn global_no_color_respects_env() {
        unset_no_color();
        reset_global_no_color_for_tests();
        assert!(!global_no_color());

        set_no_color();
        reset_global_no_color_for_tests();
        assert!(global_no_color());

        unset_no_color();
        reset_global_no_color_for_tests();
    }

    #[test]
    #[serial]
    fn global_no_color_caches_until_reset() {
        unset_no_color();
        reset_global_no_color_for_tests();
        assert!(!global_no_color());

        set_no_color();
        // Without reset we still expect false due to caching
        assert!(!global_no_color());

        reset_global_no_color_for_tests();
        assert!(global_no_color());

        unset_no_color();
        reset_global_no_color_for_tests();
    }
}
