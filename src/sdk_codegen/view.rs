// SPDX-License-Identifier: Apache-2.0
//! Bindings share schema order and names; language-specific expressions are
//! computed once per field, before any template sees them.
use serde::Serialize;

use super::{cpp, plan::*, python};
use crate::{
    codegen::{c_identifier, type_name as c_type_name, upper_snake},
    node::MessageRoute,
    semantic::{FieldSymbol, ResolvedType},
};

#[derive(Serialize)]
pub(super) struct SdkView<'a> {
    name: &'a str,
    transport: &'static str,
    class: &'static str,
    connector: &'static str,
    version_literal: String,
    binding_api: u32,
    contract: u16,
    has_bounded_arrays: bool,
    messages: Vec<Message>,
    enums: Vec<Enumeration>,
    calls: Vec<Call>,
    sends: Vec<Route>,
    recvs: Vec<Route>,
}

#[derive(Serialize)]
struct Enumeration {
    name: String,
    variants: Vec<Variant>,
}
#[derive(Serialize)]
struct Variant {
    name: String,
    c: String,
    number: i32,
}
#[derive(Serialize)]
struct Message {
    ty: String,
    c: String,
    is_response: bool,
    fields: Vec<Field>,
}
#[derive(Serialize)]
struct Field {
    name: String,
    c: String,
    kind: &'static str,
    optional: bool,
    count: Option<u16>,
    max_count: Option<u16>,
    max_length: Option<u16>,
    cpp: String,
    scalar_cpp: String,
    cpp_default: Option<String>,
    python: python::PythonField,
}
#[derive(Serialize)]
struct Call {
    name: String,
    c: String,
    request: String,
    c_request: String,
    request_index: usize,
    response: String,
    c_response: String,
}
#[derive(Serialize)]
struct Route {
    name: String,
    c: String,
    ty: String,
    message_index: usize,
}

impl Field {
    fn new(f: &FieldSymbol, i: usize) -> Self {
        let kind = match f.ty {
            ResolvedType::String => "string",
            ResolvedType::Bytes => "bytes",
            ResolvedType::Enum { .. } => "enum",
            ResolvedType::Message { .. } => "message",
            ResolvedType::Float32 | ResolvedType::Float64 => "float",
            ResolvedType::Bool => "bool",
            _ => "integer",
        };
        Self {
            name: identifier(&f.name),
            c: c_identifier(&f.name),
            kind,
            optional: optional(f),
            count: count(f),
            max_count: max_count(f),
            max_length: f.max_length,
            cpp: field_cpp(f),
            scalar_cpp: scalar_cpp(&f.ty),
            cpp_default: f.default.as_ref().map(|_| cpp::default_cpp(f)),
            python: python::PythonField::new(f, i),
        }
    }
}

impl<'a> SdkView<'a> {
    pub(super) fn new(plan: &'a Plan<'_>) -> Self {
        let message_index = |id| {
            plan.messages
                .iter()
                .position(|m| m.id == id)
                .expect("validated route message")
        };
        let route = |r: &MessageRoute| Route {
            name: identifier(&r.message_name),
            c: c_type_name(&r.message_name),
            ty: type_name(&r.message_name),
            message_index: message_index(r.message_id),
        };
        Self {
            name: &plan.options.name,
            transport: plan.options.transport.name(),
            class: plan.options.transport.class(),
            connector: match plan.options.transport {
                super::SdkTransport::Udp => "wirelink::Session::connect",
                super::SdkTransport::Serial => "wirelink::connect_serial",
                super::SdkTransport::UsbBulk => "wirelink::connect_usb_bulk",
            },
            version_literal: python_string(&plan.options.package_version),
            binding_api: super::BINDING_API_VERSION,
            contract: crate::CODEGEN_CONTRACT,
            has_bounded_arrays: plan
                .messages
                .iter()
                .any(|m| m.fields.iter().any(|f| max_count(f).is_some())),
            enums: plan
                .enums
                .iter()
                .map(|e| Enumeration {
                    name: type_name(&e.name),
                    variants: e
                        .values
                        .iter()
                        .map(|v| Variant {
                            name: enum_name(&v.name),
                            c: upper_snake(&v.name),
                            number: v.number,
                        })
                        .collect(),
                })
                .collect(),
            messages: plan
                .messages
                .iter()
                .map(|m| Message {
                    ty: type_name(&m.name),
                    c: c_type_name(&m.name),
                    is_response: plan.node.calls.iter().any(|r| r.response_id == m.id),
                    fields: m
                        .fields
                        .iter()
                        .enumerate()
                        .map(|(i, f)| Field::new(f, i))
                        .collect(),
                })
                .collect(),
            calls: plan
                .node
                .calls
                .iter()
                .map(|r| Call {
                    name: identifier(&r.name),
                    c: c_identifier(&r.name),
                    request: type_name(&r.request_name),
                    c_request: c_type_name(&r.request_name),
                    request_index: message_index(r.request_id),
                    response: type_name(&r.response_name),
                    c_response: c_type_name(&r.response_name),
                })
                .collect(),
            sends: plan.node.send_routes.iter().map(route).collect(),
            recvs: plan.node.recv_routes.iter().map(route).collect(),
        }
    }
}
