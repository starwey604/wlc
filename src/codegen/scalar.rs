// SPDX-License-Identifier: Apache-2.0
//! Shared scalar expressions for direct, positional and disposable route codecs.
use super::{c_type, descriptor::field_descriptor_data};
use crate::{
    codec_plan::ValueEncoding,
    semantic::{FieldDefault, FieldSymbol, ResolvedType},
};
use std::fmt::Write;

/// A zero-initialized destination already holds the default when this returns None.
pub(super) fn nonzero_default(field: &FieldSymbol) -> Option<String> {
    let default = field.default.as_ref()?;
    let (_, signed, unsigned, _, _) = field_descriptor_data(field);
    let ty = c_type(&field.ty);
    match default {
        FieldDefault::Bool(true) => Some("true".into()),
        FieldDefault::String(_) => None,
        _ if signed == i64::MIN => Some("INT64_MIN".into()),
        _ if signed != 0 => Some(format!("({ty})INT64_C({signed})")),
        _ if unsigned != 0 => Some(format!("({ty})UINT64_C({unsigned})")),
        _ => None,
    }
}

/// Include the tagged key when present; positional scalar values have no key.
pub(super) fn encoded_size(encoding: ValueEncoding, expr: &str, key_bytes: usize) -> String {
    let arg = match encoding {
        ValueEncoding::Bool => return format!("{}U", key_bytes + 1),
        ValueEncoding::LittleEndian(w) | ValueEncoding::IeeeLittleEndian(w) => {
            return format!("{}U", key_bytes + usize::from(w));
        }
        ValueEncoding::UnsignedVarint(64) => expr.to_owned(),
        ValueEncoding::UnsignedVarint(_) => format!("(uint64_t){expr}"),
        ValueEncoding::ZigzagVarint(64) => format!("wl_codec_zz64({expr})"),
        ValueEncoding::ZigzagVarint(_) | ValueEncoding::EnumZigzag => {
            format!("(uint64_t)wl_codec_zz32({expr})")
        }
        _ => unreachable!("scalar encoding required"),
    };
    if key_bytes == 0 {
        format!("wl_codec_vsize({arg})")
    } else {
        format!("{key_bytes}U + wl_codec_vsize({arg})")
    }
}

pub(super) fn emit_scalar_write(
    out: &mut String,
    field: &FieldSymbol,
    expr: &str,
    indent: &str,
    positional_fixed32_varint: bool,
) {
    match field.ty {
        ResolvedType::Bool => {
            writeln!(out, "{indent}*cursor++ = ({expr}) ? 1U : 0U;").unwrap();
        }
        ResolvedType::Uint8 | ResolvedType::Uint16 | ResolvedType::Uint32 => {
            writeln!(
                out,
                "{indent}cursor = wl_codec_putv(cursor, (uint64_t){expr});"
            )
            .unwrap();
        }
        ResolvedType::Uint64 => {
            writeln!(out, "{indent}cursor = wl_codec_putv(cursor, {expr});").unwrap();
        }
        ResolvedType::Int8
        | ResolvedType::Int16
        | ResolvedType::Int32
        | ResolvedType::Enum { .. } => {
            writeln!(
                out,
                "{indent}cursor = wl_codec_putv(cursor, (uint64_t)wl_codec_zz32({expr}));"
            )
            .unwrap();
        }
        ResolvedType::Int64 => {
            writeln!(
                out,
                "{indent}cursor = wl_codec_putv(cursor, wl_codec_zz64({expr}));"
            )
            .unwrap();
        }
        ResolvedType::Fixed32 if positional_fixed32_varint => {
            writeln!(
                out,
                "{indent}cursor = wl_codec_putv(cursor, (uint64_t){expr});"
            )
            .unwrap();
        }
        ResolvedType::Fixed32 | ResolvedType::Float32 => {
            writeln!(
                out,
                "{indent}{{\n{indent}  uint32_t bits = 0U;\n{indent}  memcpy(&bits, &{expr}, 4U);\n{indent}  wl_codec_put_le32(cursor, bits);\n{indent}  cursor += 4U;\n{indent}}}"
            )
            .unwrap();
        }
        ResolvedType::Fixed64 | ResolvedType::Float64 => {
            writeln!(
                out,
                "{indent}{{\n{indent}  uint64_t bits = 0U;\n{indent}  memcpy(&bits, &{expr}, 8U);\n{indent}  wl_codec_put_le64(cursor, bits);\n{indent}  cursor += 8U;\n{indent}}}"
            )
            .unwrap();
        }
        ResolvedType::Bytes | ResolvedType::String | ResolvedType::Message { .. } => unreachable!(),
    }
}

pub(super) fn emit_scalar_read(
    out: &mut String,
    field: &FieldSymbol,
    dst: &str,
    indent: &str,
    positional_fixed32_varint: bool,
) {
    match field.ty {
        ResolvedType::Bool => {
            let err = if positional_fixed32_varint {
                "WL_CODEC_ERR_MALFORMED"
            } else {
                "WL_CODEC_ERR_INVALID_VALUE"
            };
            writeln!(
                out,
                "{indent}uint64_t w = 0U;\n{indent}wl_codec_status_t s = wl_codec_getv(&cursor, end, &w);\n{indent}if (s != WL_CODEC_OK) return s;\n{indent}if (w > 1U) return {err};\n{indent}{dst} = (w != 0U);"
            )
            .unwrap();
        }
        ResolvedType::Uint8 | ResolvedType::Uint16 | ResolvedType::Uint32 => {
            let limit = match field.ty {
                ResolvedType::Uint8 => "UINT8_MAX",
                ResolvedType::Uint16 => "UINT16_MAX",
                _ => "UINT32_MAX",
            };
            let ty = c_type(&field.ty);
            writeln!(
                out,
                "{indent}uint64_t w = 0U;\n{indent}wl_codec_status_t s = wl_codec_getv(&cursor, end, &w);\n{indent}if (s != WL_CODEC_OK) return s;\n{indent}if (w > {limit}) return WL_CODEC_ERR_OVERFLOW;\n{indent}{dst} = ({ty})w;"
            )
            .unwrap();
        }
        ResolvedType::Fixed32 if positional_fixed32_varint => {
            writeln!(
                out,
                "{indent}uint64_t w = 0U;\n{indent}wl_codec_status_t s = wl_codec_getv(&cursor, end, &w);\n{indent}if (s != WL_CODEC_OK) return s;\n{indent}if (w > UINT32_MAX) return WL_CODEC_ERR_OVERFLOW;\n{indent}{dst} = (uint32_t)w;"
            )
            .unwrap();
        }
        ResolvedType::Uint64 => {
            writeln!(
                out,
                "{indent}uint64_t w = 0U;\n{indent}wl_codec_status_t s = wl_codec_getv(&cursor, end, &w);\n{indent}if (s != WL_CODEC_OK) return s;\n{indent}{dst} = w;"
            )
            .unwrap();
        }
        ResolvedType::Int8
        | ResolvedType::Int16
        | ResolvedType::Int32
        | ResolvedType::Enum { .. } => {
            let narrow = match field.ty {
                ResolvedType::Int8 => {
                    "if (sv < INT8_MIN || sv > INT8_MAX) return WL_CODEC_ERR_OVERFLOW;\n"
                }
                ResolvedType::Int16 => {
                    "if (sv < INT16_MIN || sv > INT16_MAX) return WL_CODEC_ERR_OVERFLOW;\n"
                }
                _ => "",
            };
            let ty = c_type(&field.ty);
            writeln!(
                out,
                "{indent}uint64_t w = 0U;\n{indent}wl_codec_status_t s = wl_codec_getv(&cursor, end, &w);\n{indent}if (s != WL_CODEC_OK) return s;\n{indent}if (w > UINT32_MAX) return WL_CODEC_ERR_OVERFLOW;\n{indent}const int32_t sv = wl_codec_unzz32((uint32_t)w);\n{indent}{narrow}{dst} = ({ty})sv;"
            )
            .unwrap();
        }
        ResolvedType::Int64 => {
            writeln!(
                out,
                "{indent}uint64_t w = 0U;\n{indent}wl_codec_status_t s = wl_codec_getv(&cursor, end, &w);\n{indent}if (s != WL_CODEC_OK) return s;\n{indent}{dst} = wl_codec_unzz64(w);"
            )
            .unwrap();
        }
        ResolvedType::Fixed32 | ResolvedType::Float32 => {
            writeln!(
                out,
                "{indent}if ((size_t)(end - cursor) < 4U) return WL_CODEC_ERR_MALFORMED;\n{indent}const uint32_t bits = wl_codec_get_le32(cursor);\n{indent}cursor += 4U;\n{indent}memcpy(&{dst}, &bits, 4U);"
            )
            .unwrap();
        }
        ResolvedType::Fixed64 | ResolvedType::Float64 => {
            writeln!(
                out,
                "{indent}if ((size_t)(end - cursor) < 8U) return WL_CODEC_ERR_MALFORMED;\n{indent}const uint64_t bits = wl_codec_get_le64(cursor);\n{indent}cursor += 8U;\n{indent}memcpy(&{dst}, &bits, 8U);"
            )
            .unwrap();
        }
        ResolvedType::Bytes | ResolvedType::String | ResolvedType::Message { .. } => unreachable!(),
    }
}
