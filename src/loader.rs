// SPDX-License-Identifier: Apache-2.0
//! File-relative, static schema composition. There is one global ID/type namespace.
use crate::{
    NodeError, ParseError, SemanticErrors,
    ast::{Schema, Span, Spanned},
    parser::{DeclarationNamespace, parse_file},
};
use miette::{IntoDiagnostic, NamedSource, Report, Result, WrapErr};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

type Sources = Vec<(PathBuf, Arc<String>)>;
pub struct LoadedSchema {
    pub schema: Schema,
    /// Original text and canonical path, indexed by Span::file.
    pub sources: Sources,
    /// Canonical transitive inputs in path order, including the root.
    pub dependencies: Vec<PathBuf>,
}

fn named_source(sources: &Sources, span: Span) -> NamedSource<Arc<String>> {
    let (path, text) = &sources[span.file];
    NamedSource::new(path.display().to_string(), text.clone())
}

impl LoadedSchema {
    pub fn semantic_report(&self, mut errors: SemanticErrors) -> Report {
        for e in &mut errors.errors {
            e.source_file = Some(named_source(&self.sources, e.span));
        }
        Report::new(errors)
    }

    pub fn node_report(&self, error: NodeError) -> Report {
        let span = error.span;
        let report = Report::new(error);
        match span {
            Some(span) => report.with_source_code(named_source(&self.sources, span)),
            None => report,
        }
    }
}

/// Parse each canonical input once. Path order determines composition, not traversal order.
pub fn load_schema(path: &Path) -> Result<LoadedSchema> {
    let mut files = BTreeMap::new();
    let mut sources = Vec::new();
    let version = visit(path, &mut Vec::new(), &mut files, &mut sources)?;
    let dependencies = files.keys().cloned().collect();
    let mut schema = Schema {
        version,
        imports: vec![],
        declarations: vec![],
        reserved_ids: vec![],
        rpcs: vec![],
        nodes: vec![],
    };
    let report = |error: ParseError| {
        let source = named_source(&sources, error.span);
        Report::new(error).with_source_code(source)
    };
    let mut namespace = DeclarationNamespace::default();
    let composed = files.len() > 1;
    for mut file in files.into_values() {
        if composed {
            for r in &file.reserved_ids {
                namespace.reserve(r).map_err(&report)?;
            }
            for d in &file.declarations {
                namespace.declare(d).map_err(&report)?;
            }
        }
        schema.declarations.append(&mut file.declarations);
        schema.reserved_ids.append(&mut file.reserved_ids);
        schema.nodes.append(&mut file.nodes);
        schema.rpcs.append(&mut file.rpcs);
    }
    Ok(LoadedSchema {
        schema,
        sources,
        dependencies,
    })
}

fn visit(
    path: &Path,
    active: &mut Vec<PathBuf>,
    files: &mut BTreeMap<PathBuf, Schema>,
    sources: &mut Sources,
) -> Result<Spanned<u32>> {
    let path = path
        .canonicalize()
        .into_diagnostic()
        .wrap_err_with(|| format!("cannot resolve schema {}", path.display()))?;
    if active.contains(&path) {
        return Err(miette::miette!(
            "schema import cycle: {} -> {}",
            active
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(" -> "),
            path.display()
        ));
    }
    if let Some(schema) = files.get(&path) {
        return Ok(schema.version.clone());
    }
    if active.len() >= 64 {
        return Err(miette::miette!(
            "schema import depth exceeds 64 at {}",
            path.display()
        ));
    }
    let source = fs::read_to_string(&path)
        .into_diagnostic()
        .wrap_err_with(|| format!("cannot read schema {}", path.display()))?;
    let file = sources.len();
    sources.push((path.clone(), Arc::new(source)));
    let schema = parse_file(&sources[file].1, file).map_err(|e| {
        let source = named_source(sources, e.span);
        Report::new(e).with_source_code(source)
    })?;
    active.push(path.clone());
    for import in &schema.imports {
        visit(&path.with_file_name(&import.value), active, files, sources)
            .wrap_err_with(|| format!("imported from {}:{}", path.display(), import.span.line))?;
    }
    active.pop();
    let version = schema.version.clone();
    files.insert(path, schema);
    Ok(version)
}
