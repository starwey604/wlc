// SPDX-License-Identifier: Apache-2.0
use clap::Parser;
use miette::{IntoDiagnostic, Result};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use wlc::node::{
    Framing, MsgPolicy, Node, NodeError, TxPriority, parse_max_payload, parse_max_route_id,
    parse_rx_slots, parse_rx_unit_align, parse_tx_msg_slots, parse_tx_reply_slots, select_nodes,
};
#[derive(Parser)]
#[command(
    version,
    about = "Validate Wirelink schemas and nodes, generate C and host SDKs"
)]
struct Arguments {
    #[command(subcommand)]
    command: Command,
}
#[derive(clap::Args)]
struct Selection {
    #[arg(long, conflicts_with = "all_nodes")]
    node: Option<String>,
    #[arg(long)]
    all_nodes: bool,
    /// Override framing on each selected node.
    #[arg(long, value_enum)]
    framing: Option<Framing>,
    /// Override the number of RX slots.
    #[arg(long, value_parser = parse_rx_slots, value_name = "2|4|8")]
    rx_slots: Option<u8>,
    /// Round each RX slot's byte size up to a multiple of this value.
    #[arg(long, value_parser = parse_rx_unit_align, value_name = "1|32|64|512")]
    rx_unit_align: Option<u16>,
    #[arg(long, value_parser = parse_tx_msg_slots)]
    tx_msg_slots: Option<u8>,
    /// Override the reply pool depth on nodes that serve RPCs.
    #[arg(long, value_parser = parse_tx_reply_slots, value_name = "1|3")]
    tx_reply_slots: Option<u8>,
    #[arg(long, value_enum)]
    msg_policy: Option<MsgPolicy>,
    #[arg(long, value_enum)]
    tx_priority: Option<TxPriority>,
    #[arg(long, value_parser = parse_max_payload)]
    max_payload: Option<u16>,
    #[arg(long, value_parser = parse_max_route_id)]
    max_route_id: Option<u16>,
}
impl Selection {
    fn select(self, all: &[Node]) -> Result<Vec<Node>, NodeError> {
        let mut nodes = select_nodes(all, self.node.as_deref(), self.all_nodes)?;
        for node in &mut nodes {
            node.apply_overrides(self.framing, self.rx_slots, self.rx_unit_align);
            node.tx_reply_slots = self.tx_reply_slots.unwrap_or(node.tx_reply_slots);
            node.tx_msg_slots = self.tx_msg_slots.unwrap_or(node.tx_msg_slots);
            node.msg_policy = self.msg_policy.unwrap_or(node.msg_policy);
            node.tx_priority = self.tx_priority.unwrap_or(node.tx_priority);
            node.max_payload = self.max_payload.unwrap_or(node.max_payload);
            node.max_route_id = self.max_route_id.unwrap_or(node.max_route_id);
        }
        Ok(nodes)
    }
}
#[derive(clap::Subcommand)]
enum Command {
    /// Generate one codec/node C pair and its deterministic manifest.
    Compile {
        schema: PathBuf,
        #[arg(long)]
        out_dir: PathBuf,
        #[arg(long)]
        previous: Option<PathBuf>,
        #[command(flatten)]
        selection: Selection,
    },
    /// Inspect validated code generation inputs and link requirements without writing files.
    Inspect {
        schema: PathBuf,
        #[arg(long)]
        previous: Option<PathBuf>,
        #[command(flatten)]
        selection: Selection,
    },
    /// Generate an owning C++20/Python SDK for a client node.
    Sdk {
        schema: PathBuf,
        #[arg(long)]
        node: Option<String>,
        #[arg(long)]
        out_dir: PathBuf,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value = "0.1.0.dev1")]
        package_version: String,
        #[arg(long, value_enum, default_value = "udp")]
        transport: wlc::SdkTransport,
        #[arg(long)]
        previous: Option<PathBuf>,
        #[arg(long)]
        overwrite: bool,
    },
    Validate {
        schema: PathBuf,
        #[arg(long)]
        previous: Option<PathBuf>,
    },
    Identity {
        schema: PathBuf,
    },
    Plan {
        schema: PathBuf,
        #[command(flatten)]
        selection: Selection,
    },
    ModuleName {
        schema: PathBuf,
    },
    Dependencies {
        schema: PathBuf,
    },
}
fn load(path: &Path) -> Result<(wlc::LoadedSchema, wlc::SemanticModel)> {
    let loaded = wlc::load_schema(path)?;
    let model = wlc::analyze_schema(&loaded.schema).map_err(|e| loaded.semantic_report(e))?;
    Ok((loaded, model))
}
fn analyze_nodes(loaded: &wlc::LoadedSchema, model: &wlc::SemanticModel) -> Result<Vec<Node>> {
    wlc::analyze_nodes(&loaded.schema, model).map_err(|e| loaded.node_report(e))
}
fn previous(
    path: Option<PathBuf>,
    current: &wlc::LoadedSchema,
    model: &wlc::SemanticModel,
) -> Result<Vec<PathBuf>> {
    if let Some(path) = path {
        let (loaded, old) = load(&path)?;
        wlc::check_compatibility(&old, model).map_err(|e| current.semantic_report(e))?;
        Ok(loaded.dependencies)
    } else {
        Ok(Vec::new())
    }
}

#[derive(serde::Serialize)]
struct Inspection {
    wirelink_major: u16,
    wirelink_min_minor: u16,
    module: String,
    dependencies: BTreeSet<PathBuf>,
    node_count: usize,
    framings: BTreeSet<Framing>,
}
fn stem(path: &Path) -> String {
    wlc::codegen::c_module_name(
        path.file_stem()
            .and_then(|v| v.to_str())
            .unwrap_or("wirelink_generated"),
    )
}
fn write_files(output: &Path, files: std::collections::BTreeMap<String, String>) -> Result<()> {
    fs::create_dir_all(output).into_diagnostic()?;
    for (name, content) in files {
        let destination = output.join(name);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).into_diagnostic()?;
        }
        fs::write(destination, content).into_diagnostic()?;
    }
    Ok(())
}
fn main() -> Result<()> {
    match Arguments::parse().command {
        Command::ModuleName { schema } => {
            let name = stem(&schema);
            if name.is_empty() {
                return Err(miette::miette!(
                    "schema filename has no C identifier characters"
                ));
            }
            println!("{name}");
        }
        Command::Dependencies { schema } => {
            for path in wlc::load_schema(&schema)?.dependencies {
                println!("{}", path.display());
            }
        }
        Command::Validate {
            schema,
            previous: old,
        } => {
            let (loaded, model) = load(&schema)?;
            previous(old, &loaded, &model)?;
            let nodes = analyze_nodes(&loaded, &model)?;
            let module = stem(&schema);
            if nodes.is_empty() {
                wlc::node_codegen::validate_selection(&model, &[], &module)?;
            }
            for node in &nodes {
                wlc::node_codegen::validate_selection(&model, std::slice::from_ref(node), &module)
                    .map_err(|e| loaded.node_report(e))?;
            }
            println!(
                "validated {} (version {}, {} node(s))",
                schema.display(),
                model.version,
                nodes.len()
            );
        }
        Command::Inspect {
            schema,
            previous: old,
            selection,
        } => {
            let (loaded, model) = load(&schema)?;
            let previous_inputs = previous(old, &loaded, &model)?;
            let all = analyze_nodes(&loaded, &model)?;
            let nodes = selection.select(&all)?;
            let module = stem(&schema);
            wlc::node_codegen::validate_selection(&model, &nodes, &module)
                .map_err(|e| loaded.node_report(e))?;
            let info = Inspection {
                wirelink_major: wlc::WIRELINK_MAJOR,
                wirelink_min_minor: wlc::WIRELINK_MIN_MINOR,
                module,
                dependencies: loaded
                    .dependencies
                    .into_iter()
                    .chain(previous_inputs)
                    .collect(),
                node_count: nodes.len(),
                framings: nodes.iter().map(|n| n.framing).collect(),
            };
            println!("{}", serde_json::to_string(&info).into_diagnostic()?);
        }
        Command::Compile {
            schema,
            out_dir,
            previous: old,
            selection,
        } => {
            let (loaded, model) = load(&schema)?;
            previous(old, &loaded, &model)?;
            let all = analyze_nodes(&loaded, &model)?;
            let nodes = selection.select(&all)?;
            let module = stem(&schema);
            let generated =
                wlc::generate_node_c(&model, &nodes, &module).map_err(|e| loaded.node_report(e))?;
            for suffix in [
                "_runtime.c",
                "_endpoint.h",
                "_bindings.c",
                "_advanced.h",
                "_kernel.h",
                "_kernel.c",
                "_kernel_transport.h",
                "_kernel_transport.c",
                "_kernel_deployment.json",
                "_kernel_manifest.json",
            ] {
                if out_dir.join(format!("{module}{suffix}")).exists() {
                    return Err(miette::miette!(
                        "legacy execution artifacts in output directory; use a fresh directory"
                    ));
                }
            }
            write_files(&out_dir, generated.files)?;
            println!("generated C in {}", out_dir.display());
        }
        Command::Identity { schema } => {
            let (loaded, model) = load(&schema)?;
            let nodes = analyze_nodes(&loaded, &model)?;
            println!(
                "identity algorithm: {}\nschema identity: 0x{:016x}",
                wlc::IDENTITY_ALGORITHM,
                wlc::schema_identity(&model)
            );
            for node in &nodes {
                println!(
                    "node {} identity: 0x{:016x}",
                    node.name,
                    wlc::node_identity(node)
                );
            }
        }
        Command::Plan { schema, selection } => {
            let (loaded, model) = load(&schema)?;
            let all = analyze_nodes(&loaded, &model)?;
            let nodes = selection.select(&all)?;
            print!(
                "{}",
                wlc::plan_manifest::generate_node_plan_manifest(&model, &nodes)
                    .map_err(|e| loaded.node_report(e))?
            );
        }
        Command::Sdk {
            schema,
            node,
            out_dir,
            name,
            package_version,
            transport,
            previous: old,
            overwrite,
        } => {
            let (loaded, model) = load(&schema)?;
            previous(old, &loaded, &model)?;
            let nodes = analyze_nodes(&loaded, &model)?;
            let node = wlc::node::sdk_node(&loaded.schema, &model, &nodes, node.as_deref())
                .map_err(|e| loaded.node_report(e))?;
            let generated = wlc::generate_sdk(
                &model,
                &node,
                &wlc::SdkOptions {
                    name: name.unwrap_or_else(|| stem(&schema)),
                    package_version,
                    transport,
                },
            )
            .map_err(miette::Report::new)?;
            let marker = out_dir.join("wlc-sdk-name.txt");
            if marker.exists()
                && fs::read_to_string(marker).into_diagnostic()?
                    != generated.files["wlc-sdk-name.txt"]
            {
                return Err(miette::miette!(
                    "SDK name changed: choose a fresh output directory"
                ));
            }
            if out_dir.join("generated").exists() {
                for entry in fs::read_dir(out_dir.join("generated")).into_diagnostic()? {
                    let path = entry.into_diagnostic()?.path();
                    let file = path.file_name().and_then(|v| v.to_str()).unwrap_or("");
                    if file.contains("_kernel")
                        || file.ends_with("_runtime.c")
                        || file.ends_with("_endpoint.h")
                        || file.ends_with("_bindings.c")
                    {
                        return Err(miette::miette!(
                            "legacy SDK execution artifacts: generate into a fresh directory"
                        ));
                    }
                }
            }
            for (path, content) in &generated.files {
                let path = out_dir.join(path);
                if path.exists()
                    && fs::read(&path).into_diagnostic()? != content.as_bytes()
                    && !overwrite
                {
                    return Err(miette::miette!(
                        "refusing to overwrite `{}`; use --overwrite",
                        path.display()
                    ));
                }
            }
            let count = generated.files.len();
            write_files(&out_dir, generated.files)?;
            println!(
                "generated C++ / Python SDK ({count} files) in {}",
                out_dir.display()
            );
        }
    }
    Ok(())
}
