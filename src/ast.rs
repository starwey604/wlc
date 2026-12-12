// SPDX-License-Identifier: ISC
/// A source location, using one-based line and column numbers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Span {
    /// Index into the loaded schema's source files (zero for standalone input).
    pub file: usize,
    pub offset: usize,
    pub length: usize,
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Spanned<T> {
    pub value: T,
    pub span: Span,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Schema {
    pub version: Spanned<u32>,
    /// File-relative imports. Resolve with load_schema() before semantic analysis.
    pub imports: Vec<Spanned<String>>,
    /// Globally reserved message or enum IDs.
    pub reserved_ids: Vec<Spanned<u16>>,
    pub declarations: Vec<Declaration>,
    pub rpcs: Vec<RpcDeclaration>,
    pub nodes: Vec<NodeDeclaration>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Declaration {
    Message(Message),
    Enum(Enum),
}

impl Declaration {
    pub fn name(&self) -> &Spanned<String> {
        match self {
            Self::Message(message) => &message.name,
            Self::Enum(enumeration) => &enumeration.name,
        }
    }

    pub fn id(&self) -> &Spanned<u16> {
        match self {
            Self::Message(message) => &message.id,
            Self::Enum(enumeration) => &enumeration.id,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Message {
    pub name: Spanned<String>,
    pub id: Spanned<u16>,
    /// Field numbers that cannot be reused.
    pub reserved_numbers: Vec<Spanned<u16>>,
    pub fields: Vec<Field>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Enum {
    pub name: Spanned<String>,
    pub id: Spanned<u16>,
    /// Enum values that cannot be reused.
    pub reserved_numbers: Vec<Spanned<i32>>,
    pub values: Vec<EnumValue>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Field {
    pub cardinality: Cardinality,
    pub ty: Spanned<String>,
    /// Maximum encoded byte length for a bounded `string` or `bytes` field.
    pub max_length: Option<Spanned<u16>>,
    pub name: Spanned<String>,
    pub number: Spanned<u16>,
    pub default: Option<Spanned<Literal>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cardinality {
    Optional,
    Required,
    Repeated,
    BoundedRepeated(u16),
    /// One optional, length-delimited occurrence containing exactly `count`
    /// fixed-width numeric elements.
    Packed(u16),
    /// One required, length-delimited occurrence containing exactly `count`
    /// fixed-width numeric elements.
    RequiredPacked(u16),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnumValue {
    pub name: Spanned<String>,
    pub number: Spanned<i32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Literal {
    Integer(IntegerLiteral),
    Boolean(bool),
    String(String),
}

/// A decimal integer literal kept losslessly until its declared type is known.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IntegerLiteral {
    pub negative: bool,
    pub magnitude: u64,
}

impl IntegerLiteral {
    pub fn as_i8(self) -> Option<i8> {
        self.as_i32().and_then(|value| i8::try_from(value).ok())
    }

    pub fn as_i16(self) -> Option<i16> {
        self.as_i32().and_then(|value| i16::try_from(value).ok())
    }

    pub fn as_i32(self) -> Option<i32> {
        if self.negative {
            let limit = i32::MAX as u64 + 1;
            if self.magnitude > limit {
                None
            } else if self.magnitude == limit {
                Some(i32::MIN)
            } else {
                Some(-(self.magnitude as i32))
            }
        } else {
            i32::try_from(self.magnitude).ok()
        }
    }

    pub fn as_i64(self) -> Option<i64> {
        if self.negative {
            let limit = i64::MAX as u64 + 1;
            if self.magnitude > limit {
                None
            } else if self.magnitude == limit {
                Some(i64::MIN)
            } else {
                Some(-(self.magnitude as i64))
            }
        } else {
            i64::try_from(self.magnitude).ok()
        }
    }

    pub fn as_u32(self) -> Option<u32> {
        (!self.negative)
            .then(|| u32::try_from(self.magnitude).ok())
            .flatten()
    }

    pub fn as_u8(self) -> Option<u8> {
        self.as_u32().and_then(|value| u8::try_from(value).ok())
    }

    pub fn as_u16(self) -> Option<u16> {
        self.as_u32().and_then(|value| u16::try_from(value).ok())
    }

    pub fn as_u64(self) -> Option<u64> {
        (!self.negative).then_some(self.magnitude)
    }
}

impl std::fmt::Display for IntegerLiteral {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.negative && self.magnitude != 0 {
            write!(formatter, "-{}", self.magnitude)
        } else {
            write!(formatter, "{}", self.magnitude)
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RpcDeclaration {
    pub name: Spanned<String>,
    pub request: Spanned<String>,
    pub response: Spanned<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouteKind {
    Send,
    Recv,
    Serve,
    Call,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NodeRoute {
    pub kind: RouteKind,
    pub name: Spanned<String>,
    pub signature: Option<(Spanned<String>, Spanned<String>)>,
    pub handler: Option<Spanned<String>>,
    pub codec: Option<Spanned<String>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NodeSettingValue {
    Integer(IntegerLiteral),
    Identifier(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NodeDeclaration {
    pub name: Spanned<String>,
    pub settings: Vec<(Spanned<String>, Spanned<NodeSettingValue>)>,
    pub routes: Vec<NodeRoute>,
}
