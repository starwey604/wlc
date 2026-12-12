// SPDX-License-Identifier: ISC
use std::collections::HashSet;

use miette::{Diagnostic, SourceSpan};
use thiserror::Error;

use crate::{
    ast::{
        Cardinality, Declaration, Enum, EnumValue, Field, IntegerLiteral, Literal, Message,
        NodeDeclaration, NodeRoute, NodeSettingValue, RouteKind, RpcDeclaration, Schema, Span,
        Spanned,
    },
    lexer::{LexError, Token, TokenKind, tokenize},
};

#[derive(Clone, Debug, Diagnostic, Error, Eq, PartialEq)]
#[error("{message}")]
#[diagnostic(code(wlc::schema))]
pub struct ParseError {
    #[label("{message}")]
    source_span: SourceSpan,
    pub span: Span,
    pub message: String,
}

impl From<LexError> for ParseError {
    fn from(error: LexError) -> Self {
        Self::new(error.span, error.message)
    }
}

impl ParseError {
    pub(crate) fn new(span: Span, message: impl Into<String>) -> Self {
        Self {
            source_span: (span.offset, span.length).into(),
            span,
            message: message.into(),
        }
    }
}

/// Parses and validates a Wirelink schema source file.
pub fn parse_schema(source: &str) -> Result<Schema, ParseError> {
    parse_file(source, 0)
}

pub(crate) fn parse_file(source: &str, file: usize) -> Result<Schema, ParseError> {
    Parser::new(tokenize(source, file)?).parse_schema()
}

#[derive(Default)]
pub(crate) struct DeclarationNamespace {
    names: HashSet<String>,
    ids: HashSet<u16>,
    reserved: HashSet<u16>,
}
impl DeclarationNamespace {
    pub(crate) fn reserve(&mut self, reserved: &Spanned<u16>) -> Result<(), ParseError> {
        if !self.reserved.insert(reserved.value) {
            return Err(ParseError::new(
                reserved.span,
                format!("duplicate reserved declaration ID {}", reserved.value),
            ));
        }
        if self.ids.contains(&reserved.value) {
            return Err(ParseError::new(
                reserved.span,
                format!(
                    "declaration ID {} is both active and reserved",
                    reserved.value
                ),
            ));
        }
        Ok(())
    }
    pub(crate) fn declare(&mut self, declaration: &Declaration) -> Result<(), ParseError> {
        if !self.names.insert(declaration.name().value.clone()) {
            return Err(ParseError::new(
                declaration.name().span,
                format!("duplicate declaration `{}`", declaration.name().value),
            ));
        }
        if !self.ids.insert(declaration.id().value) {
            return Err(ParseError::new(
                declaration.id().span,
                format!("duplicate declaration id {}", declaration.id().value),
            ));
        }
        if self.reserved.contains(&declaration.id().value) {
            return Err(ParseError::new(
                declaration.id().span,
                format!(
                    "declaration ID {} is both active and reserved",
                    declaration.id().value
                ),
            ));
        }
        Ok(())
    }
}

struct Parser {
    tokens: Vec<Token>,
    position: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            position: 0,
        }
    }

    fn parse_schema(&mut self) -> Result<Schema, ParseError> {
        let version_span = self.current().span;
        let version = if matches!(self.current().kind, TokenKind::Version) {
            self.advance();
            let version = self.positive_u32("schema version")?;
            self.expect_symbol(TokenKind::Semicolon, "`;` after version")?;
            version
        } else {
            Spanned {
                value: 1,
                span: version_span,
            }
        };

        let mut declarations = Vec::new();
        let mut rpcs = Vec::new();
        let mut nodes = Vec::new();
        let mut imports = Vec::new();
        let mut namespace = DeclarationNamespace::default();
        let mut reserved_ids = Vec::new();
        while !matches!(self.current().kind, TokenKind::End) {
            if self.word("rpc") {
                self.advance();
                let name = self.identifier("RPC name")?;
                let (request, response) = self.rpc_signature()?;
                self.expect_symbol(TokenKind::Semicolon, "`;` after RPC")?;
                rpcs.push(RpcDeclaration {
                    name,
                    request,
                    response,
                });
                continue;
            }
            if self.word("node") {
                nodes.push(self.parse_node()?);
                continue;
            }
            if matches!(self.current().kind, TokenKind::Import) {
                let start = self.current().span;
                self.position += 1;
                let TokenKind::String(path) = self.current().kind.clone() else {
                    return Err(self.error_current("expected a quoted import path"));
                };
                if path.is_empty() || path.contains(['\n', '\r', '\0']) {
                    return Err(self.error_current("import path must be nonempty and on one line"));
                }
                self.position += 1;
                let end = self.current().span;
                self.expect_symbol(TokenKind::Semicolon, "`;` after import")?;
                imports.push(Spanned {
                    value: path,
                    span: Span {
                        length: end.offset + end.length - start.offset,
                        ..start
                    },
                });
                continue;
            }
            if matches!(self.current().kind, TokenKind::Reserved) {
                let reserved = self.parse_reservation("declaration ID")?;
                namespace.reserve(&reserved)?;
                reserved_ids.push(reserved);
                continue;
            }
            let declaration = match self.current().kind {
                TokenKind::Message => Declaration::Message(self.parse_message()?),
                TokenKind::Enum => Declaration::Enum(self.parse_enum()?),
                _ => {
                    return Err(
                        self.error_current("expected `message`, `enum`, or `reserved` declaration")
                    );
                }
            };
            namespace.declare(&declaration)?;
            declarations.push(declaration);
        }

        if declarations.is_empty() && imports.is_empty() {
            return Err(self.error(
                version_span,
                "a schema must declare at least one message or enum",
            ));
        }
        Ok(Schema {
            version,
            imports,
            reserved_ids,
            declarations,
            rpcs,
            nodes,
        })
    }

    fn word(&self, word: &str) -> bool {
        matches!(&self.current().kind, TokenKind::Identifier(value) if value == word)
    }

    fn rpc_signature(&mut self) -> Result<(Spanned<String>, Spanned<String>), ParseError> {
        self.expect_symbol(TokenKind::LeftParen, "`(` before RPC request")?;
        let request = self.identifier("RPC request message")?;
        self.expect_symbol(TokenKind::RightParen, "`)` after RPC request")?;
        self.expect_symbol(TokenKind::Arrow, "`->` before RPC response")?;
        let response = self.identifier("RPC response message")?;
        Ok((request, response))
    }

    fn parse_node(&mut self) -> Result<NodeDeclaration, ParseError> {
        self.advance();
        let name = self.identifier("node name")?;
        self.expect_symbol(TokenKind::LeftBrace, "`{` before node body")?;
        let mut settings = Vec::new();
        let mut routes = Vec::new();
        while !matches!(self.current().kind, TokenKind::RightBrace) {
            let key = self.identifier("node setting or route")?;
            let kind = match key.value.as_str() {
                "send" => Some(RouteKind::Send),
                "recv" => Some(RouteKind::Recv),
                "serve" => Some(RouteKind::Serve),
                "call" => Some(RouteKind::Call),
                _ => None,
            };
            if let Some(kind) = kind {
                let name = self.identifier("route message or RPC name")?;
                let signature = if matches!(self.current().kind, TokenKind::LeftParen) {
                    if matches!(kind, RouteKind::Send | RouteKind::Recv) {
                        return Err(self
                            .error_current("only RPC routes accept a request/response signature"));
                    }
                    Some(self.rpc_signature()?)
                } else {
                    None
                };
                let handler = if matches!(self.current().kind, TokenKind::Equal) {
                    if kind == RouteKind::Send {
                        return Err(self.error_current("send routes do not accept handlers"));
                    }
                    self.advance();
                    Some(self.identifier("C handler identifier")?)
                } else {
                    None
                };
                let codec = if matches!(self.current().kind, TokenKind::At) {
                    self.advance();
                    let attr = self.identifier("codec attribute")?;
                    if attr.value != "codec" {
                        return Err(self.error(attr.span, "expected @codec"));
                    }
                    if matches!(kind, RouteKind::Serve | RouteKind::Call) {
                        return Err(self.error(attr.span, "RPC always uses schema_v1"));
                    }
                    self.expect_symbol(TokenKind::LeftParen, "`(` after @codec")?;
                    let value = self.identifier("codec name")?;
                    self.expect_symbol(TokenKind::RightParen, "`)` after codec")?;
                    Some(value)
                } else {
                    None
                };
                routes.push(NodeRoute {
                    kind,
                    name,
                    signature,
                    handler,
                    codec,
                });
            } else {
                self.expect_symbol(TokenKind::Equal, "`=` after node setting")?;
                let token = self.current().clone();
                let value = match token.kind {
                    TokenKind::Number(number) => NodeSettingValue::Integer(number),
                    TokenKind::Identifier(word) => NodeSettingValue::Identifier(word),
                    _ => return Err(self.error_current("expected node setting value")),
                };
                self.advance();
                let value = Spanned {
                    value,
                    span: token.span,
                };
                settings.push((key, value));
            }
            self.expect_symbol(TokenKind::Semicolon, "`;` after node member")?;
        }
        self.advance();
        Ok(NodeDeclaration {
            name,
            settings,
            routes,
        })
    }

    fn parse_message(&mut self) -> Result<Message, ParseError> {
        self.expect_keyword(TokenKind::Message, "`message`")?;
        let name = self.identifier("message name")?;
        let id = self.schema_id("message id")?;
        self.expect_symbol(TokenKind::LeftBrace, "`{` before message fields")?;

        let mut fields = Vec::new();
        let mut names = HashSet::new();
        let mut numbers = HashSet::new();
        let mut reserved_numbers = Vec::new();
        let mut reserved_number_values = HashSet::new();
        while !matches!(self.current().kind, TokenKind::RightBrace) {
            if matches!(self.current().kind, TokenKind::End) {
                return Err(self.error_current("expected `}` to close message"));
            }
            if matches!(self.current().kind, TokenKind::Reserved) {
                let reserved = self.parse_reservation("field number")?;
                if !reserved_number_values.insert(reserved.value) {
                    return Err(self.error(
                        reserved.span,
                        format!("duplicate reserved field number {}", reserved.value),
                    ));
                }
                if numbers.contains(&reserved.value) {
                    return Err(self.error(
                        reserved.span,
                        format!(
                            "field number {} is both active and reserved",
                            reserved.value
                        ),
                    ));
                }
                reserved_numbers.push(reserved);
                continue;
            }
            let field = self.parse_field()?;
            if !names.insert(field.name.value.clone()) {
                return Err(self.error(
                    field.name.span,
                    format!("duplicate field `{}`", field.name.value),
                ));
            }
            if !numbers.insert(field.number.value) {
                return Err(self.error(
                    field.number.span,
                    format!("duplicate field number {}", field.number.value),
                ));
            }
            if reserved_number_values.contains(&field.number.value) {
                return Err(self.error(
                    field.number.span,
                    format!(
                        "field number {} is both active and reserved",
                        field.number.value
                    ),
                ));
            }
            fields.push(field);
        }
        self.advance();
        Ok(Message {
            name,
            id,
            reserved_numbers,
            fields,
        })
    }

    fn parse_field(&mut self) -> Result<Field, ParseError> {
        let cardinality = match self.current().kind {
            TokenKind::Optional => {
                self.advance();
                if matches!(self.current().kind, TokenKind::Packed) {
                    self.advance();
                    Cardinality::Packed(0)
                } else {
                    Cardinality::Optional
                }
            }
            TokenKind::Required => {
                self.advance();
                if matches!(self.current().kind, TokenKind::Repeated) {
                    return Err(self.error_current("required fields cannot be repeated"));
                }
                if matches!(self.current().kind, TokenKind::Packed) {
                    self.advance();
                    Cardinality::RequiredPacked(0)
                } else {
                    Cardinality::Required
                }
            }
            TokenKind::Repeated => {
                self.advance();
                Cardinality::Repeated
            }
            TokenKind::Packed => {
                self.advance();
                // The count follows the field name, after its type has been parsed.
                Cardinality::RequiredPacked(0)
            }
            _ => Cardinality::Required,
        };
        let ty = self.identifier("field type")?;
        let max_length = if matches!(self.current().kind, TokenKind::Less) {
            self.advance();
            let bound = self.positive_u16("string/bytes bound")?;
            self.expect_symbol(TokenKind::Greater, "`>` after string/bytes bound")?;
            Some(bound)
        } else {
            None
        };
        let name = self.identifier("field name")?;
        let cardinality = if matches!(
            cardinality,
            Cardinality::Packed(_) | Cardinality::RequiredPacked(_)
        ) {
            self.expect_symbol(TokenKind::LeftBracket, "`[` before packed element count")?;
            let count = self.positive_u16("packed element count")?;
            self.expect_symbol(TokenKind::RightBracket, "`]` after packed element count")?;
            if matches!(cardinality, Cardinality::RequiredPacked(_)) {
                Cardinality::RequiredPacked(count.value)
            } else {
                Cardinality::Packed(count.value)
            }
        } else if cardinality == Cardinality::Repeated
            && matches!(self.current().kind, TokenKind::Less)
        {
            self.advance();
            let bound = self.positive_u16("repeated element bound")?;
            self.expect_symbol(TokenKind::Greater, "`>` after repeated element bound")?;
            Cardinality::BoundedRepeated(bound.value)
        } else {
            cardinality
        };
        let number = self.schema_id("field number")?;
        let default = if matches!(self.current().kind, TokenKind::LeftBracket) {
            self.advance();
            if cardinality != Cardinality::Optional {
                let kind = match cardinality {
                    Cardinality::Required | Cardinality::RequiredPacked(_) => "required",
                    Cardinality::Repeated | Cardinality::BoundedRepeated(_) => "repeated",
                    Cardinality::Packed(_) => "packed",
                    Cardinality::Optional => unreachable!(),
                };
                return Err(
                    self.error_current(format!("{kind} fields cannot declare a default value"))
                );
            }
            self.expect_keyword(TokenKind::Default, "`default` option")?;
            self.expect_symbol(TokenKind::Equal, "`=` after `default`")?;
            let default = self.literal()?;
            self.expect_symbol(TokenKind::RightBracket, "`]` after field option")?;
            Some(default)
        } else {
            None
        };
        self.expect_symbol(TokenKind::Semicolon, "`;` after field")?;
        Ok(Field {
            cardinality,
            ty,
            max_length,
            name,
            number,
            default,
        })
    }

    fn parse_reservation(&mut self, description: &str) -> Result<Spanned<u16>, ParseError> {
        self.expect_keyword(TokenKind::Reserved, "`reserved`")?;
        let number = self.positive_u16(description)?;
        self.expect_symbol(TokenKind::Semicolon, "`;` after reserved ID")?;
        Ok(number)
    }

    fn parse_i32_reservation(&mut self, description: &str) -> Result<Spanned<i32>, ParseError> {
        self.expect_keyword(TokenKind::Reserved, "`reserved`")?;
        let number = self.i32(description)?;
        self.expect_symbol(TokenKind::Semicolon, "`;` after reserved ID")?;
        Ok(number)
    }

    fn parse_enum(&mut self) -> Result<Enum, ParseError> {
        self.expect_keyword(TokenKind::Enum, "`enum`")?;
        let name = self.identifier("enum name")?;
        let id = self.schema_id("enum id")?;
        self.expect_symbol(TokenKind::LeftBrace, "`{` before enum values")?;

        let mut values = Vec::new();
        let mut names = HashSet::new();
        let mut numbers = HashSet::new();
        let mut reserved_numbers = Vec::new();
        let mut reserved_number_values = HashSet::new();
        while !matches!(self.current().kind, TokenKind::RightBrace) {
            if matches!(self.current().kind, TokenKind::End) {
                return Err(self.error_current("expected `}` to close enum"));
            }
            if matches!(self.current().kind, TokenKind::Reserved) {
                let reserved = self.parse_i32_reservation("enum value")?;
                if !reserved_number_values.insert(reserved.value) {
                    return Err(self.error(
                        reserved.span,
                        format!("duplicate reserved enum value {}", reserved.value),
                    ));
                }
                if numbers.contains(&reserved.value) {
                    return Err(self.error(
                        reserved.span,
                        format!("enum value {} is both active and reserved", reserved.value),
                    ));
                }
                reserved_numbers.push(reserved);
                continue;
            }
            let value_name = self.identifier("enum value name")?;
            self.expect_symbol(TokenKind::Equal, "`=` after enum value name")?;
            let number = self.i32("enum value")?;
            self.expect_symbol(TokenKind::Semicolon, "`;` after enum value")?;
            if !names.insert(value_name.value.clone()) {
                return Err(self.error(
                    value_name.span,
                    format!("duplicate enum value `{}`", value_name.value),
                ));
            }
            if !numbers.insert(number.value) {
                return Err(self.error(
                    number.span,
                    format!("duplicate enum value {}", number.value),
                ));
            }
            if reserved_number_values.contains(&number.value) {
                return Err(self.error(
                    number.span,
                    format!("enum value {} is both active and reserved", number.value),
                ));
            }
            values.push(EnumValue {
                name: value_name,
                number,
            });
        }
        self.advance();
        if values.is_empty() {
            return Err(self.error(name.span, "an enum must declare at least one value"));
        }
        Ok(Enum {
            name,
            id,
            reserved_numbers,
            values,
        })
    }

    /// IDs are explicit attributes, not assignments. Keep the original `= N`
    /// spelling readable so existing schemas retain their wire identities.
    fn schema_id(&mut self, description: &str) -> Result<Spanned<u16>, ParseError> {
        if matches!(self.current().kind, TokenKind::Equal) {
            self.advance();
            return self.positive_u16(description);
        }
        self.expect_symbol(TokenKind::At, "`@id(...)` or legacy `= number`")?;
        let attribute = self.identifier("`id` attribute name")?;
        if attribute.value != "id" {
            return Err(self.error(
                attribute.span,
                format!(
                    "unknown schema attribute `@{}`; expected `@id(...)`",
                    attribute.value
                ),
            ));
        }
        self.expect_symbol(TokenKind::LeftParen, "`(` after `@id`")?;
        let id = self.positive_u16(description)?;
        self.expect_symbol(TokenKind::RightParen, "`)` after ID")?;
        Ok(id)
    }

    fn identifier(&mut self, expected: &str) -> Result<Spanned<String>, ParseError> {
        let token = self.current().clone();
        let value = match token.kind {
            TokenKind::Identifier(value) => value,
            // Keep the newly introduced keyword contextual so an existing
            // declaration or field named `required` still parses.
            TokenKind::Required => "required".to_owned(),
            _ => return Err(self.error(token.span, format!("expected {expected}"))),
        };
        self.advance();
        Ok(Spanned {
            value,
            span: token.span,
        })
    }

    fn literal(&mut self) -> Result<Spanned<Literal>, ParseError> {
        let token = self.current().clone();
        let value = match token.kind {
            TokenKind::Number(value) => Literal::Integer(value),
            TokenKind::String(value) => Literal::String(value),
            TokenKind::True => Literal::Boolean(true),
            TokenKind::False => Literal::Boolean(false),
            _ => {
                return Err(self.error(
                    token.span,
                    "expected integer, string, or boolean default value",
                ));
            }
        };
        self.advance();
        Ok(Spanned {
            value,
            span: token.span,
        })
    }

    fn positive_u16(&mut self, description: &str) -> Result<Spanned<u16>, ParseError> {
        let value = self.integer(description)?;
        let span = value.span;
        match value
            .value
            .as_u32()
            .and_then(|value| u16::try_from(value).ok())
        {
            Some(value) if value > 0 => Ok(Spanned { value, span }),
            _ => Err(self.error(value.span, format!("{description} must be in 1..=65535"))),
        }
    }

    fn positive_u32(&mut self, description: &str) -> Result<Spanned<u32>, ParseError> {
        let value = self.integer(description)?;
        let span = value.span;
        match value.value.as_u32() {
            Some(value) if value > 0 => Ok(Spanned { value, span }),
            _ => Err(self.error(
                value.span,
                format!("{description} must be in 1..=4294967295"),
            )),
        }
    }

    fn i32(&mut self, description: &str) -> Result<Spanned<i32>, ParseError> {
        let value = self.integer(description)?;
        let span = value.span;
        value
            .value
            .as_i32()
            .map(|value| Spanned { value, span })
            .ok_or_else(|| self.error(span, format!("{description} is outside the i32 range")))
    }

    fn integer(&mut self, description: &str) -> Result<Spanned<IntegerLiteral>, ParseError> {
        let token = self.current().clone();
        if let TokenKind::Number(value) = token.kind {
            self.advance();
            Ok(Spanned {
                value,
                span: token.span,
            })
        } else {
            Err(self.error(token.span, format!("expected {description}")))
        }
    }

    fn expect_keyword(&mut self, expected: TokenKind, description: &str) -> Result<(), ParseError> {
        self.expect_symbol(expected, description)
    }
    fn expect_symbol(&mut self, expected: TokenKind, description: &str) -> Result<(), ParseError> {
        if std::mem::discriminant(&self.current().kind) == std::mem::discriminant(&expected) {
            self.advance();
            Ok(())
        } else {
            Err(self.error_current(format!("expected {description}")))
        }
    }
    fn current(&self) -> &Token {
        &self.tokens[self.position]
    }
    fn advance(&mut self) {
        self.position += 1;
    }
    fn error_current(&self, message: impl Into<String>) -> ParseError {
        self.error(self.current().span, message)
    }
    fn error(&self, span: Span, message: impl Into<String>) -> ParseError {
        ParseError::new(span, message)
    }
}
