// SPDX-License-Identifier: Apache-2.0
use crate::ast::{IntegerLiteral, Span};
use logos::Logos;

#[derive(Logos, Clone, Debug, Eq, PartialEq)]
#[logos(skip r"\s+")]
#[logos(skip(r"//[^\n]*", allow_greedy = true))]
#[logos(error = TokenError)]
pub(crate) enum TokenKind {
    #[regex("[a-zA-Z_][a-zA-Z_0-9]*", |lex| lex.slice().to_owned())]
    Identifier(String),
    #[regex("-?[0-9]+", read_number)]
    Number(IntegerLiteral),
    #[token("\"", read_string)]
    String(String),
    #[token("version")]
    Version,
    #[token("import")]
    Import,
    #[token("message")]
    Message,
    #[token("enum")]
    Enum,
    #[token("optional")]
    Optional,
    #[token("required")]
    Required,
    #[token("repeated")]
    Repeated,
    #[token("packed")]
    Packed,
    #[token("default")]
    Default,
    #[token("reserved")]
    Reserved,
    #[token("true")]
    True,
    #[token("false")]
    False,
    #[token("=")]
    Equal,
    #[token("@")]
    At,
    #[token("(")]
    LeftParen,
    #[token(")")]
    RightParen,
    #[token(";")]
    Semicolon,
    #[token("{")]
    LeftBrace,
    #[token("}")]
    RightBrace,
    #[token("[")]
    LeftBracket,
    #[token("]")]
    RightBracket,
    #[token("<")]
    Less,
    #[token(">")]
    Greater,
    #[token("->")]
    Arrow,
    End,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LexError {
    pub span: Span,
    pub message: String,
}

impl std::fmt::Display for LexError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{}:{}: {}",
            self.span.line, self.span.column, self.message
        )
    }
}

#[derive(Default, Clone, Debug, PartialEq)]
pub(crate) enum TokenError {
    #[default]
    Unexpected,
    At(usize, String),
}

fn read_number(lex: &mut logos::Lexer<TokenKind>) -> Result<IntegerLiteral, TokenError> {
    let number = lex.slice();
    Ok(IntegerLiteral {
        negative: number.starts_with('-'),
        magnitude: number
            .trim_start_matches('-')
            .parse()
            .map_err(|_| TokenError::At(0, "integer literal is out of range".into()))?,
    })
}

fn read_string(lex: &mut logos::Lexer<TokenKind>) -> Result<String, TokenError> {
    let mut value = String::new();
    let mut chars = lex.remainder().char_indices();
    while let Some((i, ch)) = chars.next() {
        match ch {
            '"' => {
                lex.bump(i + 1);
                return Ok(value);
            }
            '\n' | '\r' => {
                return Err(TokenError::At(
                    0,
                    "string literals cannot contain a newline".into(),
                ));
            }
            '\\' => {
                let (pos, escape) = chars
                    .next()
                    .ok_or_else(|| TokenError::At(i + 2, "unterminated escape sequence".into()))?;
                value.push(match escape {
                    '"' | '\\' => escape,
                    'n' => '\n',
                    't' => '\t',
                    _ => {
                        return Err(TokenError::At(
                            pos + 1,
                            format!("unsupported escape `\\{escape}`"),
                        ));
                    }
                });
            }
            _ => value.push(ch),
        }
    }
    Err(TokenError::At(0, "unterminated string literal".into()))
}

pub(crate) fn tokenize(source: &str, file: usize) -> Result<Vec<Token>, LexError> {
    let mut tokens = Vec::new();
    let mut lex = TokenKind::lexer(source);
    let (mut line, mut column, mut previous) = (1, 1, 0);
    loop {
        let next = lex.next();
        let range = lex.span();
        let mut offset = range.start;
        if let Some(Err(TokenError::At(relative, _))) = &next {
            offset += relative;
        }
        // Advance by Unicode scalar columns, while keeping byte offsets for miette.
        for ch in source[previous..offset].chars() {
            if ch == '\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }
        previous = offset;
        let mut span = Span {
            file,
            offset,
            length: range.len(),
            line,
            column,
        };
        let kind = match next {
            Some(Ok(kind)) => kind,
            None => {
                tokens.push(Token {
                    kind: TokenKind::End,
                    span,
                });
                return Ok(tokens);
            }
            Some(Err(err)) => {
                span.length = 0;
                let message = match err {
                    TokenError::At(_, message) => message,
                    TokenError::Unexpected => match source[offset..].chars().next().unwrap() {
                        '-' => "expected digits after `-`".into(),
                        ch => format!("unexpected character `{ch}`"),
                    },
                };
                return Err(LexError { span, message });
            }
        };
        tokens.push(Token { kind, span });
    }
}
