// SPDX-License-Identifier: Apache-2.0
use super::{MessageDirections, Symbols, c_identifier, plan::MessagePlan, type_name};

pub(super) fn source(
    plan: &MessagePlan<'_>,
    symbols: &Symbols,
    directions: MessageDirections,
) -> Option<String> {
    let recipe = plan.packed.as_ref()?;
    let message = plan.message;
    let field = &message.fields[0];
    let ident = c_identifier(&field.name);
    let prefix = recipe
        .prefix
        .iter()
        .map(|byte| format!("0x{byte:02x}U"))
        .collect::<Vec<_>>()
        .join(", ");
    let name = symbols.message_name(message);
    let ty = type_name(&message.name);
    Some(crate::template::render(
        "packed_codec.c.in",
        &Packed {
            encode: directions.encode,
            decode: directions.decode,
            required: recipe.required,
            storage: symbols.storage,
            name: &name,
            ty: &ty,
            field: &ident,
            prefix_init: &prefix,
            prefix_bytes: recipe.prefix.len(),
            count: recipe.count,
            wire_bytes: recipe.total,
            elem_bytes: recipe.width,
            bits: recipe.width * 8,
        },
    ))
}

#[derive(serde::Serialize)]
struct Packed<'a> {
    encode: bool,
    decode: bool,
    required: bool,
    storage: &'a str,
    name: &'a str,
    ty: &'a str,
    field: &'a str,
    prefix_init: &'a str,
    prefix_bytes: usize,
    count: u16,
    wire_bytes: u64,
    elem_bytes: u8,
    bits: u8,
}
