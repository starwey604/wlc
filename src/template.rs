// SPDX-License-Identifier: Apache-2.0
//! Compiler-owned source templates. Schema values are data, never template source.
use minijinja::{AutoEscape, Environment, UndefinedBehavior};
use serde::Serialize;
use std::sync::LazyLock;

fn environment() -> Environment<'static> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.set_auto_escape_callback(|_| AutoEscape::None);
    env.set_trim_blocks(true);
    env.set_lstrip_blocks(true);
    env.set_keep_trailing_newline(true);
    env
}

static TEMPLATES: LazyLock<Environment<'static>> = LazyLock::new(|| {
    let mut env = environment();
    macro_rules! register {
        ($dir:literal; $($file:literal),+ $(,)?) => {$(
            env.add_template($file, include_str!(concat!($dir, $file)))
                .unwrap_or_else(|err| panic!("{err:#}"));
        )+};
    }
    register!("codegen/"; "header.h.in");
    register!(""; "packed_codec.c.in");
    register!("node_codegen/"; "node.h.in", "node.c.in", "calls.c.in", "route.c.in");
    register!("sdk_codegen/templates/";
        "CMakeLists.txt.in", "Config.cmake.in", "README.md.in", "pyproject.toml.in",
        "recv_queue.hpp.in", "native.hpp.in", "types.hpp.in", "values.hpp.in",
        "client.hpp.in", "client.cpp.in", "endpoint.h.in", "endpoint.c.in",
        "__init__.py.in", "client.py.in", "async_client.py.in", "rpc.py.in", "stream.py.in",
        "runtime.py.in", "udp.py.in", "serial.py.in", "usb_bulk.py.in", "usb_ctrl.py.in",
        "native.pyi.in", "python.cpp.in", "error.cpp.in");
    env
});

pub(crate) fn render(name: &str, context: &impl Serialize) -> String {
    TEMPLATES
        .get_template(name)
        .and_then(|t| t.render(context))
        .unwrap_or_else(|err| panic!("generating {name}: {err:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Serialize)]
    struct Context<'a> {
        value: &'a str,
    }

    #[test]
    fn missing_variables_fail_in_output_and_conditions() {
        let env = environment();
        for source in ["{{ typo }}", "{% if typo %}yes{% endif %}"] {
            let err = env.render_str(source, Context { value: "" }).unwrap_err();
            assert_eq!(err.kind(), minijinja::ErrorKind::UndefinedError);
        }
    }

    #[test]
    fn inserted_values_are_literal_source_text() {
        let value = "{{ missing }} {% if x %} <T&> @NAME@";
        assert_eq!(
            environment()
                .render_str("{{ value }}", Context { value })
                .unwrap(),
            value
        );
    }
}
