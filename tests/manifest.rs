// SPDX-License-Identifier: ISC
use wlc::{
    ARTIFACT_DIGEST_ALGORITHM, CODEGEN_MANIFEST_FORMAT, COMPILER_VERSION, ManifestArtifact,
    analyze_schema, generate_codegen_manifest, parse_schema, schema_identity,
};

fn schema(source: &str) -> wlc::SemanticModel {
    analyze_schema(&parse_schema(source).unwrap()).unwrap()
}

#[test]
fn manifest_is_order_independent_and_records_exact_provenance() {
    let schema = schema("version 1; message Control = 1 {}");
    let header = ManifestArtifact {
        path: "control.h",
        contents: b"header\n",
    };
    let source = ManifestArtifact {
        path: "control.c",
        contents: b"source\n",
    };
    let first = generate_codegen_manifest(
        "control",
        &schema,
        Some(0xfedc_ba98_7654_3210),
        &[header, source],
    );
    let second = generate_codegen_manifest(
        "control",
        &schema,
        Some(0xfedc_ba98_7654_3210),
        &[source, header],
    );

    assert_eq!(first, second);
    assert!(first.starts_with(&format!("{{\n  \"format\": \"{CODEGEN_MANIFEST_FORMAT}\"")));
    assert!(first.contains(&format!("\"version\": \"{COMPILER_VERSION}\"")));
    let metadata: serde_json::Value = serde_json::from_str(&first).unwrap();
    assert_eq!(metadata["wirelink_major"], wlc::WIRELINK_MAJOR);
    assert_eq!(metadata["wirelink_min_minor"], wlc::WIRELINK_MIN_MINOR);
    assert!(first.contains(&format!(
        "\"schema\": \"0x{:016x}\"",
        schema_identity(&schema)
    )));
    assert!(first.contains("\"node\": \"0xfedcba9876543210\""));
    assert!(first.contains(&format!(
        "\"artifact_digest_algorithm\": \"{ARTIFACT_DIGEST_ALGORITHM}\""
    )));
    assert!(first.find("control.c").unwrap() < first.find("control.h").unwrap());
}

#[test]
fn manifest_escapes_json_and_distinguishes_artifact_bytes() {
    let schema = schema("version 1; message Control = 1 {}");
    let first = generate_codegen_manifest(
        "quote\"line\n",
        &schema,
        None,
        &[ManifestArtifact {
            path: "a\\b\t.c",
            contents: b"one",
        }],
    );
    let changed = generate_codegen_manifest(
        "quote\"line\n",
        &schema,
        None,
        &[ManifestArtifact {
            path: "a\\b\t.c",
            contents: b"two",
        }],
    );

    assert!(first.contains("\"module\": \"quote\\\"line\\n\""));
    assert!(first.contains("\"path\": \"a\\\\b\\t.c\""));
    assert!(first.contains("\"node\": null"));
    assert_ne!(first, changed);
}

#[test]
fn manifest_records_bounded_string_and_bytes_fields() {
    let schema = schema(
        r#"version 1;
message Metadata = 7 {
  optional string<31> name = 2;
  repeated bytes<255> chunks = 3;
  optional string unbounded = 4;
}
"#,
    );
    let manifest = generate_codegen_manifest("metadata", &schema, None, &[]);

    let manifest: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    assert_eq!(
        manifest["bounded_fields"],
        serde_json::json!([
            {"message": "Metadata", "message_id": 7, "field": "name", "field_number": 2, "kind": "string", "max_length": 31},
            {"message": "Metadata", "message_id": 7, "field": "chunks", "field_number": 3, "kind": "bytes", "max_length": 255}
        ])
    );
}

#[test]
fn manifests_report_the_planned_codecs_and_selected_nodes() {
    let ast = parse_schema(
        "message Control @id(1) {} node remote { send Control @codec(positional_v1); }",
    )
    .unwrap();
    let schema = analyze_schema(&ast).unwrap();
    let nodes = wlc::analyze_nodes(&ast, &schema).unwrap();
    let generated = wlc::generate_node_c(&schema, &nodes, "control").unwrap();
    let provenance: serde_json::Value =
        serde_json::from_str(&generated.files["control_manifest.json"]).unwrap();
    let plan: serde_json::Value = serde_json::from_str(
        &wlc::plan_manifest::generate_node_plan_manifest(&schema, &nodes).unwrap(),
    )
    .unwrap();
    assert_eq!(
        provenance["codec_formats"]["CONTROL_CODEC_FORMAT"],
        "positional-v1"
    );
    assert_eq!(provenance["nodes"], plan["nodes"]);
    assert_eq!(plan["nodes"][0]["name"], "remote");
    assert_eq!(plan["codecs"][0]["codec"], "positional-v1");

    let ordinary: serde_json::Value =
        serde_json::from_str(&generate_codegen_manifest("control", &schema, None, &[])).unwrap();
    assert_eq!(
        ordinary["codec_formats"]["CONTROL_CODEC_FORMAT"],
        "schema-v1"
    );
    assert!(ordinary.get("nodes").is_none());
}

#[test]
fn standalone_provenance_does_not_require_representable_c_storage() {
    let schema = schema(
        "message A = 1 { bytes<65535> data = 1; }
        message B = 2 { repeated A a<65535> = 1; }
        message C = 3 { repeated B b<65535> = 1; }
        message D = 4 { repeated C c<65535> = 1; }
        message E = 5 { repeated D d<65535> = 1; }",
    );
    assert!(wlc::generate_c(&schema, "big").is_err());
    let manifest: serde_json::Value =
        serde_json::from_str(&generate_codegen_manifest("big", &schema, None, &[])).unwrap();
    assert_eq!(manifest["codec_formats"]["E_CODEC_FORMAT"], "schema-v1");
}
