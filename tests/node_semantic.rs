// SPDX-License-Identifier: Apache-2.0
use std::fs;
use wlc::node::{Framing, Handlers, SessionRole};
use wlc::{analyze_nodes, analyze_schema, generate_node_c, parse_schema};
const MESSAGES: &str = "message Req @id(1) { uint32 value @id(1); } message Resp @id(2) { uint32 value @id(1); } message Tick @id(3) { uint32 value @id(1); }";
fn nodes(tail: &str) -> Result<Vec<wlc::Node>, String> {
    let ast = parse_schema(&format!("{MESSAGES} {tail}")).map_err(|e| e.to_string())?;
    let model = analyze_schema(&ast).map_err(|e| e.to_string())?;
    analyze_nodes(&ast, &model).map_err(|e| e.to_string())
}
#[test]
fn defaults_and_explicit_configuration_have_the_same_model() {
    let a = nodes("rpc Add(Req)->Resp; node sensor { send Tick; recv Tick; call Add; serve Add; }")
        .unwrap();
    let b=nodes("node sensor { serve Add(Req)->Resp; call Add; recv Tick @codec(schema_v1); send Tick; rx_slots=2; rx_unit_align=1; tx_msg_slots=1; tx_reply_slots=3; msg_policy=block; tx_priority=fifo; max_payload=2048; max_route_id=65535; timeout_ms=500; framing=native; codec=schema_v1; handlers=static; }").unwrap();
    assert_eq!(a, b);
    assert_eq!((a[0].lease_ms, a[0].session_role), (0, None));
    assert_eq!(a[0].framing, Framing::Native);
    assert_eq!(a[0].handlers, Handlers::Static);
    assert_eq!(wlc::node_identity(&a[0]), wlc::node_identity(&b[0]));
    let mut changed = a[0].clone();
    for slots in [4, 8] {
        let configured = nodes(&format!("node n {{ rx_slots={slots}; }}")).unwrap();
        assert_eq!(configured[0].rx_slots, slots);
    }
    for align in [32, 64, 512] {
        let configured = nodes(&format!("node n {{ rx_unit_align={align}; }}")).unwrap();
        assert_eq!(configured[0].rx_unit_align, align);
        changed.rx_unit_align = align;
        assert_ne!(wlc::node_identity(&a[0]), wlc::node_identity(&changed));
    }
    changed = a[0].clone();
    changed.rx_slots = 4;
    assert_ne!(wlc::node_identity(&a[0]), wlc::node_identity(&changed));
    changed = a[0].clone();
    changed.timeout_ms = 501;
    assert_ne!(wlc::node_identity(&a[0]), wlc::node_identity(&changed));
}
#[test]
fn invalid_nodes_fail_before_generation() {
    assert!(
        nodes("node n { rx_unit_align=128; }")
            .unwrap_err()
            .contains("rx_unit_align must be 1, 32, 64, or 512")
    );
    for tail in [
        "node n { framing=magic; }",
        "node n { tx_msg_slots=3; }",
        "node n { tx_reply_slots=2; }",
        "node n { msg_policy=drop; }",
        "node n { tx_priority=newest; }",
        "node n { max_payload=0; }",
        "node n { max_payload=2049; }",
        "node n { max_route_id=0; }",
        "node n { max_route_id=65536; }",
        "node n { codec=magic; }",
        "node n { io=magic; }",
        "node n { handlers=magic; }",
        "node n { rx_slots=0; }",
        "node n { rx_slots=3; }",
        "node n { rx_slots=16; }",
        "node n { timeout_ms=0; }",
        "node n { timeout_ms=2147483648; }",
        "node n { timeout_ms=1; timeout_ms=1; }",
        "node n { send Missing; }",
        "node n { call Missing; }",
        "node n { recv Tick; recv Tick; }",
        "node n { send Tick; send Tick; }",
        "node n { call Add(Req)->Resp; recv Req; }",
        "node n { serve Add(Req)->Req; }",
        "rpc Add(Req)->Resp; rpc Add(Req)->Resp; node n {}",
        "rpc Add(Req)->Resp; node n { call Add(Req)->Tick; }",
        "node n { call Add(Req)->Resp; call Other(Req)->Tick; }",
        "node n { recv Tick = switch; }",
        "node n { recv Tick = wl_invalid; }",
        "node n { handlers=dynamic; recv Tick = custom; }",
        "node n { send Tick = custom; }",
        "node n { call Add(Req)->Resp @codec(schema_v1); }",
        "node n { send Tick @delivery(reliable); }",
        "node n { delivery = reliable; }",
        "node n {} node n {}",
        "node ReadValue {} node read_value {}",
        "node n { call Add(Req) > Resp; }",
        "profile version 2;",
    ] {
        assert!(nodes(tail).is_err(), "accepted {tail}");
    }
}
#[test]
fn session_role_and_static_hooks_follow_the_rpc_direction() {
    let client = nodes("node n { lease_ms=1; call F(Req)->Resp; }")
        .unwrap()
        .remove(0);
    assert_eq!(client.session_role, Some(SessionRole::Client));
    assert_eq!(client.on_session_close, None);
    let server = nodes("node n { lease_ms=2147483647; serve F(Req)->Resp; }")
        .unwrap()
        .remove(0);
    assert_eq!(server.lease_ms, i32::MAX as u32);
    assert_eq!(server.session_role, Some(SessionRole::Server));
    assert_eq!(
        server.on_session_close.as_deref(),
        Some("n_on_session_close")
    );

    let explicit = nodes("node n { lease_ms=1; session_role=client; call F(Req)->Resp; }").unwrap();
    assert_eq!(client, explicit[0]);
    let mixed =
        nodes("node n { lease_ms=1; session_role=server; call F(Req)->Resp; serve F; }").unwrap();
    assert_eq!(mixed[0].session_role, Some(SessionRole::Server));
    for setting in [
        "lease_ms=2",
        "lease_ms=1; session_role=server",
        "lease_ms=1; on_session_open=opened",
        "lease_ms=1; on_session_close=closed",
    ] {
        let other = nodes(&format!("node n {{ {setting}; call F(Req)->Resp; }}")).unwrap();
        assert_ne!(wlc::node_identity(&client), wlc::node_identity(&other[0]));
    }
}

#[test]
fn session_settings_require_an_unambiguous_role_and_valid_hooks() {
    for routes in ["send Tick;", "recv Tick;", "call F(Req)->Resp; serve F;"] {
        assert!(
            nodes(&format!("node n {{ lease_ms=1; {routes} }}"))
                .unwrap_err()
                .contains("lease_ms requires session_role = client or server")
        );
    }
    for setting in [
        "on_session_open=opened",
        "on_session_close=closed",
        "session_role=client",
    ] {
        assert!(
            nodes(&format!("node n {{ {setting}; }}"))
                .unwrap_err()
                .contains("session_role and session handlers require lease_ms")
        );
    }
    for setting in [
        "lease_ms=0",
        "lease_ms=2147483648",
        "lease_ms=4294967296",
        "lease_ms=text",
        "lease_ms=1; session_role=either",
    ] {
        assert!(nodes(&format!("node n {{ {setting}; serve F(Req)->Resp; }}")).is_err());
    }
    for symbol in ["switch", "_invalid", "wl_reserved"] {
        assert!(
            nodes(&format!(
                "node n {{ lease_ms=1; serve F(Req)->Resp; on_session_open={symbol}; }}"
            ))
            .unwrap_err()
            .contains("invalid or reserved C handler")
        );
    }
    assert!(
        nodes(
            "node n { lease_ms=1; on_session_close=closed; handlers=dynamic; serve F(Req)->Resp; }"
        )
        .unwrap_err()
        .contains("dynamic session handlers are supplied in n_handlers_t")
    );
}

#[test]
fn message_only_session_nodes_can_send_and_receive_control_frames() {
    for (route, role, hooks) in [
        (
            "send",
            "server",
            "on_session_open=user; on_session_close=reason;",
        ),
        ("recv", "client", "handlers=dynamic;"),
    ] {
        let ast = parse_schema(&format!(
            "message M @id(1){{}} node n {{ {route} M; session_role={role}; lease_ms=25; {hooks} }}"
        ))
        .unwrap();
        let schema = analyze_schema(&ast).unwrap();
        let nodes = analyze_nodes(&ast, &schema).unwrap();
        let files = generate_node_c(&schema, &nodes, "test").unwrap().files;
        let (h, c) = (&files["test.h"], &files["test.c"]);
        for name in ["RX_FRAME_MAX", "TX_FRAME_MAX"] {
            assert!(h.contains(&format!("#define N_{name} 12U")));
        }
        assert!(h.contains("wl_endpoint_session_t session;") && c.contains(".has_tx = 1"));
        let manifest: serde_json::Value =
            serde_json::from_str(&files["test_manifest.json"]).unwrap();
        assert_eq!(manifest["nodes"][0]["lease_ms"], 25);
        assert_eq!(manifest["nodes"][0]["session_role"], role);
        if role == "server" {
            assert!(h.contains("void user(n_node_t *self, uint32_t peer_session);"));
            assert!(h.contains("void reason(n_node_t *self, uint32_t peer_session, wl_session_close_reason_t reason);"));
            assert!(c.contains("user((n_node_t *)wl_user, wl_peer)"));
            assert!(c.contains("reason((n_node_t *)wl_user, wl_peer, wl_reason)"));
        } else {
            assert!(h.contains("wl_session_open_fn on_session_open;"));
            assert!(h.contains("wl_session_close_fn on_session_close;"));
            assert!(
                c.contains(".on_close = self->handlers.on_session_close, .session_user = user")
            );
        }
    }
}

#[test]
fn bounds_include_rpc_metadata_and_received_nested_repeated() {
    for (size, valid) in [(2037, true), (2038, false)] {
        // bytes length prefix = 2, key = 1, RPC metadata = 8.
        let source = format!(
            "message Req @id(1) {{bytes<{size}> data @id(1);}} message Resp @id(2) {{}} node n {{call F(Req)->Resp;}}"
        );
        let ast = parse_schema(&source).unwrap();
        let model = analyze_schema(&ast).unwrap();
        assert_eq!(analyze_nodes(&ast, &model).is_ok(), valid);
    }
    for source in [
        "message A @id(1){string value @id(1);} node n {send A;}",
        "message A @id(1){repeated uint32 value @id(1);} message B @id(2){A child @id(1);} node n {recv B;}",
    ] {
        let ast = parse_schema(source).unwrap();
        let model = analyze_schema(&ast).unwrap();
        assert!(analyze_nodes(&ast, &model).is_err());
    }
}
#[test]
fn default_required_and_optional_packed_are_distinct() {
    let ast=parse_schema("message A @id(1){uint32 value @id(1); packed float32 values[2] @id(2); optional packed float32 maybe[2] @id(3);}").unwrap();
    assert_eq!(ast.version.value, 1);
    let wlc::ast::Declaration::Message(m) = &ast.declarations[0] else {
        panic!()
    };
    assert_eq!(m.fields[0].cardinality, wlc::ast::Cardinality::Required);
    assert_eq!(
        m.fields[1].cardinality,
        wlc::ast::Cardinality::RequiredPacked(2)
    );
    assert_eq!(m.fields[2].cardinality, wlc::ast::Cardinality::Packed(2));
}
#[test]
fn imported_optional_versions_compose_rpc_and_nodes() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("types.wl"), MESSAGES).unwrap();
    fs::write(
        dir.path().join("rpc.wl"),
        "import \"types.wl\"; rpc Add(Req)->Resp;",
    )
    .unwrap();
    fs::write(
        dir.path().join("main.wl"),
        "import \"rpc.wl\"; import \"types.wl\"; node client {call Add;} node server {serve Add;}",
    )
    .unwrap();
    let loaded = wlc::load_schema(&dir.path().join("main.wl")).unwrap();
    assert_eq!(loaded.dependencies.len(), 3);
    let model = analyze_schema(&loaded.schema).unwrap();
    let nodes = analyze_nodes(&loaded.schema, &model).unwrap();
    assert_eq!(nodes.len(), 2);
    assert!(wlc::node::select_nodes(&nodes, None, false).is_err());
    assert_eq!(
        wlc::node::select_nodes(&nodes, Some("client"), false)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        wlc::node::select_nodes(&nodes, None, true).unwrap().len(),
        2
    );
}
#[test]
fn c_namespace_collisions_are_rejected_before_emission() {
    for source in [
        "message SessionOpen @id(1){} node n {handlers=dynamic; lease_ms=5; session_role=client; recv SessionOpen;}",
        "message M @id(1){} node n {lease_ms=5; session_role=server; recv M = n_on_session_close;}",
        "message M @id(1){} node n {lease_ms=5; session_role=server; on_session_open=n_session_close;}",
        "message M @id(1){} node n {lease_ms=5; session_role=server; on_session_close=m_t;}",
        "message NNode @id(1){} node n {}",
        "message M @id(1){} node n {recv M = m_t;}",
        "message M @id(1){} node n {recv M = n_route;}",
        "message M @id(1){string<2> name @id(1);} node n {recv M = m_set_name;}",
        "message M @id(1){} enum E @id(2){N_RX_FRAME_MAX=1;} node n {}",
        "message M @id(1){} enum E @id(2){N_RX_UNIT_SIZE=1;} node n {}",
        "message M @id(1){} node n {recv M = m_decode;}",
    ] {
        let ast = parse_schema(source).unwrap();
        let model = analyze_schema(&ast).unwrap();
        let nodes = analyze_nodes(&ast, &model).unwrap();
        assert!(
            generate_node_c(&model, &nodes, "test").is_err(),
            "accepted {source}"
        );
    }
}

#[test]
fn custom_c_symbols_are_preserved_and_local_members_do_not_collide() {
    let ast = parse_schema(&format!(
        "{MESSAGES} node Sensor {{ recv Tick = MyReceive; }}"
    ))
    .unwrap();
    let model = analyze_schema(&ast).unwrap();
    let nodes = analyze_nodes(&ast, &model).unwrap();
    assert_eq!(
        wlc::node::select_nodes(&nodes, Some("Sensor"), false)
            .unwrap()
            .len(),
        1
    );
    let generated = generate_node_c(&model, &nodes, "test").unwrap();
    assert!(generated.files["test.c"].contains("MyReceive(self, &message)"));
    for tail in [
        "node n { handlers=dynamic; recv Tick; serve Tick(Req)->Resp; }",
        "node n { serve ReadValue(Req)->Resp = first; serve read_value(Tick)->Other = second; }",
    ] {
        let ast = parse_schema(&format!("{MESSAGES} message Other @id(4){{}} {tail}")).unwrap();
        let model = analyze_schema(&ast).unwrap();
        let nodes = analyze_nodes(&ast, &model).unwrap();
        assert!(generate_node_c(&model, &nodes, "test").is_err());
    }
}

#[test]
fn pure_codec_plan_keeps_field_resource_facts() {
    let ast = parse_schema(
        "message M @id(1){bytes<9> data @id(1); optional packed float32 values[2] @id(2);}",
    )
    .unwrap();
    let model = analyze_schema(&ast).unwrap();
    let plan = wlc::plan_manifest::generate_node_plan_manifest(&model, &[]).unwrap();
    let plan: serde_json::Value = serde_json::from_str(&plan).unwrap();
    let message = &plan["codecs"][0];
    assert_eq!(message["message_id"], 1);
    assert_eq!(message["fields"][0]["max_length"], 9);
    assert_eq!(message["fields"][1]["packed_count"], 2);
    assert_eq!(message["fields"][1]["wire_type"], 2);
}

#[test]
fn schema_limits_cover_both_directions_and_control_ids() {
    for route in [
        "send Tick",
        "recv Tick",
        "call F(Req)->Resp",
        "serve F(Req)->Resp",
    ] {
        for limit in ["max_payload=1", "max_route_id=1"] {
            assert!(nodes(&format!("node n {{ {route}; {limit}; }}")).is_err());
        }
    }
    for role in ["client", "server"] {
        let schema = |limit, id| {
            format!(
                "node n {{ lease_ms=1; session_role={role}; max_payload={limit}; max_route_id={id}; }}"
            )
        };
        assert!(nodes(&schema(8, 5)).is_ok());
        assert!(nodes(&schema(7, 5)).is_err());
        assert!(nodes(&schema(8, 4)).is_err());
    }
}

#[test]
fn bounded_repeated_cardinality_is_part_of_compatibility_and_node_budgets() {
    let model = |field: &str| {
        analyze_schema(&parse_schema(&format!("message M @id(1) {{ {field} @id(16); }}")).unwrap())
            .unwrap()
    };
    let bounded = model("repeated fixed32 items<4>");
    for field in [
        "repeated fixed32 items",
        "repeated fixed32 items<3>",
        "packed fixed32 items[4]",
    ] {
        let other = model(field);
        assert_ne!(wlc::schema_identity(&bounded), wlc::schema_identity(&other));
        assert!(wlc::check_compatibility(&bounded, &other).is_err());
    }
    for (field, diagnostic) in [
        (
            "required repeated uint8 x<4> @id(1)",
            "required fields cannot be repeated",
        ),
        (
            "repeated uint8 x<1> @id(1) [default = 1]",
            "repeated fields cannot declare a default",
        ),
        ("repeated uint8 x<0> @id(1)", "repeated element bound"),
        ("repeated uint8 x<65536> @id(1)", "repeated element bound"),
    ] {
        assert!(
            parse_schema(&format!("message M @id(1) {{ {field}; }}"))
                .unwrap_err()
                .to_string()
                .contains(diagnostic)
        );
    }
    let route = |ty: &str, config: &str| {
        nodes(&format!(
            "message Batch @id(4) {{ repeated {ty} items<4> @id(16); }} node n {{ {config} recv Batch; }}"
        ))
    };
    assert!(route("fixed32", "max_payload=24;").is_ok());
    assert!(
        route("fixed32", "max_payload=23;")
            .unwrap_err()
            .contains("24 bytes")
    );
    assert!(
        route("fixed32", "codec=positional_v1;")
            .unwrap_err()
            .contains("positional-v1 does not support")
    );
    assert!(
        route("bytes", "")
            .unwrap_err()
            .contains("finite encoded bound")
    );
    let manifest = wlc::plan_manifest::generate_node_plan_manifest(&bounded, &[]).unwrap();
    let plan: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    let field = &plan["codecs"][0]["fields"][0];
    assert_eq!(field["cardinality"], "bounded_repeated");
    assert_eq!(field.get("packed_count"), Some(&serde_json::Value::Null));
    assert_eq!(field["max_count"], 4);
}
