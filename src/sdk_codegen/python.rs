// SPDX-License-Identifier: Apache-2.0
use super::{
    plan::{Plan, count, identifier, max_count, optional, python_string, scalar_cpp, type_name},
    view::SdkView,
};
use crate::semantic::{FieldDefault, FieldSymbol, ResolvedType};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize)]
struct ConnectParam {
    name: &'static str,
    cpp: &'static str,
    python: &'static str,
}

impl ConnectParam {
    const fn string(name: &'static str) -> Self {
        Self {
            name,
            cpp: "const std::string&",
            python: "str",
        }
    }
    const fn integer(name: &'static str, cpp: &'static str) -> Self {
        Self {
            name,
            cpp,
            python: "int",
        }
    }
}

pub(super) fn emit(plan: &Plan<'_>, view: &SdkView<'_>, files: &mut BTreeMap<String, String>) {
    let (params, args): (&[ConnectParam], &str) = match plan.options.transport {
        super::SdkTransport::Udp => (
            &[
                ConnectParam::string("peer_address"),
                ConnectParam::integer("peer_port", "std::uint16_t"),
                ConnectParam::string("bind_address"),
                ConnectParam::integer("bind_port", "std::uint16_t"),
            ],
            "*transport.peer, *transport.bind",
        ),
        super::SdkTransport::Serial => (
            &[
                ConnectParam::string("port"),
                ConnectParam::integer("baud_rate", "std::uint32_t"),
            ],
            "transport.port, transport.baud_rate",
        ),
        super::SdkTransport::UsbCtrl => (
            &[
                ConnectParam::integer("vid", "std::uint16_t"),
                ConnectParam::integer("pid", "std::uint16_t"),
                ConnectParam::string("serial_number"),
                ConnectParam::integer("interface_number", "int"),
                ConnectParam::integer("transfer_timeout_ms", "std::uint32_t"),
                ConnectParam::integer("idle_poll_ms", "std::uint32_t"),
            ],
            "transport.vid, transport.pid, transport.serial_number, transport.interface_number, transport.transfer_timeout_ms, transport.idle_poll_ms",
        ),
        super::SdkTransport::UsbBulk => (
            &[
                ConnectParam::integer("vid", "std::uint16_t"),
                ConnectParam::integer("pid", "std::uint16_t"),
                ConnectParam::string("serial_number"),
                ConnectParam::integer("interface_number", "std::uint8_t"),
                ConnectParam::integer("endpoint_in", "std::uint8_t"),
                ConnectParam::integer("endpoint_out", "std::uint8_t"),
            ],
            "transport.vid, transport.pid, transport.serial_number, transport.interface_number, transport.endpoint_in, transport.endpoint_out",
        ),
    };
    #[derive(Serialize)]
    struct PythonView<'a> {
        #[serde(flatten)]
        sdk: &'a SdkView<'a>,
        args: &'static str,
        params: &'a [ConnectParam],
    }
    let context = PythonView {
        sdk: view,
        args,
        params,
    };
    let package = &plan.package;
    for (path, template) in [
        (format!("python/{package}/_runtime.py"), "runtime.py.in"),
        (format!("python/{package}/__init__.py"), "__init__.py.in"),
        (format!("python/{package}/_native.pyi"), "native.pyi.in"),
        ("src/python.cpp".into(), "python.cpp.in"),
    ] {
        files.insert(path, crate::template::render(template, &context));
    }
    files.insert(format!("python/{package}/py.typed"), String::new());
}

#[derive(Serialize)]
pub(super) struct PythonField {
    ty: String,
    scalar: String,
    constructor_default: &'static str,
    default: Option<String>,
    validate: String,
    to_native: String,
    from_native: String,
    native_read: String,
    native_write: String,
}
impl PythonField {
    pub(super) fn new(f: &FieldSymbol, index: usize) -> Self {
        let name = identifier(&f.name);
        let member = format!("self.{name}");
        Self {
            ty: field_python(f),
            scalar: scalar_python(&f.ty),
            constructor_default: constructor_default(f),
            default: f.default.as_ref().map(|_| default_python(f)),
            validate: validate(f, &member),
            to_native: py_to_native(f, &member),
            from_native: py_from_native(f, &format!("value[{index}]")),
            native_read: native_read(f, &format!("input[{index}]")),
            native_write: native_write(f, &format!("input.{name}")),
        }
    }
}

fn scalar_python(ty: &ResolvedType) -> String {
    match ty {
        ResolvedType::Bool => "bool".into(),
        ResolvedType::Bytes => "bytes".into(),
        ResolvedType::String => "str".into(),
        ResolvedType::Float32 | ResolvedType::Float64 => "float".into(),
        ResolvedType::Message { name, .. } | ResolvedType::Enum { name, .. } => type_name(name),
        _ => "int".into(),
    }
}

fn constructor_default(field: &FieldSymbol) -> &'static str {
    if optional(field) {
        " = None"
    } else if max_count(field).is_some() {
        " = ()"
    } else {
        ""
    }
}

fn field_python(field: &FieldSymbol) -> String {
    let mut ty = scalar_python(&field.ty);
    if count(field).is_some() || max_count(field).is_some() {
        ty = format!("tuple[{ty}, ...]");
    }
    if optional(field) {
        ty.push_str(" | None");
    }
    ty
}

fn validate(field: &FieldSymbol, value: &str) -> String {
    let name = python_string(&identifier(&field.name));
    if let Some((validator, n)) = count(field)
        .map(|n| ("array", n))
        .or_else(|| max_count(field).map(|n| ("bounded_array", n)))
    {
        return format!(
            "tuple({} for element in _runtime.{validator}({value}, {name}, {n}))",
            validate_scalar(field, "element", &name)
        );
    }
    validate_scalar(field, value, &name)
}

fn validate_scalar(field: &FieldSymbol, value: &str, name: &str) -> String {
    let (minimum, maximum) = match &field.ty {
        ResolvedType::Bool => return format!("_runtime.boolean({value}, {name})"),
        ResolvedType::String => {
            return format!(
                "_runtime.string({value}, {name}, {})",
                field.max_length.unwrap()
            );
        }
        ResolvedType::Bytes => {
            return format!(
                "_runtime.blob({value}, {name}, {})",
                field.max_length.unwrap()
            );
        }
        ResolvedType::Message { name: ty, .. } => {
            return format!("_runtime.message({value}, {name}, {})", type_name(ty));
        }
        ResolvedType::Enum { name: ty, .. } => {
            return format!(
                "{}(_runtime.integer({value}, {name}, -(2**31), 2**31 - 1))",
                type_name(ty)
            );
        }
        ResolvedType::Float32 => return format!("_runtime.real({value}, {name}, 32)"),
        ResolvedType::Float64 => return format!("_runtime.real({value}, {name}, 64)"),
        ResolvedType::Int8 => ("-128", "127"),
        ResolvedType::Uint8 => ("0", "255"),
        ResolvedType::Int16 => ("-32768", "32767"),
        ResolvedType::Uint16 => ("0", "65535"),
        ResolvedType::Int32 => ("-(2**31)", "2**31 - 1"),
        ResolvedType::Uint32 | ResolvedType::Fixed32 => ("0", "2**32 - 1"),
        ResolvedType::Int64 => ("-(2**63)", "2**63 - 1"),
        ResolvedType::Uint64 | ResolvedType::Fixed64 => ("0", "2**64 - 1"),
    };
    format!("_runtime.integer({value}, {name}, {minimum}, {maximum})")
}

fn default_python(field: &FieldSymbol) -> String {
    match field.default.as_ref().unwrap() {
        FieldDefault::String(v) => python_string(v),
        FieldDefault::Bool(v) => if *v { "True" } else { "False" }.into(),
        FieldDefault::Enum(v) => format!("{}({v})", scalar_python(&field.ty)),
        FieldDefault::Int8(v) => v.to_string(),
        FieldDefault::Uint8(v) => v.to_string(),
        FieldDefault::Int16(v) => v.to_string(),
        FieldDefault::Uint16(v) => v.to_string(),
        FieldDefault::Int32(v) => v.to_string(),
        FieldDefault::Uint32(v) | FieldDefault::Fixed32(v) => v.to_string(),
        FieldDefault::Int64(v) => v.to_string(),
        FieldDefault::Uint64(v) | FieldDefault::Fixed64(v) => v.to_string(),
    }
}

fn py_to_native(field: &FieldSymbol, expr: &str) -> String {
    match field.ty {
        ResolvedType::Message { .. } if max_count(field).is_some() => {
            format!("tuple(item._to_native() for item in {expr})")
        }
        ResolvedType::Message { .. } if optional(field) => {
            format!("None if {expr} is None else {expr}._to_native()")
        }
        ResolvedType::Message { .. } => format!("{expr}._to_native()"),
        _ => expr.to_owned(),
    }
}

fn py_from_native(field: &FieldSymbol, expr: &str) -> String {
    match &field.ty {
        ResolvedType::Message { name, .. } if max_count(field).is_some() => format!(
            "tuple({}._from_native(item) for item in {expr})",
            type_name(name)
        ),
        ResolvedType::Message { name, .. } if optional(field) => format!(
            "None if {expr} is None else {}._from_native({expr})",
            type_name(name)
        ),
        ResolvedType::Message { name, .. } => format!("{}._from_native({expr})", type_name(name)),
        _ => expr.to_owned(),
    }
}

fn native_read(field: &FieldSymbol, expr: &str) -> String {
    if let Some(n) = count(field) {
        return format!(
            "nb::cast<std::array<{}, {n}>>({expr})",
            scalar_cpp(&field.ty)
        );
    }
    if let Some(n) = max_count(field) {
        let scalar = scalar_cpp(&field.ty);
        let read = native_read_element(&field.ty, "item");
        return format!(
            "read_array<{scalar}>({expr}, {n}U, [](nb::handle item) {{ return {read}; }})"
        );
    }
    native_read_element(&field.ty, expr)
}

fn native_read_element(ty: &ResolvedType, expr: &str) -> String {
    match ty {
        ResolvedType::Message { name, .. } => format!("read_{}({expr})", type_name(name)),
        ResolvedType::Enum { .. } => format!(
            "static_cast<{}>(nb::cast<std::int32_t>({expr}))",
            scalar_cpp(ty)
        ),
        ResolvedType::Bytes => format!(
            "[&] {{ const auto bytes = nb::cast<nb::bytes>({expr}); const auto* data = reinterpret_cast<const std::uint8_t*>(bytes.c_str()); return std::vector<std::uint8_t>(data, data + bytes.size()); }}()"
        ),
        _ => format!("nb::cast<{}>({expr})", scalar_cpp(ty)),
    }
}

fn native_write(field: &FieldSymbol, expr: &str) -> String {
    let value = if optional(field) {
        format!("(*{expr})")
    } else {
        expr.to_owned()
    };
    let result = if max_count(field).is_some() {
        let write = native_write_element(&field.ty, "item");
        format!("write_array({value}, [](const auto& item) {{ return {write}; }})")
    } else if count(field).is_some() {
        format!("nb::cast({value})")
    } else {
        native_write_element(&field.ty, &value)
    };
    if optional(field) {
        format!("({expr}.has_value() ? {result} : nb::none())")
    } else {
        result
    }
}

fn native_write_element(ty: &ResolvedType, value: &str) -> String {
    match ty {
        ResolvedType::Message { name, .. } => {
            format!("nb::object(write_{}({value}))", type_name(name))
        }
        ResolvedType::Enum { .. } => format!("nb::cast(static_cast<std::int32_t>({value}))"),
        ResolvedType::Bytes => format!(
            "nb::object(nb::bytes(reinterpret_cast<const char*>({value}.data()), {value}.size()))"
        ),
        _ => format!("nb::cast({value})"),
    }
}
