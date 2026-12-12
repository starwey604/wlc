// SPDX-License-Identifier: ISC
use std::{fs, process::Command};
use tempfile::tempdir;
use wlc::{analyze_schema, generate_c, load_schema, parse_schema, schema_identity};

#[test]
fn diamond_imports_are_relative_deduplicated_and_wire_equivalent() {
    let dir = tempdir().unwrap();
    fs::create_dir(dir.path().join("parts")).unwrap();
    for (name, source) in [
        (
            "parts/shared.wl",
            "version 3; enum Mode = 100 { Idle = 0; }",
        ),
        (
            "parts/arm.wl",
            "version 8; import \"shared.wl\"; message Arm = 10 { required Mode mode = 1; }",
        ),
        (
            "upgrade.wl",
            "version 2; import \"parts/shared.wl\"; message Chunk = 20 { required bytes<512> data = 1; }",
        ),
        (
            "product.wl",
            "version 9; import \"parts/arm.wl\"; import \"upgrade.wl\";",
        ),
        (
            "reverse.wl",
            "version 9; import \"upgrade.wl\"; import \"parts/arm.wl\";",
        ),
    ] {
        fs::write(dir.path().join(name), source).unwrap();
    }
    let loaded = load_schema(&dir.path().join("product.wl")).unwrap();
    assert_eq!(loaded.dependencies.len(), 4);
    assert!(loaded.schema.imports.is_empty());
    let model = analyze_schema(&loaded.schema).unwrap();
    let flat = analyze_schema(&parse_schema("version 9; enum Mode = 100 { Idle = 0; } message Arm = 10 { required Mode mode = 1; } message Chunk = 20 { required bytes<512> data = 1; }").unwrap()).unwrap();
    let reverse =
        analyze_schema(&load_schema(&dir.path().join("reverse.wl")).unwrap().schema).unwrap();
    assert_eq!(schema_identity(&model), schema_identity(&flat));
    assert_eq!(schema_identity(&model), schema_identity(&reverse));
    assert_eq!(
        generate_c(&model, "product").unwrap(),
        generate_c(&flat, "product").unwrap()
    );
    let codec = generate_c(&model, "product").unwrap();
    assert!(codec.source.contains("arm_decode"));
    assert!(codec.source.contains("wlc_scalar_shape_0"));
    assert!(codec.source.contains("chunk_decode_local"));
    assert!(!codec.source.contains("chunk_desc"));
    assert!(!codec.source.contains("WL_CODEC_KIND_STRING"));
    let output = Command::new(env!("CARGO_BIN_EXE_wlc"))
        .arg("dependencies")
        .arg(dir.path().join("product.wl"))
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().lines().count(), 4);
    // The library cannot silently discard an unresolved import.
    assert!(analyze_schema(&parse_schema("version 1; import \"missing.wl\";").unwrap()).is_err());
}

#[test]
fn invalid_import_graphs_and_global_collisions_are_rejected() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("root.wl");
    let child = dir.path().join("child.wl");
    fs::write(&root, "version 1; import \"child.wl\"; message A = 1 {}").unwrap();
    assert!(load_schema(&root).is_err());
    for source in [
        "version 1; import \"root.wl\";",
        "version 1; message B = 1 {}",
        "version 1; message A = 2 {}",
        "version 1; reserved 1;",
        "version 1; message Broken",
    ] {
        fs::write(&child, source).unwrap();
        assert!(load_schema(&root).is_err(), "accepted: {source}");
    }
}

#[test]
fn imported_errors_label_the_original_token_and_file() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("root.wl");
    let child = dir.path().join("child.wl");
    fs::write(&root, "\n\nimport \"child.wl\";").unwrap();
    for (source, token, line, col) in [
        ("message A = 1 {\n  Missing value = 1;\n}", "Missing", 2, 3),
        ("message A = 1 {}\nnode n {\n  rx_slots = 3;\n}", "3", 3, 14),
        (
            "message A = 1 {}\nnode n {\n  send Missing;\n}",
            "Missing",
            3,
            8,
        ),
    ] {
        fs::write(&child, source).unwrap();
        let loaded = load_schema(&root).unwrap();
        let (span, report) = match analyze_schema(&loaded.schema) {
            Err(errors) => (errors.errors()[0].span, loaded.semantic_report(errors)),
            Ok(model) => {
                let err = wlc::analyze_nodes(&loaded.schema, &model).unwrap_err();
                (err.span.unwrap(), loaded.node_report(err))
            }
        };
        assert_eq!(loaded.sources[span.file].0, child.canonicalize().unwrap());
        assert_eq!(
            (span.line, span.column, span.offset, span.length),
            (line, col, source.find(token).unwrap(), token.len())
        );
        assert!(format!("{report:?}").contains("child.wl"));
    }
}

#[test]
fn inspect_combines_previous_and_current_inputs_and_applies_selection() {
    let dir = tempdir().unwrap();
    let base = dir.path();
    for (name, source) in [
        ("shared.wl", "message A = 1 {}"),
        ("old.wl", "import \"shared.wl\";"),
        ("extra.wl", "message B = 2 {}"),
        (
            "MotorAPI.wl",
            "version 2; import \"shared.wl\"; import \"extra.wl\"; node a {send A;} node b {recv A;}",
        ),
    ] {
        fs::write(base.join(name), source).unwrap();
    }
    let inspect = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_wlc"))
            .current_dir(base)
            .args(["inspect", "MotorAPI.wl"])
            .args(args)
            .output()
            .unwrap()
    };
    let out = inspect(&[
        "--previous",
        "old.wl",
        "--all-nodes",
        "--framing",
        "length16_crc16",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let info: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let paths = ["MotorAPI.wl", "extra.wl", "old.wl", "shared.wl"]
        .map(|p| base.join(p).canonicalize().unwrap());
    assert_eq!(
        info,
        serde_json::json!({
            "module":"motor_api","wirelink_major":1,"wirelink_min_minor":0,
            "node_count":2,"framings":["length16_crc16"],"dependencies":paths
        })
    );
    assert!(!inspect(&[]).status.success());
    assert!(!inspect(&["--node", "unknown"]).status.success());
    assert!(
        !inspect(&["--node", "a", "--previous", "MotorAPI.wl"])
            .status
            .success()
    );
}
