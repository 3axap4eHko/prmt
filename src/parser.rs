use std::borrow::Cow;

#[derive(Debug, Clone, PartialEq)]
pub struct Params<'a> {
    pub module: Cow<'a, str>,
    pub style: Cow<'a, str>,
    pub format: Cow<'a, str>,
    pub prefix: Cow<'a, str>,
    pub suffix: Cow<'a, str>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Token<'a> {
    Text(Cow<'a, str>),
    Placeholder(Params<'a>),
}

pub struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
    no_closing_brace: bool,
}

impl<'a> Parser<'a> {
    pub fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
            no_closing_brace: false,
        }
    }

    fn skip_to(&mut self, pos: usize) {
        self.pos = pos.min(self.bytes.len());
    }

    /// # Safety
    /// `start` must be less than or equal to `self.pos`, and the range
    /// `start..self.pos` must lie on UTF-8 character boundaries within `self.bytes`.
    unsafe fn current_slice(&self, start: usize) -> &'a str {
        unsafe { std::str::from_utf8_unchecked(&self.bytes[start..self.pos]) }
    }

    fn remaining(&self) -> &'a [u8] {
        &self.bytes[self.pos..]
    }

    pub fn parse(mut self) -> Vec<Token<'a>> {
        // Pre-allocate capacity based on open brace count
        let open_count = memchr::memchr_iter(b'{', self.bytes).count();

        let capacity = if open_count == 0 {
            1 // Pure text, single token
        } else if self.bytes.first() != Some(&b'{') {
            1 + (open_count * 2) // Has leading text
        } else {
            open_count * 2 // Starts with placeholder
        };

        let mut tokens = Vec::with_capacity(capacity);
        while let Some(token) = self.next_token() {
            tokens.push(token);
        }
        tokens
    }

    #[inline]
    fn next_token(&mut self) -> Option<Token<'a>> {
        if self.pos >= self.bytes.len() {
            return None;
        }

        let start = self.pos;

        if let Some(offset) = memchr::memchr3(b'{', b'\\', b'}', self.remaining()) {
            let abs_pos = self.pos + offset;
            if abs_pos > start {
                self.skip_to(abs_pos);
                return Some(Token::Text(Cow::Borrowed(unsafe {
                    self.current_slice(start)
                })));
            }

            let token = match self.bytes[abs_pos] {
                b'\\' => {
                    if abs_pos + 1 < self.bytes.len() {
                        match self.bytes[abs_pos + 1] {
                            b'{' | b'}' | b'\\' | b'n' | b't' | b':' => {
                                let escaped = match self.bytes[abs_pos + 1] {
                                    b'n' => "\n",
                                    b't' => "\t",
                                    b'\\' => "\\",
                                    b'{' => "{",
                                    b'}' => "}",
                                    b':' => ":",
                                    _ => unreachable!(),
                                };
                                self.skip_to(abs_pos + 2);
                                Some(Token::Text(Cow::Borrowed(escaped)))
                            }
                            _ => {
                                self.skip_to(abs_pos + 1);
                                Some(Token::Text(Cow::Borrowed("\\")))
                            }
                        }
                    } else {
                        self.skip_to(self.bytes.len());
                        Some(Token::Text(Cow::Borrowed("\\")))
                    }
                }
                b'{' => Some(self.placeholder_or_literal()),
                b'}' => {
                    self.skip_to(abs_pos + 1);
                    Some(Token::Text(Cow::Borrowed("}")))
                }
                _ => unreachable!(),
            };

            return token;
        }

        self.skip_to(self.bytes.len());
        Some(Token::Text(Cow::Borrowed(unsafe {
            self.current_slice(start)
        })))
    }

    fn placeholder_or_literal(&mut self) -> Token<'a> {
        let start = self.pos + 1;
        self.skip_to(start);
        if self.no_closing_brace || matches!(self.remaining().first(), None | Some(b':' | b'}')) {
            return Token::Text(Cow::Borrowed("{"));
        }

        let Some(end) = find_closing_brace(self.bytes, start) else {
            self.no_closing_brace = true;
            return Token::Text(Cow::Borrowed("{"));
        };

        self.skip_to(end + 1);
        // Both delimiters are ASCII, so the intervening bytes form complete UTF-8 characters.
        let content = unsafe { std::str::from_utf8_unchecked(&self.bytes[start..end]) };
        let fields = split_fields(content);
        Token::Placeholder(Params {
            module: unescape_if_needed(fields[0]),
            style: unescape_if_needed(fields[1]),
            format: unescape_if_needed(fields[2]),
            prefix: unescape_if_needed(fields[3]),
            suffix: unescape_if_needed(fields[4]),
        })
    }
}

#[cfg(test)]
thread_local! {
    static CLOSING_BRACE_SEARCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn find_closing_brace(bytes: &[u8], mut i: usize) -> Option<usize> {
    #[cfg(test)]
    CLOSING_BRACE_SEARCHES.set(CLOSING_BRACE_SEARCHES.get() + 1);

    while i < bytes.len() {
        let offset = memchr::memchr2(b'\\', b'}', &bytes[i..])?;
        let pos = i + offset;
        if bytes[pos] == b'\\' {
            i = pos + 2;
            continue;
        }
        return Some(pos);
    }
    None
}

fn split_fields(s: &str) -> [&str; 5] {
    let mut fields = [""; 5];
    let mut field_idx = 0;
    let mut start = 0;
    let bytes = s.as_bytes();
    let mut i = 0;

    while i < bytes.len() && field_idx < 4 {
        if bytes[i] == b'\\' {
            i += 2;
        } else if bytes[i] == b':' {
            fields[field_idx] = unsafe { std::str::from_utf8_unchecked(&bytes[start..i]) };
            field_idx += 1;
            start = i + 1;
            i += 1;
        } else {
            i += 1;
        }
    }

    fields[field_idx] = unsafe { std::str::from_utf8_unchecked(&bytes[start..]) };
    fields
}

fn unescape_if_needed(s: &str) -> Cow<'_, str> {
    if !s.contains('\\') {
        return Cow::Borrowed(s);
    }

    let mut result = String::with_capacity(s.len());
    let mut chars = s.chars();

    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                match next {
                    'n' => result.push('\n'),
                    't' => result.push('\t'),
                    '\\' => result.push('\\'),
                    ':' => result.push(':'),
                    '{' => result.push('{'),
                    '}' => result.push('}'),
                    _ => {
                        result.push('\\');
                        result.push(next);
                    }
                }
            } else {
                result.push('\\');
            }
        } else {
            result.push(ch);
        }
    }

    Cow::Owned(result)
}

pub fn parse(template: &str) -> Vec<Token<'_>> {
    Parser::new(template).parse()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simple_text() {
        let tokens = parse("Hello, World!");
        assert_eq!(tokens, vec![Token::Text(Cow::Borrowed("Hello, World!"))]);
    }

    #[test]
    fn test_simple_placeholder() {
        let tokens = parse("{path}");
        assert_eq!(tokens.len(), 1);
        if let Token::Placeholder(params) = &tokens[0] {
            assert_eq!(params.module, "path");
            assert_eq!(params.style, "");
            assert_eq!(params.format, "");
            assert_eq!(params.prefix, "");
            assert_eq!(params.suffix, "");
        } else {
            panic!("Expected placeholder");
        }
    }

    #[test]
    fn test_placeholder_with_all_fields() {
        let tokens = parse("{path:cyan:short:[:]}");
        assert_eq!(tokens.len(), 1);
        if let Token::Placeholder(params) = &tokens[0] {
            assert_eq!(params.module, "path");
            assert_eq!(params.style, "cyan");
            assert_eq!(params.format, "short");
            assert_eq!(params.prefix, "[");
            assert_eq!(params.suffix, "]");
        } else {
            panic!("Expected placeholder");
        }
    }

    #[test]
    fn test_escaped_colon_in_field() {
        let tokens = parse("{module:style:format:pre\\:fix:suffix}");
        if let Token::Placeholder(params) = &tokens[0] {
            assert_eq!(params.prefix, "pre:fix");
        } else {
            panic!("Expected placeholder");
        }
    }

    #[test]
    fn test_escaped_closing_brace_in_placeholder() {
        let tokens = parse("{path:::pre\\}:suf}");
        if let Token::Placeholder(params) = &tokens[0] {
            assert_eq!(params.prefix, "pre}");
            assert_eq!(params.suffix, "suf");
        } else {
            panic!("Expected placeholder");
        }
    }

    #[test]
    fn test_escaped_braces_in_text() {
        let tokens = parse("\\{not a placeholder\\}");
        assert_eq!(
            tokens,
            vec![
                Token::Text(Cow::Borrowed("{")),
                Token::Text(Cow::Borrowed("not a placeholder")),
                Token::Text(Cow::Borrowed("}")),
            ]
        );
    }

    #[test]
    fn test_escape_sequences() {
        let tokens = parse("Line1\\nLine2\\tTabbed");
        assert_eq!(
            tokens,
            vec![
                Token::Text(Cow::Borrowed("Line1")),
                Token::Text(Cow::Borrowed("\n")),
                Token::Text(Cow::Borrowed("Line2")),
                Token::Text(Cow::Borrowed("\t")),
                Token::Text(Cow::Borrowed("Tabbed")),
            ]
        );
    }

    #[test]
    fn test_unknown_escape_preserves_backslash() {
        let tokens = parse("a\\qz");
        let combined: String = tokens
            .iter()
            .map(|t| match t {
                Token::Text(s) => s.as_ref(),
                _ => panic!("Expected text token"),
            })
            .collect();
        assert_eq!(combined, "a\\qz");
    }

    #[test]
    fn unmatched_openings_search_once_and_preserve_escapes() {
        CLOSING_BRACE_SEARCHES.set(0);
        let tokens = parse(r"{{{\}\n{");
        assert_eq!(CLOSING_BRACE_SEARCHES.get(), 1);
        assert_eq!(
            tokens,
            ["{", "{", "{", "}", "\n", "{"].map(|s| Token::Text(Cow::Borrowed(s)))
        );
    }

    #[test]
    fn empty_module_names_skip_search_and_preserve_later_placeholders() {
        CLOSING_BRACE_SEARCHES.set(0);
        let tokens = parse(r"{}{: {:{\:name}");
        assert_eq!(CLOSING_BRACE_SEARCHES.get(), 1);
        let (last, text) = tokens.split_last().unwrap();
        assert_eq!(
            text,
            ["{", "}", "{", ": ", "{", ":"].map(|s| Token::Text(Cow::Borrowed(s)))
        );
        assert!(matches!(last, Token::Placeholder(params) if params.module == ":name"));
    }

    #[test]
    fn test_unclosed_placeholder() {
        let tokens = parse("{unclosed");
        // The parser should treat unclosed placeholders as text
        let combined: String = tokens
            .iter()
            .map(|t| match t {
                Token::Text(s) => s.as_ref(),
                _ => panic!("Expected text token"),
            })
            .collect();
        assert_eq!(combined, "{unclosed");
    }

    #[test]
    fn test_empty_fields() {
        let tokens = parse("{module::::}");
        if let Token::Placeholder(params) = &tokens[0] {
            assert_eq!(params.module, "module");
            assert_eq!(params.style, "");
            assert_eq!(params.format, "");
            assert_eq!(params.prefix, "");
            assert_eq!(params.suffix, "");
        } else {
            panic!("Expected placeholder");
        }
    }

    #[test]
    fn test_mixed_content() {
        let tokens = parse("Hello {user:yellow}, welcome to {path:cyan:short}!");
        assert_eq!(tokens.len(), 5);
        assert!(matches!(tokens[0], Token::Text(_)));
        assert!(matches!(tokens[1], Token::Placeholder(_)));
        assert!(matches!(tokens[2], Token::Text(_)));
        assert!(matches!(tokens[3], Token::Placeholder(_)));
        assert!(matches!(tokens[4], Token::Text(_)));
    }
}
