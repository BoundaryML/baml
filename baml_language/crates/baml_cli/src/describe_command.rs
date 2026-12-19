#![allow(clippy::print_stderr)]

use std::{
    io::{self, Write},
    path::PathBuf,
};

use anyhow::Result;
use baml_db::{ProjectDatabase, SourceRoot, baml_compiler2_hir};
use baml_ide::{ResolvedTarget, SymbolDescription, describe};
use clap::Args;
use serde::Serialize;

use crate::{
    ExitCode,
    output::{Command, CommandContext, Outcome, OutputFormat, Report, Style},
    project_session::ProjectSession,
    util::{line_number_at_offset, relative_path},
};

#[derive(Args, Clone, Debug)]
#[command(after_long_help = "\
Examples:
  List project symbols:
    baml describe

  Describe the standard library:
    baml describe baml

  Describe a namespace:
    baml describe baml.json

  Describe a class:
    baml describe Array

  Describe a method:
    baml describe String.split

  Describe a keyword:
    baml describe match

  Search for something by what it does:
    baml describe --search 'read a file'")]
pub struct DescribeArgs {
    #[command(flatten)]
    pub compiler: crate::commands::CompilerArgs,

    #[command(flatten)]
    pub package: crate::project_load::PackageArg,

    pub name: Option<String>,

    #[arg(long, help_heading = "Output options")]
    pub search: bool,

    #[arg(
        long,
        value_name = "N",
        value_parser = clap::value_parser!(u16).range(1..),
        help_heading = "Output options"
    )]
    pub limit: Option<u16>,
}

const DEFAULT_LIMIT: u16 = 30;

pub(crate) struct DescribeReport {
    db: ProjectDatabase,
    root: PathBuf,
    limit: Option<usize>,
    found: Found,
}

enum Found {
    Nothing,
    Search(Vec<baml_ide::SearchHit>),
    Keyword(String),
    Listing(Vec<baml_ide::ListingEntry>),
    Export(serde_json::Value),
    One(Box<SymbolDescription>),
    Many(Vec<SymbolDescription>),
}

impl Serialize for DescribeReport {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let describe = |desc| description_to_json(&self.db, desc, usize::MAX, &self.root);
        match &self.found {
            Found::Nothing => serializer.serialize_unit(),
            Found::Search(hits) => hits.serialize(serializer),
            Found::Keyword(name) => render_keyword_json(name).serialize(serializer),
            Found::Listing(entries) => listing_to_json(entries, &self.root).serialize(serializer),
            Found::Export(export) => export.serialize(serializer),
            Found::One(desc) => describe(desc).serialize(serializer),
            Found::Many(descs) => serializer.collect_seq(descs.iter().map(describe)),
        }
    }
}

impl Report for DescribeReport {
    fn is_silent(&self) -> bool {
        matches!(self.found, Found::Nothing)
    }

    fn text(&self, mut out: &mut dyn Write, style: &Style) -> io::Result<()> {
        let limit = self.limit.unwrap_or(usize::from(DEFAULT_LIMIT));
        match &self.found {
            Found::Nothing | Found::Export(_) => Ok(()),
            Found::Search(hits) => {
                for hit in hits.iter().take(limit) {
                    let summary = hit
                        .summary
                        .as_deref()
                        .map(|s| format!("  // {s}"))
                        .unwrap_or_default();
                    writeln!(out, "{:<16} {:<40}{summary}", hit.kind, hit.path)?;
                }
                Ok(())
            }
            Found::Keyword(name) => write_keyword(&mut out, style, name),
            Found::Listing(entries) => {
                let shown = self.limit.map_or(entries.len(), |n| n.min(entries.len()));
                write_listing(&mut out, style, &entries[..shown], &self.root)?;
                if shown < entries.len() {
                    writeln!(
                        out,
                        "... {} more (use `--limit {}` for all)",
                        entries.len() - shown,
                        entries.len()
                    )?;
                }
                Ok(())
            }
            Found::One(desc) => {
                write_description(&mut out, style, &self.db, desc, limit, &self.root)
            }
            Found::Many(descs) => {
                for (i, desc) in descs.iter().enumerate() {
                    if i > 0 {
                        writeln!(out)?;
                    }
                    write_description(&mut out, style, &self.db, desc, limit, &self.root)?;
                }
                Ok(())
            }
        }
    }
}

pub fn suggest_similar(
    db: &ProjectDatabase,
    viewer: SourceRoot,
    name: &str,
    limit: usize,
) -> Vec<String> {
    suggest_similar_kinded(db, viewer, name, limit)
        .into_iter()
        .map(|(path, _)| path)
        .collect()
}

pub fn suggest_similar_kinded(
    db: &ProjectDatabase,
    viewer: SourceRoot,
    name: &str,
    limit: usize,
) -> Vec<(String, Option<baml_ide::DefinitionKind>)> {
    use baml_compiler2_hir::package::package_items;

    type Kind = Option<baml_ide::DefinitionKind>;
    let mut all_paths: Vec<(String, Kind)> = Vec::new();

    let internals = baml_ide::Internals::for_query(name);

    for entry in baml_ide::list_package_items(db, viewer, viewer, internals) {
        all_paths.push((entry.fqn(), Some(entry.kind)));
    }
    let own_items = package_items(db, viewer);
    for ns_path in own_items.namespaces.keys() {
        if !ns_path.is_empty() {
            all_paths.push((
                ns_path
                    .iter()
                    .map(baml_db::Name::as_str)
                    .collect::<Vec<_>>()
                    .join("."),
                None,
            ));
        }
    }

    for dependency in viewer.dependencies(db) {
        let (pkg_name, pkg) = (&dependency.name, dependency.root);
        all_paths.push((pkg_name.as_str().to_string(), None));
        for entry in baml_ide::list_package_items(db, viewer, pkg, internals) {
            all_paths.push((entry.fqn(), Some(entry.kind)));
        }
        let pkg_info = package_items(db, pkg);
        for ns_path in pkg_info.namespaces.keys() {
            if !ns_path.is_empty() {
                let dotted = ns_path
                    .iter()
                    .map(baml_db::Name::as_str)
                    .collect::<Vec<_>>()
                    .join(".");
                all_paths.push((format!("{}.{dotted}", pkg_name.as_str()), None));
            }
        }
    }

    let needle_lower = name.to_ascii_lowercase();
    let mut scored: Vec<(f64, String, Kind)> = all_paths
        .into_iter()
        .map(|(p, kind)| {
            let p_lower = p.to_ascii_lowercase();
            let mut score = strsim::jaro_winkler(&p_lower, &needle_lower);
            if p_lower.contains(&needle_lower) {
                score += 0.15;
            }
            (score, p, kind)
        })
        .filter(|(s, _, _)| *s > 0.7)
        .collect();

    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(&b.1))
    });
    scored.dedup_by(|a, b| a.1 == b.1);
    scored
        .into_iter()
        .take(limit)
        .map(|(_, p, kind)| (p, kind))
        .collect()
}

fn print_did_you_mean(db: &ProjectDatabase, viewer: SourceRoot, name: &str) {
    let suggestions = suggest_similar_kinded(db, viewer, name, 5);
    if !suggestions.is_empty() {
        eprintln!();
        eprintln!("did you mean:");
        let painter = crate::paint::Painter::stderr();
        for (s, kind) in suggestions {
            eprintln!("  {}", painter.fqn_opt(&s, kind));
        }
    }
}

pub fn dispatch<'db>(
    db: &'db ProjectDatabase,
    viewer: SourceRoot,
    name: &str,
) -> Option<ResolvedTarget<'db>> {
    if name.is_empty() {
        return Some(ResolvedTarget::Package(viewer));
    }

    if let Some(target) = baml_ide::resolve_builtin_type_target(db, name) {
        return Some(target);
    }

    if baml_builtins2::has_describe_topic(name) {
        return Some(ResolvedTarget::Keyword(name.to_string()));
    }

    if name == baml_compiler2_hir::package::ROOT_SEGMENT {
        return Some(ResolvedTarget::Package(viewer));
    }

    if let Some(rest) = name.strip_prefix("root.") {
        return baml_ide::resolve_target(db, viewer, rest);
    }

    let (first, rest) = name.split_once('.').unwrap_or((name, ""));

    if let Some(pkg) =
        baml_compiler2_hir::package::dependency_named(db, viewer, &baml_db::Name::new(first))
    {
        return if rest.is_empty() {
            Some(ResolvedTarget::Package(pkg))
        } else {
            baml_ide::resolve_target(db, pkg, rest)
        };
    }

    if let Some(target) = baml_ide::resolve_target(db, viewer, name) {
        return Some(target);
    }

    resolve_unqualified_builtin_member(db, name)
}

fn resolve_unqualified_builtin_member<'db>(
    db: &'db ProjectDatabase,
    name: &str,
) -> Option<ResolvedTarget<'db>> {
    let (class_name, _) = name.split_once('.')?;
    let baml_pkg = baml_compiler2_hir::package::lang_roots(db).get(baml_db::LangPackage::Baml)?;
    let baml_items = baml_compiler2_hir::package::package_items(db, baml_pkg);
    let root_ns: Vec<baml_db::Name> = Vec::new();
    let class_name = baml_db::Name::new(class_name);

    baml_items.lookup_type(&root_ns, &class_name)?;
    baml_ide::resolve_target(db, baml_pkg, name)
}

impl Command for DescribeArgs {
    type Output = DescribeReport;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<DescribeReport>> {
        let json = cx.format != OutputFormat::Text;
        let session = match ProjectSession::open_lenient(
            cx.project_dir.as_deref(),
            self.package.package.as_deref(),
            "baml describe",
        ) {
            Ok(session) => session,
            Err(error) if self.package.package.is_none() => {
                return self.in_stdlib(cx, json)?.ok_or(error);
            }
            Err(error) => return Err(error),
        };
        session.prime();
        let (db, package, root) = (session.db, session.package, session.resolved.package.root);
        let name = self.name.as_deref().unwrap_or("");
        let (found, status) = self.find(&db, package, name, json)?;
        Ok(Outcome::new(
            DescribeReport {
                db,
                root,
                limit: self.limit.map(usize::from),
                found,
            },
            status,
        ))
    }
}

impl DescribeArgs {
    fn in_stdlib(
        &self,
        cx: &CommandContext,
        json: bool,
    ) -> Result<Option<Outcome<DescribeReport>>> {
        let name = self.name.as_deref().unwrap_or("");
        if self.search || name.is_empty() || name == baml_compiler2_hir::package::ROOT_SEGMENT {
            return Ok(None);
        }
        let session = ProjectSession::projectless(cx.project_dir.as_deref())?;
        session.prime();
        let (db, package, root) = (session.db, session.package, session.resolved.package.root);
        if dispatch(&db, package, name).is_none() {
            let files = baml_compiler2_hir::compiler2_all_files(&db);
            let is_item = |found: &SymbolDescription| {
                !matches!(
                    found.kind,
                    describe::SymbolKind::Member { .. } | describe::SymbolKind::Local { .. }
                )
            };
            let matches = describe::describe(&db, package, &files, name);
            if !matches.iter().any(is_item) {
                return Ok(None);
            }
        }
        let (found, status) = self.find(&db, package, name, json)?;
        Ok(Some(Outcome::new(
            DescribeReport {
                db,
                root,
                limit: self.limit.map(usize::from),
                found,
            },
            status,
        )))
    }

    fn find(
        &self,
        db: &ProjectDatabase,
        package: SourceRoot,
        name: &str,
        json: bool,
    ) -> Result<(Found, ExitCode)> {
        let not_found = || {
            eprintln!("no symbol found: {name}");
            print_did_you_mean(db, package, name);
            Ok((Found::Nothing, ExitCode::Failure))
        };
        let found = |found| Ok((found, ExitCode::Success));
        let listed_internals = baml_ide::Internals::for_query(name);

        if self.search {
            let packages: Vec<SourceRoot> = std::iter::once(package)
                .chain(
                    package
                        .dependencies(db)
                        .iter()
                        .map(|dependency| dependency.root),
                )
                .collect();
            let limit = match self.limit {
                Some(limit) => usize::from(limit),
                None if json => usize::MAX,
                None => usize::from(DEFAULT_LIMIT),
            };
            let hits = baml_ide::search_ranked(db, package, &packages, name, limit);
            if hits.is_empty() {
                eprintln!("no symbol matches: {name}");
                print_did_you_mean(db, package, name);
            }
            return found(Found::Search(hits));
        }

        match dispatch(db, package, name) {
            Some(ResolvedTarget::Keyword(keyword)) => found(Found::Keyword(keyword.to_string())),
            Some(ResolvedTarget::Package(listed)) if json => {
                let export = baml_ide::export_package(db, package, listed);
                found(Found::Export(serde_json::to_value(&export)?))
            }
            Some(ResolvedTarget::Package(listed)) => {
                let entries = baml_ide::list_package_items(db, package, listed, listed_internals);
                if entries.is_empty() {
                    eprintln!("no symbols found");
                    return Ok((Found::Nothing, ExitCode::Failure));
                }
                let pkg_name = name.split('.').next().unwrap_or(name);
                let names_dependency = baml_compiler2_hir::package::dependency_named(
                    db,
                    package,
                    &baml_db::Name::new(pkg_name),
                )
                .is_some();
                if names_dependency && baml_ide::resolve_target(db, package, pkg_name).is_some() {
                    eprintln!(
                        "note: your project also defines `{pkg_name}`. \
                         Use `baml describe root.{pkg_name}` to see your definition."
                    );
                }
                found(Found::Listing(entries))
            }
            Some(ResolvedTarget::Namespace {
                package: listed,
                ns_path,
            }) => {
                let entries =
                    baml_ide::list_namespace_items(db, package, listed, &ns_path, listed_internals)
                        .unwrap_or_default();
                if entries.is_empty() {
                    eprintln!("no symbols found in namespace");
                    return Ok((Found::Nothing, ExitCode::Failure));
                }
                found(Found::Listing(entries))
            }
            Some(ResolvedTarget::Item(def)) => {
                let files = baml_compiler2_hir::compiler2_all_files(db);
                match describe::describe_by_definition(db, package, &files, def) {
                    Some(desc) => found(Found::One(Box::new(desc))),
                    None => not_found(),
                }
            }
            Some(ResolvedTarget::Member {
                parent,
                member_name,
            }) => {
                let files = baml_compiler2_hir::compiler2_all_files(db);
                let mut descs = describe::describe_item_member(
                    db,
                    package,
                    &files,
                    parent,
                    member_name.as_str(),
                );
                match descs.len() {
                    0 => not_found(),
                    1 => found(Found::One(Box::new(descs.remove(0)))),
                    _ => found(Found::Many(descs)),
                }
            }
            None => {
                let files = baml_compiler2_hir::compiler2_all_files(db);
                let matches = describe::describe(db, package, &files, name);
                if matches.is_empty() {
                    return not_found();
                }
                found(Found::Many(matches))
            }
        }
    }
}

pub fn write_keyword(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    name: &str,
) -> std::io::Result<()> {
    if let Some(doc) = baml_builtins2::language_topic(name) {
        writeln!(w, "{} — {}", painter.keyword(name), doc.summary)?;
        if let Some(ref syntax) = doc.syntax {
            writeln!(w)?;
            writeln!(w, "Syntax:")?;
            for line in syntax.trim_end().lines() {
                writeln!(w, "  {}", painter.fragment(line))?;
            }
        }
        if let Some(ref details) = doc.details {
            writeln!(w)?;
            writeln!(w, "{details}")?;
        }
    } else if let Some(doc) = baml_builtins2::typescript_crosswalk_topic(name) {
        writeln!(w, "{} — {}", painter.keyword(name), doc.message)?;
        if let Some(ref see) = doc.see {
            writeln!(w)?;
            writeln!(w, "see: `baml describe {}`", painter.fragment(see))?;
        }
    }
    Ok(())
}

fn render_keyword_json(name: &str) -> serde_json::Value {
    if let Some(doc) = baml_builtins2::language_topic(name) {
        serde_json::json!({
            "type": "keyword",
            "name": name,
            "summary": doc.summary,
            "syntax": doc.syntax,
            "details": doc.details,
        })
    } else if let Some(doc) = baml_builtins2::typescript_crosswalk_topic(name) {
        serde_json::json!({
            "type": "crosswalk",
            "name": name,
            "message": doc.message,
            "see": doc.see,
        })
    } else {
        serde_json::json!(null)
    }
}

const ITEM_HEADER_COST: usize = 1;
const SECTION_HEADER_COST: usize = 2;
const CONTAINER_SECTION_COST: usize = 3;
const LIST_ENTRY_COST: usize = 1;

pub fn write_description(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    db: &ProjectDatabase,
    desc: &SymbolDescription,
    budget: usize,
    project_root: &std::path::Path,
) -> std::io::Result<()> {
    let file_path = db.file_location(desc.file);
    let file_text = desc.file.text(db);
    let (start_line, end_line) = definition_line_range(
        file_text,
        desc.item_range.start().into(),
        desc.item_range.end().into(),
    );

    let definition_kind = desc.kind.definition_kind();
    let kind_str = definition_kind.as_str();
    let rel_path = relative_path(file_path, project_root);
    let colors = painter.enabled();
    let hl = crate::paint::Highlighter::new(db);
    let fqn_part = desc
        .kind
        .canonical_fqn()
        .map(|f| format!("  ({})", painter.fqn(f, definition_kind)))
        .unwrap_or_default();
    let implements_part = desc
        .kind
        .implements()
        .map(|head| {
            format!(
                "  ({})",
                painter.fqn(&format!("implements {head}"), definition_kind)
            )
        })
        .unwrap_or_default();
    let name_display = painter.fqn(&desc.name, definition_kind);
    let loc = painter.location(
        file_path,
        &rel_path.display().to_string(),
        &format!("{start_line}-{end_line}"),
    );

    writeln!(
        w,
        "{} {name_display}{fqn_part}{implements_part}  {loc}",
        painter.keyword(kind_str)
    )?;

    let mut lines_used = ITEM_HEADER_COST;
    if let Some(effects) = &desc.effects {
        writeln!(w, "{} {effects}", painter.dim("effects:"))?;
        lines_used += 1;
    }

    let is_local = matches!(desc.kind, baml_ide::SymbolKind::Local { .. });
    let interface = match &desc.kind {
        baml_ide::SymbolKind::Interface {
            members,
            implementations,
            ..
        } => Some((members.as_slice(), implementations.as_slice())),
        _ => None,
    };
    let body_lines: Vec<&str> = desc.full_body.lines().collect();
    let highlighted_body =
        (colors && interface.is_none()).then(|| hl.range(desc.file, desc.item_range));
    let highlighted_body_lines = highlighted_body.as_deref().map(trim_blank_edge_lines);
    let body_line_count = if let Some((members, _)) = interface {
        interface_full_line_count(desc, members)
    } else {
        highlighted_body_lines
            .as_ref()
            .map_or(body_lines.len(), Vec::len)
    };
    let full_output_budget = minimum_full_output_budget(desc, body_line_count, is_local);

    if let Some((members, implementations)) = interface {
        writeln!(w)?;
        let available_for_body = budget.saturating_sub(lines_used);
        lines_used += write_interface_body(
            w,
            painter,
            desc,
            members,
            implementations,
            available_for_body,
            full_output_budget,
        )?;
    } else if !is_local {
        writeln!(w)?;
        let available_for_body = budget.saturating_sub(lines_used);

        if let Some(lines) = highlighted_body_lines.as_deref() {
            lines_used += write_highlighted_body(w, lines, available_for_body, full_output_budget)?;
        } else {
            let was_truncated = body_lines.len() > available_for_body;
            let shown_body_lines;
            if body_lines.len() <= available_for_body {
                for line in &body_lines {
                    writeln!(w, "{line}")?;
                }
                shown_body_lines = body_lines.len();
                lines_used += shown_body_lines;
            } else if available_for_body >= 5 {
                let truncated = truncate_body(&body_lines, available_for_body);
                for line in &truncated {
                    writeln!(w, "{line}")?;
                }
                shown_body_lines = truncated.len();
                lines_used += shown_body_lines;
            } else {
                let elided_text = shape_with_elision(&desc.shape, &desc.full_body);
                let elided_lines: Vec<&str> = elided_text.lines().collect();
                for line in &elided_lines {
                    writeln!(w, "{line}")?;
                }
                shown_body_lines = elided_lines.len();
                lines_used += shown_body_lines;
            }
            if was_truncated {
                writeln!(w)?;
                writeln!(
                    w,
                    "[INFO] showing {shown} of {total} lines; use `--limit {needed}` for full output",
                    shown = shown_body_lines,
                    total = body_lines.len(),
                    needed = full_output_budget,
                )?;
                lines_used += 2;
            }
        }
    }

    let mut render_budget =
        RenderBudget::new(budget.saturating_sub(lines_used), full_output_budget);

    if let baml_ide::SymbolKind::ConcreteType {
        instance_methods,
        static_methods,
        ..
    } = &desc.kind
    {
        write_method_section(
            w,
            db,
            painter,
            project_root,
            "methods",
            instance_methods,
            &mut render_budget,
        )?;
        write_method_section(
            w,
            db,
            painter,
            project_root,
            "static_methods",
            static_methods,
            &mut render_budget,
        )?;
    }

    if let Some(c) = desc.kind.container() {
        writeln!(w)?;
        writeln!(w, "container:")?;
        let c_abs = db.file_location(c.file);
        let c_path = relative_path(c_abs, project_root);
        let c_line = line_number_at_offset(c.file.text(db), c.name_span.start().into());
        write_kind_row(
            w,
            painter,
            c.kind,
            &c.name,
            c_abs,
            &c_path.display().to_string(),
            c_line,
        )?;
        render_budget.consume(CONTAINER_SECTION_COST);
    }

    if !desc.dependencies.is_empty() {
        writeln!(w)?;
        writeln!(w, "dependencies:")?;
        render_budget.consume(SECTION_HEADER_COST);
        let mut elided = 0usize;
        for dep in &desc.dependencies {
            if !render_budget.can_start_atomic() {
                elided += 1;
                continue;
            }
            let dep_abs = db.file_location(dep.file);
            let dep_path = relative_path(dep_abs, project_root);
            let dep_line = line_number_at_offset(dep.file.text(db), dep.name_span.start().into());
            write_kind_row(
                w,
                painter,
                dep.kind,
                &dep.name,
                dep_abs,
                &dep_path.display().to_string(),
                dep_line,
            )?;
            render_budget.consume(LIST_ENTRY_COST);
        }
        write_elision_marker(w, elided, render_budget.full_output)?;
    }

    let implementations = kind_implementations(&desc.kind);
    if !implementations.is_empty() {
        writeln!(w)?;
        writeln!(w, "implementations ({}):", implementations.len())?;
        render_budget.consume(SECTION_HEADER_COST);
        let mut elided = 0usize;
        for imp in implementations {
            if !render_budget.can_start_atomic() {
                elided += impl_row_cost(imp);
                continue;
            }
            let display = styled_declaration(painter, &imp.display);
            match &imp.location {
                Some(location) => {
                    let imp_abs = db.file_location(location.file);
                    let imp_path = relative_path(imp_abs, project_root);
                    let imp_line =
                        line_number_at_offset(location.file.text(db), location.span.start().into());
                    let loc = painter.location(
                        imp_abs,
                        &imp_path.display().to_string(),
                        &imp_line.to_string(),
                    );
                    writeln!(w, "  {display}  {loc}")?;
                }
                None => writeln!(w, "  {display}")?,
            }
            render_budget.consume(LIST_ENTRY_COST);
            let bindings =
                imp.associated_types
                    .iter()
                    .map(|(name, ty)| format!("type {name} = {ty}"))
                    .chain(imp.field_links.iter().map(|(iface_field, class_field)| {
                        format!("{iface_field} as {class_field}")
                    }));
            for binding in bindings {
                if !render_budget.can_start_atomic() {
                    elided += LIST_ENTRY_COST;
                    continue;
                }
                writeln!(w, "    {}", styled_declaration(painter, &binding))?;
                render_budget.consume(LIST_ENTRY_COST);
            }
            for m in &imp.methods {
                let unit_cost = method_line_cost(m);
                if !render_budget.can_start_atomic() {
                    elided += unit_cost;
                    continue;
                }
                write_method_row(w, db, painter, project_root, "    ", m)?;
                render_budget.consume(unit_cost);
            }
        }
        write_elision_marker(w, elided, render_budget.full_output)?;
    }

    writeln!(w)?;
    writeln!(w, "references ({}):", desc.references.len())?;
    render_budget.consume(SECTION_HEADER_COST);
    let mut elided = 0usize;
    for r in &desc.references {
        if !render_budget.can_start_atomic() {
            elided += 1;
            continue;
        }
        let ref_abs = db.file_location(r.file);
        let ref_path = relative_path(ref_abs, project_root);
        let preview = if colors {
            let h = hl.enclosing_line(r.file, r.range);
            if h.is_empty() {
                r.line_text.trim().to_string()
            } else {
                h
            }
        } else {
            r.line_text.trim().to_string()
        };
        let loc = painter.location(
            ref_abs,
            &ref_path.display().to_string(),
            &r.line_number.to_string(),
        );
        writeln!(w, "  {loc}  {preview}")?;
        render_budget.consume(LIST_ENTRY_COST);
    }
    write_elision_marker(w, elided, render_budget.full_output)?;

    Ok(())
}

fn interface_full_line_count(
    desc: &SymbolDescription,
    members: &[baml_ide::InterfaceMember],
) -> usize {
    let doc_lines = doc_line_count(desc.docstring.as_deref());
    let facets: usize = members
        .iter()
        .map(|member| doc_line_count(member.docstring.as_deref()) + member_body_extra_lines(member))
        .sum();
    doc_lines + interface_skeleton_lines(desc, members) + facets
}

fn interface_skeleton_lines(
    desc: &SymbolDescription,
    members: &[baml_ide::InterfaceMember],
) -> usize {
    if members.is_empty() {
        desc.shape.lines().count()
    } else {
        2 + members.len()
    }
}

fn doc_line_count(docstring: Option<&str>) -> usize {
    docstring.map_or(0, |doc| doc.lines().count())
}

fn member_body_extra_lines(member: &baml_ide::InterfaceMember) -> usize {
    member
        .body
        .as_deref()
        .map_or(0, |body| body.lines().count().saturating_sub(1))
}

fn styled_declaration(painter: &crate::paint::Painter, declaration: &str) -> String {
    let styled = painter.fragment(&format!("{declaration} {{}}"));
    match styled.strip_suffix(" {}") {
        Some(bare) => bare.to_string(),
        None => styled,
    }
}

fn interface_higher_section_cost(
    desc: &SymbolDescription,
    implementations: &[baml_ide::ImplRow],
) -> usize {
    let mut cost = 0;
    if !desc.dependencies.is_empty() {
        cost += SECTION_HEADER_COST + desc.dependencies.len() * LIST_ENTRY_COST;
    }
    if !implementations.is_empty() {
        cost += SECTION_HEADER_COST + implementations.iter().map(impl_row_cost).sum::<usize>();
    }
    cost
}

fn write_interface_body(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    desc: &SymbolDescription,
    members: &[baml_ide::InterfaceMember],
    implementations: &[baml_ide::ImplRow],
    available: usize,
    full_output_budget: usize,
) -> std::io::Result<usize> {
    let mut remaining = available.saturating_sub(interface_skeleton_lines(desc, members));
    let admit = |cost: usize, remaining: &mut usize| -> bool {
        if cost == 0 {
            return true;
        }
        if *remaining == 0 {
            return false;
        }
        *remaining = remaining.saturating_sub(cost);
        true
    };
    let item_doc_admitted = admit(doc_line_count(desc.docstring.as_deref()), &mut remaining);
    let docs_admitted: Vec<bool> = members
        .iter()
        .map(|member| admit(doc_line_count(member.docstring.as_deref()), &mut remaining))
        .collect();
    let mut body_budget =
        remaining.saturating_sub(interface_higher_section_cost(desc, implementations));
    let bodies_admitted: Vec<bool> = members
        .iter()
        .map(|member| {
            let cost = member_body_extra_lines(member);
            if cost <= body_budget {
                body_budget -= cost;
                true
            } else {
                false
            }
        })
        .collect();

    let mut lines: Vec<(String, bool)> = Vec::new();
    fn push_doc(lines: &mut Vec<(String, bool)>, doc: &str, indent: &str) {
        for line in doc.lines() {
            let text = if line.is_empty() {
                format!("{indent}///")
            } else {
                format!("{indent}/// {line}")
            };
            lines.push((text, false));
        }
    }

    if item_doc_admitted && let Some(doc) = desc.docstring.as_deref() {
        push_doc(&mut lines, doc, "");
    }

    if members.is_empty() {
        lines.extend(desc.shape.lines().map(|line| (line.to_string(), false)));
    } else {
        let header = desc.shape.lines().next().unwrap_or_default();
        lines.push((header.to_string(), false));
        for (i, member) in members.iter().enumerate() {
            if docs_admitted[i]
                && let Some(doc) = member.docstring.as_deref()
            {
                push_doc(&mut lines, doc, "    ");
            }
            if bodies_admitted[i]
                && let Some(body) = member.body.as_deref()
            {
                lines.extend(body.lines().map(|line| (line.to_string(), false)));
            } else if let Some(bare) = member.declaration.strip_suffix(" { ... }") {
                lines.push((format!("    {bare}"), true));
            } else {
                lines.push((format!("    {}", member.declaration), false));
            }
        }
        lines.push(("}".to_string(), false));
    }

    let classified = painter.fragment(
        &lines
            .iter()
            .map(|(text, _)| text.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    );
    debug_assert_eq!(
        classified.split('\n').count(),
        lines.len().max(1),
        "fragment styling preserves line structure"
    );
    for (styled, (_, marker)) in classified.split('\n').zip(&lines) {
        if *marker {
            writeln!(w, "{styled} {{ ... }}")?;
        } else {
            writeln!(w, "{styled}")?;
        }
    }
    let mut printed = lines.len();

    let total = interface_full_line_count(desc, members);
    if printed < total {
        writeln!(w)?;
        writeln!(
            w,
            "[INFO] showing {printed} of {total} lines; use `--limit {full_output_budget}` for full output",
        )?;
        printed += 2;
    }
    Ok(printed)
}

fn write_highlighted_body(
    w: &mut impl std::io::Write,
    lines: &[&str],
    available_for_body: usize,
    full_output_budget: usize,
) -> std::io::Result<usize> {
    if lines.len() <= available_for_body {
        for line in lines {
            writeln!(w, "{line}")?;
        }
        return Ok(lines.len());
    }

    let window = available_for_body.saturating_sub(1);
    let head = window.div_ceil(2);
    let tail = window - head;
    for line in &lines[..head] {
        writeln!(w, "{line}")?;
    }
    writeln!(w, "  [... skipped {} lines ...]", lines.len() - head - tail)?;
    for line in &lines[lines.len() - tail..] {
        writeln!(w, "{line}")?;
    }
    writeln!(w)?;
    writeln!(
        w,
        "[INFO] showing {} of {} lines; use `--limit {}` for full output",
        head + tail + 1,
        lines.len(),
        full_output_budget,
    )?;
    Ok(head + tail + 3)
}

fn trim_blank_edge_lines(text: &str) -> Vec<&str> {
    let all: Vec<&str> = text.lines().collect();
    let first = all
        .iter()
        .position(|line| !line.trim().is_empty())
        .unwrap_or(0);
    let last = all
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .map_or(first, |end| end + 1);
    all[first..last].to_vec()
}

#[derive(Default)]
struct BudgetRequirement {
    consumed: usize,
    minimum: usize,
}

struct RenderBudget {
    remaining: usize,
    full_output: usize,
}

impl RenderBudget {
    fn new(remaining: usize, full_output: usize) -> Self {
        Self {
            remaining,
            full_output,
        }
    }

    fn consume(&mut self, cost: usize) {
        self.remaining = self.remaining.saturating_sub(cost);
    }

    fn can_start_atomic(&self) -> bool {
        self.remaining > 0
    }
}

impl BudgetRequirement {
    fn add_soft_overhead(&mut self, cost: usize) {
        self.consumed = self.consumed.saturating_add(cost);
    }

    fn add_required(&mut self, cost: usize) {
        self.add_soft_overhead(cost);
        self.minimum = self.minimum.max(self.consumed);
    }

    fn add_atomic(&mut self, cost: usize) {
        debug_assert!(cost > 0);
        self.minimum = self.minimum.max(self.consumed.saturating_add(1));
        self.add_soft_overhead(cost);
    }
}

fn minimum_full_output_budget(
    desc: &SymbolDescription,
    body_line_count: usize,
    is_local: bool,
) -> usize {
    let mut required = BudgetRequirement::default();
    let header = ITEM_HEADER_COST + usize::from(desc.effects.is_some());

    if is_local {
        required.add_soft_overhead(header);
    } else {
        required.add_required(header.saturating_add(body_line_count));
    }

    if let baml_ide::SymbolKind::ConcreteType {
        instance_methods,
        static_methods,
        ..
    } = &desc.kind
    {
        add_method_budget(&mut required, instance_methods);
        add_method_budget(&mut required, static_methods);
    }

    if desc.kind.container().is_some() {
        required.add_soft_overhead(CONTAINER_SECTION_COST);
    }

    if !desc.dependencies.is_empty() {
        required.add_soft_overhead(SECTION_HEADER_COST);
        for _ in &desc.dependencies {
            required.add_atomic(LIST_ENTRY_COST);
        }
    }

    let implementations = kind_implementations(&desc.kind);
    if !implementations.is_empty() {
        required.add_soft_overhead(SECTION_HEADER_COST);
        for imp in implementations {
            required.add_atomic(LIST_ENTRY_COST);
            for _ in 0..imp.associated_types.len() + imp.field_links.len() {
                required.add_atomic(LIST_ENTRY_COST);
            }
            for method in &imp.methods {
                required.add_atomic(method_line_cost(method));
            }
        }
    }

    required.add_soft_overhead(SECTION_HEADER_COST);
    for _ in &desc.references {
        required.add_atomic(LIST_ENTRY_COST);
    }

    required.minimum
}

fn kind_implementations(kind: &baml_ide::SymbolKind) -> &[baml_ide::ImplRow] {
    match kind {
        baml_ide::SymbolKind::Interface {
            implementations, ..
        }
        | baml_ide::SymbolKind::ConcreteType {
            implementations, ..
        } => implementations,
        baml_ide::SymbolKind::Item { .. }
        | baml_ide::SymbolKind::Member { .. }
        | baml_ide::SymbolKind::Local { .. } => &[],
    }
}

fn add_method_budget(required: &mut BudgetRequirement, methods: &[describe::MethodRef]) {
    if !methods.is_empty() {
        required.add_soft_overhead(SECTION_HEADER_COST);
        for method in methods {
            required.add_atomic(method_line_cost(method));
        }
    }
}

fn method_line_cost(method: &describe::MethodRef) -> usize {
    1 + usize::from(method.docstring.is_some())
}

fn impl_row_cost(imp: &describe::ImplRow) -> usize {
    LIST_ENTRY_COST
        + (imp.associated_types.len() + imp.field_links.len()) * LIST_ENTRY_COST
        + imp.methods.iter().map(method_line_cost).sum::<usize>()
}

fn write_elision_marker(
    w: &mut impl std::io::Write,
    elided: usize,
    full_output_budget: usize,
) -> std::io::Result<()> {
    if elided > 0 {
        writeln!(
            w,
            "  \u{2026} {elided} more lines (re-run with a higher `--limit` to see more; use `--limit {full_output_budget}` for full output)"
        )?;
    }
    Ok(())
}

pub(crate) fn definition_line_range(
    text: &str,
    start_off: usize,
    end_off: usize,
) -> (usize, usize) {
    let end_off = end_off.min(text.len());
    let span = text.get(start_off..end_off).unwrap_or("");

    let mut real_start = start_off;
    let mut cursor = start_off;
    for chunk in span.split_inclusive('\n') {
        let trimmed = chunk.trim_start();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            cursor += chunk.len();
            real_start = cursor;
        } else {
            real_start = cursor;
            break;
        }
    }

    let bytes = text.as_bytes();
    let mut real_end = end_off.saturating_sub(1);
    while real_end > real_start && bytes[real_end].is_ascii_whitespace() {
        real_end -= 1;
    }
    real_end = real_end.max(real_start);

    (
        line_number_at_offset(text, real_start),
        line_number_at_offset(text, real_end),
    )
}

fn write_method_section(
    w: &mut impl std::io::Write,
    db: &ProjectDatabase,
    painter: &crate::paint::Painter,
    project_root: &std::path::Path,
    label: &str,
    methods: &[describe::MethodRef],
    budget: &mut RenderBudget,
) -> std::io::Result<()> {
    if methods.is_empty() {
        return Ok(());
    }
    writeln!(w)?;
    writeln!(w, "{label}:")?;
    budget.consume(SECTION_HEADER_COST);
    let mut elided_lines = 0usize;
    for m in methods {
        let unit_cost = method_line_cost(m);
        if !budget.can_start_atomic() {
            elided_lines += unit_cost;
            continue;
        }
        write_method_row(w, db, painter, project_root, "  ", m)?;
        budget.consume(unit_cost);
    }
    write_elision_marker(w, elided_lines, budget.full_output)?;
    Ok(())
}

fn write_method_row(
    w: &mut impl std::io::Write,
    db: &ProjectDatabase,
    painter: &crate::paint::Painter,
    project_root: &std::path::Path,
    indent: &str,
    m: &describe::MethodRef,
) -> std::io::Result<()> {
    if let Some(doc) = &m.docstring {
        let doc_line = painter.fragment(&format!("/// {doc}"));
        writeln!(w, "{indent}{doc_line}")?;
    }
    let sig = styled_declaration(painter, &m.signature);
    match &m.location {
        Some(location) => {
            let text = location.file.text(db);
            let (start, end) = definition_line_range(
                text,
                location.item_range.start().into(),
                location.item_range.end().into(),
            );
            let m_abs = db.file_location(location.file);
            let m_path = relative_path(m_abs, project_root);
            let loc = painter.location(
                m_abs,
                &m_path.display().to_string(),
                &format!("{start}-{end}"),
            );
            writeln!(w, "{indent}{sig}  {loc}")
        }
        None => writeln!(w, "{indent}{sig}"),
    }
}

pub fn write_listing(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    entries: &[baml_ide::ListingEntry],
    project_root: &std::path::Path,
) -> std::io::Result<()> {
    for entry in entries {
        let abs = std::path::Path::new(&entry.file_path);
        let rel = relative_path(abs, project_root);
        let loc = painter.location(abs, &rel.display().to_string(), &entry.line.to_string());
        write_symbol_row(w, painter, "", entry.kind, &entry.fqn(), &loc)?;
    }
    Ok(())
}

fn write_symbol_row(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    indent: &str,
    kind: baml_ide::DefinitionKind,
    name: &str,
    location: &str,
) -> std::io::Result<()> {
    writeln!(
        w,
        "{indent}{} {} {location}",
        painter.kind_label(kind, 16),
        painter.name_padded(name, kind, 32),
    )
}

fn write_kind_row(
    w: &mut impl std::io::Write,
    painter: &crate::paint::Painter,
    kind: baml_ide::DefinitionKind,
    name: &str,
    abs_path: &std::path::Path,
    rel_display: &str,
    line: usize,
) -> std::io::Result<()> {
    let loc = painter.location(abs_path, rel_display, &line.to_string());
    write_symbol_row(w, painter, "  ", kind, name, &loc)
}

fn listing_to_json(
    entries: &[baml_ide::ListingEntry],
    project_root: &std::path::Path,
) -> Vec<serde_json::Value> {
    entries
        .iter()
        .map(|entry| {
            let rel = relative_path(std::path::Path::new(&entry.file_path), project_root);
            serde_json::json!({
                "kind": entry.kind.as_str(),
                "name": entry.fqn(),
                "file": rel.to_string_lossy(),
                "line": entry.line,
            })
        })
        .collect()
}

pub fn shape_with_elision(shape: &str, full_body: &str) -> String {
    let has_block = full_body.contains('{');
    let shape_already_has_block = shape.contains('{');
    if has_block && !shape_already_has_block {
        format!("{shape} {{ ... }}")
    } else {
        shape.to_string()
    }
}

pub fn truncate_body(body_lines: &[&str], available_lines: usize) -> Vec<String> {
    if body_lines.len() <= available_lines {
        return body_lines.iter().map(|s| s.to_string()).collect();
    }

    let mut annotated_ranges: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < body_lines.len() {
        if body_lines[i].trim().starts_with("//#") {
            let start = i;
            i += 1;
            while i < body_lines.len() {
                let trimmed = body_lines[i].trim();
                if trimmed.is_empty() || trimmed.starts_with("//#") {
                    break;
                }
                i += 1;
            }
            annotated_ranges.push((start, i));
        } else {
            i += 1;
        }
    }

    let annotated_line_count: usize = annotated_ranges
        .iter()
        .map(|(start, end)| end - start)
        .sum();

    let skip_line_reserve = 2;
    let header_reserve = 1;
    let remaining_for_content = available_lines
        .saturating_sub(header_reserve)
        .saturating_sub(skip_line_reserve)
        .saturating_sub(annotated_line_count);

    let head_lines_count = remaining_for_content / 2;
    let tail_lines_count = remaining_for_content.saturating_sub(head_lines_count);

    let mut included: std::collections::HashSet<usize> = std::collections::HashSet::new();

    included.insert(0);

    for idx in 1..(1 + head_lines_count).min(body_lines.len()) {
        included.insert(idx);
    }

    let tail_start = body_lines.len().saturating_sub(tail_lines_count);
    for idx in tail_start..body_lines.len() {
        included.insert(idx);
    }

    for (start, end) in &annotated_ranges {
        for idx in *start..*end {
            included.insert(idx);
        }
    }

    let mut result = Vec::new();
    let mut last_included: Option<usize> = None;

    for (idx, line) in body_lines.iter().enumerate() {
        if included.contains(&idx) {
            if let Some(last) = last_included {
                let skipped = idx - last - 1;
                if skipped > 0 {
                    let indent = line.len() - line.trim_start().len();
                    let indent_str: String = line.chars().take(indent).collect();
                    result.push(format!("{}[... skipped {} lines ...]", indent_str, skipped));
                }
            }
            result.push(line.to_string());
            last_included = Some(idx);
        }
    }

    result
}

fn budget_body(desc: &SymbolDescription, budget: usize) -> String {
    let body_lines: Vec<&str> = desc.full_body.lines().collect();

    if body_lines.len() <= budget {
        desc.full_body.clone()
    } else if budget >= 5 {
        truncate_body(&body_lines, budget).join("\n")
    } else {
        shape_with_elision(&desc.shape, &desc.full_body)
    }
}

fn method_json(
    db: &ProjectDatabase,
    project_root: &std::path::Path,
    methods: &[baml_ide::MethodRef],
) -> Vec<serde_json::Value> {
    methods
        .iter()
        .map(|method| {
            let site = method.location.as_ref().map(|location| {
                let path = relative_path(db.file_location(location.file), project_root);
                let text = location.file.text(db);
                (
                    path.to_string_lossy().into_owned(),
                    line_number_at_offset(text, location.item_range.start().into()),
                    line_number_at_offset(text, location.item_range.end().into()),
                )
            });
            serde_json::json!({
                "name": method.name,
                "signature": method.signature,
                "docstring": method.docstring,
                "file": site.as_ref().map(|(path, _, _)| path.clone()),
                "line_start": site.as_ref().map(|(_, start, _)| *start),
                "line_end": site.as_ref().map(|(_, _, end)| *end),
            })
        })
        .collect()
}

fn description_to_json(
    db: &ProjectDatabase,
    desc: &SymbolDescription,
    budget: usize,
    project_root: &std::path::Path,
) -> serde_json::Value {
    let file_path = relative_path(db.file_location(desc.file), project_root);
    let body = budget_body(desc, budget);
    let (instance_methods, static_methods): (&[baml_ide::MethodRef], &[baml_ide::MethodRef]) =
        match &desc.kind {
            baml_ide::SymbolKind::ConcreteType {
                instance_methods,
                static_methods,
                ..
            } => (instance_methods, static_methods),
            _ => (&[], &[]),
        };
    let interface_members: &[baml_ide::InterfaceMember] = match &desc.kind {
        baml_ide::SymbolKind::Interface { members, .. } => members,
        _ => &[],
    };
    let implementations = kind_implementations(&desc.kind);
    serde_json::json!({
        "name": desc.name,
        "kind": desc.kind.definition_kind().as_str(),
        "file": file_path.to_string_lossy(),
        "line": line_number_at_offset(desc.file.text(db), desc.name_span.start().into()),
        "shape": desc.shape,
        "body": body,
        "docstring": desc.docstring,
        "resolved_type": desc.resolved_type,
        "effects": desc.effects,
        "dependencies": desc.dependencies.iter().map(|dep| {
            let dep_path = relative_path(db.file_location(dep.file), project_root);
            serde_json::json!({
                "name": dep.name,
                "kind": dep.kind.as_str(),
                "file": dep_path.to_string_lossy(),
                "line": line_number_at_offset(dep.file.text(db), dep.name_span.start().into()),
            })
        }).collect::<Vec<_>>(),
        "references": desc.references.iter().map(|reference| {
            let ref_path = relative_path(db.file_location(reference.file), project_root);
            serde_json::json!({
                "file": ref_path.to_string_lossy(),
                "line": reference.line_number,
                "text": reference.line_text.trim(),
            })
        }).collect::<Vec<_>>(),
        "instance_methods": method_json(db, project_root, instance_methods),
        "static_methods": method_json(db, project_root, static_methods),
        "interface_members": interface_members.iter().map(|member| {
            let path = relative_path(db.file_location(member.file), project_root);
            let text = member.file.text(db);
            serde_json::json!({
                "category": member.category,
                "name": member.name,
                "declaration": member.declaration,
                "docstring": member.docstring,
                "body": member.body,
                "file": path.to_string_lossy(),
                "line_start": line_number_at_offset(text, member.item_range.start().into()),
                "line_end": line_number_at_offset(text, member.item_range.end().into()),
            })
        }).collect::<Vec<_>>(),
        "implementations": implementations.iter().map(|imp| {
            let site = imp.location.as_ref().map(|location| {
                let path = relative_path(db.file_location(location.file), project_root);
                (
                    path.to_string_lossy().into_owned(),
                    line_number_at_offset(location.file.text(db), location.span.start().into()),
                )
            });
            serde_json::json!({
                "display": imp.display,
                "file": site.as_ref().map(|(path, _)| path.clone()),
                "line": site.as_ref().map(|(_, line)| *line),
                "associated_types": imp.associated_types.iter().map(|(name, ty)| {
                    serde_json::json!({ "name": name, "type": ty })
                }).collect::<Vec<_>>(),
                "field_links": imp.field_links.iter().map(|(iface_field, class_field)| {
                    serde_json::json!({ "interface_field": iface_field, "class_field": class_field })
                }).collect::<Vec<_>>(),
                "methods": method_json(db, project_root, &imp.methods),
            })
        }).collect::<Vec<_>>(),
        "implements": desc.kind.implements(),
        "container": desc.kind.container().map(|container| {
            let path = relative_path(db.file_location(container.file), project_root);
            serde_json::json!({
                "name": container.name,
                "kind": container.kind.as_str(),
                "file": path.to_string_lossy(),
                "line": line_number_at_offset(container.file.text(db), container.name_span.start().into()),
            })
        }),
    })
}
