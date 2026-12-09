// SPDX-License-Identifier: Apache-2.0
use super::{
    plan::{Plan, scalar_cpp},
    view::SdkView,
};
use crate::semantic::{FieldDefault, FieldSymbol};
use std::collections::BTreeMap;

pub(super) fn emit(plan: &Plan<'_>, view: &SdkView<'_>, files: &mut BTreeMap<String, String>) {
    let name = &plan.options.name;
    for (path, template) in [
        (format!("include/{name}/client.hpp"), "client.hpp.in"),
        (format!("include/{name}/types.hpp"), "types.hpp.in"),
        ("src/native.hpp".into(), "native.hpp.in"),
        ("src/values.hpp".into(), "values.hpp.in"),
        ("src/client.cpp".into(), "client.cpp.in"),
        ("src/endpoint.c".into(), "endpoint.c.in"),
        ("src/endpoint.h".into(), "endpoint.h.in"),
    ] {
        files.insert(path, crate::template::render(template, view));
    }
    if !plan.node.recv_routes.is_empty() {
        files.insert(
            "src/recv_queue.hpp".into(),
            crate::template::render("recv_queue.hpp.in", view),
        );
    }
}

pub(super) fn default_cpp(field: &FieldSymbol) -> String {
    let (_, signed, unsigned, literal, _) = crate::codegen::field_descriptor_data(field);
    match field.default.as_ref().unwrap() {
        FieldDefault::String(s) => format!("std::string({literal}, {})", s.len()),
        FieldDefault::Bool(b) => b.to_string(),
        FieldDefault::Enum(n) => format!("static_cast<{}>({n})", scalar_cpp(&field.ty)),
        FieldDefault::Int64(i64::MIN) => "(-INT64_C(9223372036854775807) - 1)".into(),
        FieldDefault::Int64(_) => format!("INT64_C({signed})"),
        FieldDefault::Int8(_) | FieldDefault::Int16(_) | FieldDefault::Int32(_) => {
            signed.to_string()
        }
        _ => format!("UINT64_C({unsigned})"),
    }
}
