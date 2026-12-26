//! Hand-written lexer: source text -> [`Token`] stream.
//!
//! Spec Stage 2 work items: tokenization, source spans, error recovery.
//!
//! Lexical decisions pinned here (Stage 2):
//! - Comments: `// line` and `/* nested block */`, emitted as [`TokenKind::Comment`]
//!   trivia so later round-tripping can keep them; the parser skips trivia.
//! - Character literals: `'g' '0' '1' 'Z'` — a single character between single
//!   quotes. The lexer accepts any one-character form and leaves the type (and
//!   so the value) to context: the enum it is used with.
//! - A `'c'`-shaped run is a character literal. Other apostrophes become
//!   [`TokenKind::Tick`] so the parser can diagnose retired attribute syntax.
//! - Numbers: decimal, `0x` hex, `0b` binary integers, and decimal floats
//!   (`1000.0`, `1.5e3`, `1e3`). Numeric suffixes (`100n`, `1000.0f`) are intentionally *not*
//!   consumed here — they lex as a following identifier and are the parser's
//!   problem (see token.rs note). A `.` only starts a fraction when a digit
//!   follows, so range syntax like `31..0` is never mistaken for a float.
//! - Prefixed strings like `b"01??"` (bit pattern) and `x"05AB"` (hex value)
//!   are *not* special tokens: they lex as an identifier glued to a string
//!   (`Ident` + `StrLit`). The prefix is interpreted later as a string overload
//!   (a library mechanism), so the lexer stays language-neutral here.
//! - Analogue keywords (`domain`, `across`, `through`) are deliberately not
//!   recognised, so they lex as plain identifiers for a later Phase-2 rejection.

use crate::diag::{Diagnostic, DiagnosticSink, FileId, Span};
use crate::syntax::token::{Token, TokenKind};

/// True for a byte the lexer has no rule for, so a run of them can be
/// gathered into one `Unknown` token. Everything the lexer *does* recognize —
/// identifiers, numbers, quotes, whitespace and the punctuation set — is
/// excluded, so this never swallows the start of a valid token.
fn unrecognized_byte(c: u8) -> bool {
    if c.is_ascii_alphanumeric() || c.is_ascii_whitespace() {
        return false;
    }
    !matches!(
        c,
        b'_' | b'\''
            | b'"'
            | b'('
            | b')'
            | b'{'
            | b'}'
            | b'['
            | b']'
            | b'<'
            | b'>'
            | b':'
            | b';'
            | b','
            | b'.'
            | b'='
            | b'&'
            | b'|'
            | b'+'
            | b'-'
            | b'*'
            | b'/'
            | b'!'
            | b'#'
            | b'%'
            | b'^'
            | b'~'
            | b'?'
            | b'$'
            | b'`'
    )
}

/// Turns source text into [`Token`]s.
///
/// The lexer is total: unrecognized input becomes [`TokenKind::Unknown`] and a
/// diagnostic rather than stopping the scan, so the parser still receives a
/// full token stream and can report more than the first problem.
pub struct Lexer<'a> {
    /// File every span this lexer produces is attributed to.
    file: FileId,
    /// Source text being scanned.
    src: &'a str,
    /// `src` as bytes, so scanning advances without UTF-8 decoding.
    bytes: &'a [u8],
    /// Byte offset of the next character to scan.
    pos: usize,
}

impl<'a> Lexer<'a> {
    /// A lexer over `src`, whose spans are attributed to `file`.
    pub fn new(file: FileId, src: &'a str) -> Self {
        Lexer {
            file,
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    /// Lex the whole input into a token vector terminated by `Eof`.
    ///
    /// Lex/recovery errors are pushed into `sink`; the stream is always
    /// well-formed and `Eof`-terminated so the parser can keep going.
    pub fn tokenize(&mut self, sink: &mut DiagnosticSink) -> Vec<Token> {
        let mut tokens = Vec::new();
        loop {
            self.skip_whitespace();
            let start = self.pos;
            let Some(c) = self.peek() else {
                tokens.push(Token {
                    kind: TokenKind::Eof,
                    span: self.span(start, start),
                });
                break;
            };

            let kind = match c {
                b'/' if self.peek_at(1) == Some(b'/') => self.line_comment(),
                b'/' if self.peek_at(1) == Some(b'*') => self.block_comment(sink, start),
                c if is_ident_start(c) => self.ident_or_keyword(),
                c if c.is_ascii_digit() => self.number(sink, start),
                // A `'c'`-shaped run (one char/symbol between quotes) is a
                // character literal; any other `'` is the attribute accessor
                // (`sig::event`). No attribute name is a single character, so
                // the two never overlap — pure forward lookahead, no context.
                b'\'' if self.char_literal_ahead() => self.character_literal(sink, start),
                b'\'' => {
                    self.bump();
                    TokenKind::Tick
                }
                b'"' => {
                    self.string_body(sink, start);
                    TokenKind::StrLit
                }
                _ => self.punctuation(sink, start),
            };

            tokens.push(Token {
                kind,
                span: self.span(start, self.pos),
            });
        }
        tokens
    }

    // --- scanners -----------------------------------------------------------

    /// Consume a `//` comment through end of line, leaving the newline for
    /// `skip_whitespace`.
    fn line_comment(&mut self) -> TokenKind {
        // Consume through end of line, leaving the newline for skip_whitespace.
        while let Some(c) = self.peek() {
            if c == b'\n' {
                break;
            }
            self.bump();
        }
        TokenKind::Comment
    }

    /// Consume a `/* */` comment, which nests. An unterminated one reports at
    /// `start` and consumes the rest of the file.
    fn block_comment(&mut self, sink: &mut DiagnosticSink, start: usize) -> TokenKind {
        self.pos += 2; // `/*`
        let mut depth = 1;
        while depth > 0 {
            match self.peek() {
                None => {
                    sink.emit(
                        Diagnostic::error("unterminated block comment")
                            .at(self.span(start, self.pos)),
                    );
                    break;
                }
                Some(b'/') if self.peek_at(1) == Some(b'*') => {
                    self.pos += 2;
                    depth += 1;
                }
                Some(b'*') if self.peek_at(1) == Some(b'/') => {
                    self.pos += 2;
                    depth -= 1;
                }
                _ => self.pos += 1,
            }
        }
        TokenKind::Comment
    }

    /// Consume an identifier run and classify it as a keyword or a plain
    /// identifier.
    fn ident_or_keyword(&mut self) -> TokenKind {
        let start = self.pos;
        while self.peek().is_some_and(is_ident_continue) {
            self.bump();
        }
        keyword_kind(&self.src[start..self.pos]).unwrap_or(TokenKind::Ident)
    }

    /// Consume a numeric literal: an optional `0x`/`0b` radix prefix, digits
    /// with `_` separators, and a fractional part and an exponent for decimals
    /// only. A suffix lexes separately as a trailing identifier.
    fn number(&mut self, sink: &mut DiagnosticSink, start: usize) -> TokenKind {
        // Optional `0x` / `0b` radix prefix, otherwise plain decimal. Only
        // decimal numbers can carry a fractional part.
        let mut is_decimal = true;
        let radix_digit: fn(u8) -> bool =
            if self.peek() == Some(b'0') && matches!(self.peek_at(1), Some(b'x' | b'X')) {
                self.pos += 2;
                is_decimal = false;
                is_hex_digit
            } else if self.peek() == Some(b'0') && matches!(self.peek_at(1), Some(b'b' | b'B')) {
                self.pos += 2;
                is_decimal = false;
                is_bin_digit
            } else {
                is_dec_digit
            };

        let digits_start = self.pos;
        while self.peek().is_some_and(radix_digit)
            || (self.peek() == Some(b'_') && self.peek_at(1).is_some_and(radix_digit))
        {
            self.bump();
        }
        if self.pos == digits_start && self.pos > start + 1 {
            // A prefix (`0x` / `0b`) with no digits behind it.
            sink.emit(
                Diagnostic::error("expected digits after numeric prefix")
                    .at(self.span(start, self.pos)),
            );
        }

        // A `.` followed by a digit is a fractional part and makes this a float.
        // Requiring the trailing digit keeps range syntax (`31..0`) as integers.
        let mut kind = TokenKind::Int;
        if is_decimal && self.peek() == Some(b'.') && self.peek_at(1).is_some_and(is_dec_digit) {
            self.bump(); // `.`
            self.decimal_digits();
            kind = TokenKind::Float;
        }
        // An exponent makes a float too, as in Rust: `1.5e3`, `2.5e-1`, `1e3`.
        // Its digits must follow, so `2em` and `1eV` keep their suffix. A hex
        // literal took its `e` as a digit above.
        let signed = matches!(self.peek_at(1), Some(b'+' | b'-'));
        if is_decimal
            && matches!(self.peek(), Some(b'e' | b'E'))
            && (self.peek_at(1 + usize::from(signed))).is_some_and(is_dec_digit)
        {
            self.pos += 1 + usize::from(signed);
            let exponent = self.pos;
            self.decimal_digits();
            // What a `real` can hold ends near 1e308: more digits are a slip.
            if self.pos - exponent > 4 {
                sink.emit(
                    Diagnostic::error("the exponent of a real literal has at most four digits")
                        .at(self.span(exponent, self.pos)),
                );
            }
            kind = TokenKind::Float;
        }
        kind
    }

    /// Consume decimal digits and the `_` separators between them.
    fn decimal_digits(&mut self) {
        while self.peek().is_some_and(is_dec_digit)
            || (self.peek() == Some(b'_') && self.peek_at(1).is_some_and(is_dec_digit))
        {
            self.bump();
        }
    }

    /// At an opening `'`, whether what follows is a `'c'`-shaped character
    /// literal: exactly one character (any UTF-8 symbol) then a closing quote.
    /// Otherwise retain the apostrophe for a migration diagnostic.
    fn char_literal_ahead(&self) -> bool {
        let b1 = match self.peek_at(1) {
            Some(b) if b != b'\'' && b != b'\n' => b,
            _ => return false,
        };
        // `'\''`, `'\n'`: an escape is one character (#645).
        if b1 == b'\\' {
            return self.peek_at(2).is_some_and(|b| b != b'\n') && self.peek_at(3) == Some(b'\'');
        }
        // Width of the one UTF-8 character starting just after the quote.
        let len = match b1 {
            b if b & 0x80 == 0 => 1,
            b if b & 0xE0 == 0xC0 => 2,
            b if b & 0xF0 == 0xE0 => 3,
            _ => 4,
        };
        self.peek_at(1 + len) == Some(b'\'')
    }

    /// Consume a `'c'` character literal. A run that is not exactly one
    /// character followed by a closing quote is a retired accessor instead, so
    /// this rewinds rather than reporting.
    fn character_literal(&mut self, sink: &mut DiagnosticSink, start: usize) -> TokenKind {
        self.bump(); // opening `'`
        let mut chars = 0;
        while let Some(c) = self.peek() {
            // An escape (`\'`, `\n`) is one character, its second byte too.
            if c == b'\\' && self.peek_at(1).is_some_and(|b| b != b'\n') {
                self.bump();
                self.bump();
                chars += 1;
                continue;
            }
            if c == b'\'' || c == b'\n' {
                break;
            }
            // One *character*, not one byte: skip a UTF-8 sequence whole so
            // any Unicode symbol is a valid character literal.
            self.bump();
            while self.peek().is_some_and(|b| b & 0xC0 == 0x80) {
                self.bump();
            }
            chars += 1;
        }
        if self.peek() == Some(b'\'') {
            self.bump(); // closing `'`
            if chars == 1 {
                return TokenKind::CharacterLit;
            }
            sink.emit(
                Diagnostic::error("character literal must contain exactly one character")
                    .at(self.span(start, self.pos)),
            );
        } else {
            sink.emit(
                Diagnostic::error("unterminated character literal").at(self.span(start, self.pos)),
            );
        }
        TokenKind::Unknown
    }

    /// Scan a `"..."` body starting at the opening quote. Used for both string
    /// and bit-pattern literals; the caller has already consumed any prefix.
    fn string_body(&mut self, sink: &mut DiagnosticSink, start: usize) {
        self.bump(); // opening `"`
        loop {
            match self.peek() {
                None | Some(b'\n') => {
                    sink.emit(
                        Diagnostic::error("unterminated string literal")
                            .at(self.span(start, self.pos)),
                    );
                    return;
                }
                Some(b'"') => {
                    self.bump();
                    return;
                }
                Some(b'\\') => {
                    self.bump(); // backslash
                    self.bump(); // escaped byte (if any)
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    /// Consume a punctuation token, preferring the longest match so `::` never
    /// lexes as two `:` and `<<` never as two `<`.
    fn punctuation(&mut self, sink: &mut DiagnosticSink, start: usize) -> TokenKind {
        let two = self.peek_at(1);
        // Two-character operators first.
        let two_char = match (self.peek(), two) {
            (Some(b':'), Some(b':')) => Some(TokenKind::ColonColon),
            (Some(b'.'), Some(b'.')) => Some(TokenKind::DotDot),
            (Some(b'='), Some(b'=')) => Some(TokenKind::EqEq),
            (Some(b'!'), Some(b'=')) => Some(TokenKind::BangEq),
            (Some(b'<'), Some(b'=')) => Some(TokenKind::LtEq),
            (Some(b'>'), Some(b'=')) => Some(TokenKind::GtEq),
            (Some(b'='), Some(b'>')) => Some(TokenKind::FatArrow),
            (Some(b'-'), Some(b'>')) => Some(TokenKind::Arrow),
            (Some(b'<'), Some(b'<')) => Some(TokenKind::Shl),
            (Some(b'>'), Some(b'>')) => Some(TokenKind::Shr),
            // Compound assignments (`x += e` etc.), desugared in the parser.
            (Some(b'+'), Some(b'=')) => Some(TokenKind::PlusEq),
            (Some(b'-'), Some(b'=')) => Some(TokenKind::MinusEq),
            (Some(b'*'), Some(b'=')) => Some(TokenKind::StarEq),
            (Some(b'/'), Some(b'=')) => Some(TokenKind::SlashEq),
            (Some(b'%'), Some(b'=')) => Some(TokenKind::PercentEq),
            (Some(b'&'), Some(b'=')) => Some(TokenKind::AmpEq),
            (Some(b'|'), Some(b'=')) => Some(TokenKind::PipeEq),
            _ => None,
        };
        if let Some(kind) = two_char {
            self.pos += 2;
            return kind;
        }

        let one = self.bump().unwrap();
        match one {
            b'(' => TokenKind::LParen,
            b')' => TokenKind::RParen,
            b'{' => TokenKind::LBrace,
            b'}' => TokenKind::RBrace,
            b'[' => TokenKind::LBracket,
            b']' => TokenKind::RBracket,
            b'<' => TokenKind::Lt,
            b'>' => TokenKind::Gt,
            b':' => TokenKind::Colon,
            b';' => TokenKind::Semi,
            b',' => TokenKind::Comma,
            b'.' => TokenKind::Dot,
            b'=' => TokenKind::Eq,
            b'&' => TokenKind::Amp,
            b'|' => TokenKind::Pipe,
            b'+' => TokenKind::Plus,
            b'-' => TokenKind::Minus,
            b'*' => TokenKind::Star,
            b'/' => TokenKind::Slash,
            b'!' => TokenKind::Bang,
            b'#' => TokenKind::Pound,
            b'$' => TokenKind::Dollar,
            // `%` alone is the remainder; in a run of operator punctuation
            // it is part of a custom operator.
            b'%' if !self
                .peek()
                .is_some_and(|c| matches!(c, b'%' | b'^' | b'~' | b'?' | b'`')) =>
            {
                TokenKind::Percent
            }
            b'%' | b'^' | b'~' | b'?' | b'`' => {
                while self
                    .peek()
                    .is_some_and(|c| matches!(c, b'%' | b'^' | b'~' | b'?' | b'`'))
                {
                    self.bump();
                }
                TokenKind::CustomOp
            }
            _ => {
                // A run of unrecognized bytes is one mistake, not one per
                // byte. `@@@` reported three times, and the parser then
                // retried each `Unknown` token as a fresh statement, turning
                // one stray token into nine diagnostics.
                while self.peek().is_some_and(unrecognized_byte) {
                    self.bump();
                }
                let text = &self.src[start..self.pos];
                let noun = if text.chars().count() == 1 {
                    "character"
                } else {
                    "characters"
                };
                sink.emit(
                    Diagnostic::error(format!("unexpected {noun} `{text}`"))
                        .at(self.span(start, self.pos)),
                );
                TokenKind::Unknown
            }
        }
    }

    // --- cursor helpers -----------------------------------------------------

    /// Advance past any run of whitespace.
    fn skip_whitespace(&mut self) {
        while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            self.bump();
        }
    }

    /// The byte at the cursor, or `None` at end of input.
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    /// The byte `n` positions ahead, or `None` past the end.
    fn peek_at(&self, n: usize) -> Option<u8> {
        self.bytes.get(self.pos + n).copied()
    }

    /// Consume and return the byte at the cursor.
    fn bump(&mut self) -> Option<u8> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    /// A span over `[start, end)` in this lexer's file.
    fn span(&self, start: usize, end: usize) -> Span {
        Span::new(self.file, start as u32..end as u32)
    }
}

/// Whether `c` may begin an identifier.
fn is_ident_start(c: u8) -> bool {
    c == b'_' || c.is_ascii_alphabetic()
}

/// Whether `c` may continue an identifier.
fn is_ident_continue(c: u8) -> bool {
    c == b'_' || c.is_ascii_alphanumeric()
}

/// Whether `c` is a decimal digit.
fn is_dec_digit(c: u8) -> bool {
    c.is_ascii_digit()
}

/// Whether `c` is a hexadecimal digit.
fn is_hex_digit(c: u8) -> bool {
    c.is_ascii_hexdigit()
}

/// Whether `c` is a binary digit.
fn is_bin_digit(c: u8) -> bool {
    c == b'0' || c == b'1'
}

/// The keyword `s` spells, or `None` for an ordinary identifier. Analogue
/// words are deliberately absent so they lex as identifiers and are rejected
/// later with a Phase-2 diagnostic.
fn keyword_kind(s: &str) -> Option<TokenKind> {
    Some(match s {
        "module" => TokenKind::Module,
        "using" => TokenKind::Using,
        "use" => TokenKind::Use,
        "type" => TokenKind::Type,
        "super" => TokenKind::Super,
        "pub" => TokenKind::Pub,
        "entity" => TokenKind::Entity,
        "impl" => TokenKind::Impl,
        "struct" => TokenKind::Struct,
        "view" => TokenKind::View,
        "enum" => TokenKind::Enum,
        "trait" => TokenKind::Trait,
        "attr" => TokenKind::Attr,
        "const" => TokenKind::Const,
        "let" => TokenKind::Let,
        "fn" => TokenKind::Fn,
        "macro" => TokenKind::Macro,
        "process" => TokenKind::Process,
        "in" => TokenKind::In,
        "out" => TokenKind::Out,
        "inout" => TokenKind::Inout,
        "if" => TokenKind::If,
        "else" => TokenKind::Else,
        "match" => TokenKind::Match,
        "for" => TokenKind::For,
        "while" => TokenKind::While,
        "static" => TokenKind::Static,
        "return" => TokenKind::Return,
        "extern" => TokenKind::Extern,
        "self" => TokenKind::SelfKw,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::token::TokenKind::*;

    /// Lex `src`, returning its token kinds and how many errors were reported.
    fn lex(src: &str) -> (Vec<TokenKind>, usize) {
        let mut sink = DiagnosticSink::new();
        let kinds: Vec<TokenKind> = Lexer::new(FileId(0), src)
            .tokenize(&mut sink)
            .into_iter()
            .map(|t| t.kind)
            .collect();
        (kinds, sink.error_count())
    }

    /// Lex `src` and return just the token kinds.
    fn kinds(src: &str) -> Vec<TokenKind> {
        lex(src).0
    }

    #[test]
    /// Empty and whitespace-only input still terminates with `Eof`.
    fn empty_input_is_just_eof() {
        assert_eq!(kinds(""), vec![Eof]);
        assert_eq!(kinds("   \n\t "), vec![Eof]);
    }

    #[test]
    /// Keywords are recognized, but analogue words stay identifiers so the type
    /// checker can reject them with a Phase-2 diagnostic.
    fn keywords_vs_identifiers() {
        assert_eq!(
            kinds("entity impl process"),
            vec![Entity, Impl, Process, Eof]
        );
        // Analogue keywords are not recognised in Phase 1: plain idents.
        assert_eq!(
            kinds("domain across through"),
            vec![Ident, Ident, Ident, Eof]
        );
        // `self` is a keyword; `true`/`false` are enum idents, not keywords.
        assert_eq!(kinds("self::Mode"), vec![SelfKw, ColonColon, Ident, Eof]);
        assert_eq!(kinds("true false"), vec![Ident, Ident, Eof]);
    }

    #[test]
    /// Qualified attributes and character literals tokenize independently.
    fn attribute_access_vs_character_literal() {
        assert_eq!(kinds("'0' 'X'"), vec![CharacterLit, CharacterLit, Eof]);
        assert_eq!(kinds("sig::event"), vec![Ident, ColonColon, Ident, Eof]);
        assert_eq!(kinds("self::length"), vec![SelfKw, ColonColon, Ident, Eof]);
        // Attribute access immediately before a character literal.
        assert_eq!(
            kinds("q::old == '1'"),
            vec![Ident, ColonColon, Ident, EqEq, CharacterLit, Eof]
        );
    }

    #[test]
    /// A token's span must cover exactly its own text, since every diagnostic
    /// location is derived from it.
    fn spans_cover_the_token_text() {
        let mut sink = DiagnosticSink::new();
        let toks = Lexer::new(FileId(0), "entity Counter").tokenize(&mut sink);
        assert_eq!(toks[0].span.start, 0);
        assert_eq!(toks[0].span.end, 6);
        assert_eq!(toks[1].span.start, 7);
        assert_eq!(toks[1].span.end, 14);
    }

    #[test]
    /// Decimal, hex and binary literals all lex as `Int`, with `_` separators
    /// allowed inside each.
    fn numbers_decimal_hex_binary() {
        assert_eq!(kinds("42 0xFF 0b1010"), vec![Int, Int, Int, Eof]);
        assert_eq!(kinds("1_000 0xff_ff 0b1010_0101"), vec![Int, Int, Int, Eof]);
        // A suffix is a separate identifier token, not part of the number.
        assert_eq!(kinds("100n"), vec![Int, Ident, Eof]);
        // An underscore only belongs to a number when followed by another
        // digit; suffix-like identifiers remain separate.
        assert_eq!(kinds("100_ns"), vec![Int, Ident, Eof]);
    }

    #[test]
    /// `1000.0` is a float but `0..10` is two integers around a `..`; the
    /// fractional point must not swallow a range.
    fn floats_and_ranges_are_distinguished() {
        assert_eq!(kinds("1000.0 1_000.25_5"), vec![Float, Float, Eof]);
        // The `f`-style suffix is a separate identifier, mirroring signed suffixes.
        assert_eq!(kinds("1000.0f"), vec![Float, Ident, Eof]);
        // A double dot is a range, never a float.
        assert_eq!(kinds("31..0"), vec![Int, DotDot, Int, Eof]);
        // A trailing dot with no digit is not a fraction.
        assert_eq!(kinds("1.foo"), vec![Int, Dot, Ident, Eof]);
    }

    #[test]
    /// An exponent makes a float, with or without a fraction and a sign; an
    /// `e` with no digit behind it is a suffix, and a hex digit `e` a digit.
    fn exponents_make_floats() {
        assert_eq!(
            kinds("1.5e3 2.5e-1 1e3 4E+2 1_0e1_0"),
            vec![Float, Float, Float, Float, Float, Eof]
        );
        assert_eq!(kinds("1.5e3ns"), vec![Float, Ident, Eof]);
        assert_eq!(
            kinds("2em 1eV 3e"),
            vec![Int, Ident, Int, Ident, Int, Ident, Eof]
        );
        assert_eq!(kinds("2e-x"), vec![Int, Ident, Minus, Ident, Eof]);
        assert_eq!(kinds("0x1e3 0xe-1"), vec![Int, Int, Minus, Int, Eof]);
        assert_eq!(kinds("0b1e3"), vec![Int, Ident, Eof]);
        assert_eq!(kinds("1..2e3"), vec![Int, DotDot, Float, Eof]);
    }

    #[test]
    /// An exponent no `real` reaches is reported where it stands.
    fn an_exponent_of_five_digits_is_reported() {
        assert_eq!(lex("1e9999"), (vec![Float, Eof], 0));
        assert_eq!(lex("1e10000"), (vec![Float, Eof], 1));
    }

    #[test]
    /// Logic values lex as character literals and quoted text as strings.
    fn logic_and_string_literals() {
        assert_eq!(
            kinds("'0' '1' 'Z' 'X'"),
            vec![CharacterLit, CharacterLit, CharacterLit, CharacterLit, Eof]
        );
        assert_eq!(kinds("\"work\""), vec![StrLit, Eof]);
        // Prefixed strings are not special tokens: an ident glued to a string.
        // The prefix becomes a string overload later. `?` lives inside the
        // string body, so it is never a standalone token.
        assert_eq!(kinds("b\"01??\""), vec![Ident, StrLit, Eof]);
        assert_eq!(kinds("x\"05AB\""), vec![Ident, StrLit, Eof]);
    }

    #[test]
    /// Multi-character punctuation takes the longest match.
    fn multi_char_punctuation() {
        assert_eq!(
            kinds(":: .. == => -> << >>"),
            vec![ColonColon, DotDot, EqEq, FatArrow, Arrow, Shl, Shr, Eof],
        );
        // `::` must win over two `:` tokens.
        assert_eq!(kinds("State::Idle"), vec![Ident, ColonColon, Ident, Eof]);
    }

    #[test]
    /// An attribute application lexes as its individual punctuation and name
    /// rather than a single token.
    fn attribute_application_pound_bracket() {
        assert_eq!(kinds("#[top]"), vec![Pound, LBracket, Ident, RBracket, Eof]);
    }

    #[test]
    /// Comments are retained as trivia tokens, including nested block comments,
    /// so the formatter can reproduce them.
    fn comments_are_trivia_tokens() {
        assert_eq!(kinds("a // tail\nb"), vec![Ident, Comment, Ident, Eof]);
        assert_eq!(
            kinds("a /* x /* nested */ y */ b"),
            vec![Ident, Comment, Ident, Eof]
        );
    }

    #[test]
    /// A representative declaration lexes with no errors and the expected
    /// sequence.
    fn assignment_line_lexes_cleanly() {
        let (ks, errors) = lex("let clk: Bit = '0';");
        assert_eq!(errors, 0);
        assert_eq!(
            ks,
            vec![Let, Ident, Colon, Ident, Eq, CharacterLit, Semi, Eof]
        );
    }

    #[test]
    /// An unterminated string reports once and still ends the stream in `Eof`,
    /// so the parser always receives a complete token sequence.
    fn error_recovery_reports_and_continues() {
        // Unterminated string: one error, stream still ends in Eof.
        let (ks, errors) = lex("\"oops");
        assert_eq!(errors, 1);
        assert_eq!(ks.last(), Some(&Eof));

        // Stray non-operator punctuation is unknown but does not stop lexing.
        let (ks, errors) = lex("a @ b");
        assert_eq!(errors, 1);
        assert_eq!(ks, vec![Ident, Unknown, Ident, Eof]);
    }
}
