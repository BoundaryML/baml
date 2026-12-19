use std::collections::HashMap;

use anyhow::Result;
use bex_engine::{BexExternalValue, RuntimeTy, UserFunctionInfo};
use clap::{
    Arg, ArgMatches, Command,
    builder::{PossibleValuesParser, styling},
};

use crate::{
    auto_cli::{is_auto_cli_primitive, parse_cli_value},
    envelope::TargetEntry,
};

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

pub const CLAP_STYLING: styling::Styles = {
    use clap::builder::styling::{AnsiColor, Color, Effects, RgbColor, Style, Styles};
    const ACCENT: Color = Color::Rgb(RgbColor(0xA8, 0x55, 0xF7));
    const PLACEHOLDER: Color = Color::Ansi(AnsiColor::Magenta);
    Styles::styled()
        .header(Style::new().fg_color(Some(ACCENT)).effects(Effects::BOLD))
        .usage(Style::new().fg_color(Some(ACCENT)).effects(Effects::BOLD))
        .literal(Style::new().effects(Effects::BOLD))
        .placeholder(Style::new().fg_color(Some(PLACEHOLDER)))
        .error(
            Style::new()
                .fg_color(Some(Color::Ansi(AnsiColor::Red)))
                .effects(Effects::BOLD),
        )
        .valid(
            Style::new()
                .fg_color(Some(Color::Ansi(AnsiColor::Green)))
                .effects(Effects::BOLD),
        )
        .invalid(
            Style::new()
                .fg_color(Some(Color::Ansi(AnsiColor::Yellow)))
                .effects(Effects::BOLD),
        )
};

#[derive(Debug, Default)]
pub struct ParsedTargetArgs {
    pub cli_values: HashMap<String, BexExternalValue>,
    pub json_source: Option<String>,
    pub output_format: Option<crate::OutputFormat>,
}

pub fn parse_target_argv(
    bin_name: &str,
    function_name: &str,
    func_info: &UserFunctionInfo,
    tokens: &[String],
) -> Result<ParsedTargetArgs, clap::Error> {
    let cmd = build_target_command(bin_name, function_name, func_info);

    let argv: Vec<String> = std::iter::once(bin_name.to_string())
        .chain(tokens.iter().cloned())
        .collect();
    let matches = cmd.try_get_matches_from(argv)?;

    let cli_values = extract_cli_values(func_info, &matches).map_err(|(name, err)| {
        clap::Error::raw(
            clap::error::ErrorKind::ValueValidation,
            format!("invalid value for `--{name}`: {err}\n"),
        )
        .with_cmd(&build_target_command(bin_name, function_name, func_info))
    })?;
    let json_source = matches.get_one::<String>("json-args").cloned();

    Ok(ParsedTargetArgs {
        cli_values,
        json_source,
        output_format: matches.get_one("output-format").copied(),
    })
}

pub fn parse_multi_target_argv(
    bin_name: &str,
    targets: &[TargetEntry],
    lookups: &HashMap<String, UserFunctionInfo>,
    tokens: &[String],
) -> Result<(String, ParsedTargetArgs), clap::Error> {
    let cmd = build_multi_target_command(bin_name, targets, lookups);

    let argv: Vec<String> = std::iter::once(bin_name.to_string())
        .chain(tokens.iter().cloned())
        .collect();
    let matches = cmd.try_get_matches_from(argv)?;

    let (sub_name, sub_matches) = matches.subcommand().ok_or_else(|| {
        clap::Error::raw(
            clap::error::ErrorKind::MissingSubcommand,
            "no subcommand specified\n",
        )
    })?;

    let entry = targets
        .iter()
        .find(|t| t.subcommand_name == sub_name)
        .expect("clap matched a subcommand that wasn't registered");
    let info = lookups
        .get(&entry.qualified_name)
        .expect("lookups missing entry for registered subcommand");

    let cli_values = extract_cli_values(info, sub_matches).map_err(|(name, err)| {
        clap::Error::raw(
            clap::error::ErrorKind::ValueValidation,
            format!("invalid value for `--{name}`: {err}\n"),
        )
        .with_cmd(&build_multi_target_command(bin_name, targets, lookups))
    })?;
    let json_source = sub_matches.get_one::<String>("json-args").cloned();

    Ok((
        entry.qualified_name.clone(),
        ParsedTargetArgs {
            cli_values,
            json_source,
            output_format: sub_matches.get_one("output-format").copied(),
        },
    ))
}

fn extract_cli_values(
    func_info: &UserFunctionInfo,
    matches: &ArgMatches,
) -> Result<HashMap<String, BexExternalValue>, (String, String)> {
    let mut cli_values = HashMap::new();
    for (name, ty) in func_info
        .param_names
        .iter()
        .zip(func_info.param_types.iter())
    {
        if !is_auto_cli_primitive(ty) {
            continue;
        }
        let Some(raw) = matches.get_one::<String>(name) else {
            continue;
        };
        let value = parse_cli_value(raw, ty).map_err(|e| (name.clone(), format!("{e}")))?;
        cli_values.insert(name.clone(), value);
    }
    Ok(cli_values)
}

fn build_target_command(
    bin_name: &str,
    function_name: &str,
    func_info: &UserFunctionInfo,
) -> Command {
    let display = function_name.strip_prefix("user.").unwrap_or(function_name);
    build_target_command_with_name(bin_name, display, func_info).styles(CLAP_STYLING)
}

fn build_target_command_with_name(
    cmd_name: &str,
    display_name: &str,
    func_info: &UserFunctionInfo,
) -> Command {
    let about = function_signature(display_name, func_info);

    let mut cmd = Command::new(leak(cmd_name.to_string()))
        .about(about)
        .disable_help_subcommand(true)
        .disable_version_flag(true);

    for (idx, (name, ty)) in func_info
        .param_names
        .iter()
        .zip(func_info.param_types.iter())
        .enumerate()
    {
        if !is_auto_cli_primitive(ty) {
            continue;
        }
        let has_default = func_info
            .param_has_default
            .get(idx)
            .copied()
            .unwrap_or(false);
        let name_static: &'static str = leak(name.clone());
        let value_name: &'static str = leak(ty.to_string());
        let mut arg = Arg::new(name_static)
            .long(name_static)
            .value_name(value_name);
        if !has_default {
            arg = arg.required_unless_present("json-args");
        } else {
            arg = arg.help("[optional]");
        }
        match ty {
            RuntimeTy::Bool => {
                arg = arg.value_parser(PossibleValuesParser::new(["true", "false"]));
            }
            RuntimeTy::Null => {
                arg = arg.value_parser(PossibleValuesParser::new(["null"]));
            }
            _ => {}
        }
        cmd = cmd.arg(arg);
    }

    cmd = cmd.arg(
        Arg::new("json-args")
            .long("json-args")
            .value_name("SOURCE")
            .required(false)
            .help(
                "Pass arguments as JSON (inline string, `@path/to/file`, or `-` for stdin). \
                 Required for class/list/map/union parameters.",
            ),
    );

    cmd = cmd.arg(
        Arg::new("output-format")
            .long("output-format")
            .value_name("FORMAT")
            .value_parser(clap::value_parser!(crate::OutputFormat))
            .help("Format the returned value [default: text]"),
    );

    if let Some(after_help) = json_only_params_block(func_info) {
        cmd = cmd.after_help(after_help);
    }

    cmd
}

fn build_multi_target_command(
    bin_name: &str,
    targets: &[TargetEntry],
    lookups: &HashMap<String, UserFunctionInfo>,
) -> Command {
    let mut root = Command::new(leak(bin_name.to_string()))
        .styles(CLAP_STYLING)
        .disable_version_flag(true)
        .subcommand_required(true)
        .arg_required_else_help(true);

    for entry in targets {
        let info = lookups
            .get(&entry.qualified_name)
            .expect("lookups must include every registered target");
        let sub = build_target_command_with_name(&entry.subcommand_name, &entry.display_name, info);
        root = root.subcommand(sub);
    }
    root
}

fn function_signature(display: &str, func_info: &UserFunctionInfo) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    write!(out, "function {display}(").unwrap();
    let mut first = true;
    for (idx, (name, ty)) in func_info
        .param_names
        .iter()
        .zip(func_info.param_types.iter())
        .enumerate()
    {
        if !first {
            out.push_str(", ");
        }
        first = false;
        if func_info
            .param_has_default
            .get(idx)
            .copied()
            .unwrap_or(false)
        {
            write!(out, "{name}: {ty} [optional]").unwrap();
        } else {
            write!(out, "{name}: {ty}").unwrap();
        }
    }
    write!(out, ") -> {}", func_info.return_type).unwrap();
    out
}

fn json_only_params_block(func_info: &UserFunctionInfo) -> Option<String> {
    use std::fmt::Write as _;
    let json_only: Vec<(&String, &RuntimeTy, bool)> = func_info
        .param_names
        .iter()
        .zip(func_info.param_types.iter())
        .enumerate()
        .filter(|(_, (_, ty))| !is_auto_cli_primitive(ty))
        .map(|(idx, (n, t))| {
            (
                n,
                t,
                func_info
                    .param_has_default
                    .get(idx)
                    .copied()
                    .unwrap_or(false),
            )
        })
        .collect();
    if json_only.is_empty() {
        return None;
    }
    let mut out = String::new();
    out.push_str("JSON-only parameters (pass via --json-args):\n");
    for (name, ty, has_default) in json_only {
        if has_default {
            writeln!(out, "  {name}: {ty} [optional]").unwrap();
        } else {
            writeln!(out, "  {name}: {ty}").unwrap();
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use baml_type::TypeName;
    use bex_engine::UserFunctionInfo;
    use bex_vm_types::types::FunctionOrigin;

    use super::*;

    fn ty_string() -> RuntimeTy {
        RuntimeTy::String
    }
    fn ty_int() -> RuntimeTy {
        RuntimeTy::Int
    }
    fn ty_bool() -> RuntimeTy {
        RuntimeTy::Bool
    }
    fn ty_class(name: &str) -> RuntimeTy {
        RuntimeTy::Class(TypeName::local(name.into()), Box::new([]))
    }

    fn func_info(
        names: &[&str],
        types: Vec<RuntimeTy>,
        defaults: Vec<bool>,
        ret: RuntimeTy,
    ) -> UserFunctionInfo {
        let display_param_types = types.iter().map(ToString::to_string).collect();
        let display_return_type = ret.to_string();
        UserFunctionInfo {
            qualified_name: "user.Test".into(),
            display_name: "Test".into(),
            origin: FunctionOrigin::UserDefined,
            param_names: names.iter().map(ToString::to_string).collect(),
            param_types: types,
            param_has_default: defaults,
            return_type: ret,
            display_type_params: Vec::new(),
            display_param_types,
            display_return_type,
            source_file: String::new(),
            is_llm: false,
        }
    }

    #[test]
    fn parse_target_argv_primitive_flags() {
        let info = func_info(
            &["text", "n"],
            vec![ty_string(), ty_int()],
            vec![false, false],
            ty_string(),
        );
        let parsed = parse_target_argv(
            "./Test",
            "user.Test",
            &info,
            &["--text".into(), "hi".into(), "--n".into(), "5".into()],
        )
        .unwrap();
        assert_eq!(parsed.cli_values.len(), 2);
        assert!(parsed.json_source.is_none());
    }

    #[test]
    fn parse_target_argv_json_args_only() {
        let info = func_info(&["user"], vec![ty_class("User")], vec![false], ty_string());
        let parsed = parse_target_argv(
            "./Greet",
            "user.Greet",
            &info,
            &[
                "--json-args".into(),
                r#"{"user": {"name": "Avery"}}"#.into(),
            ],
        )
        .unwrap();
        assert!(parsed.cli_values.is_empty());
        assert_eq!(
            parsed.json_source.as_deref(),
            Some(r#"{"user": {"name": "Avery"}}"#)
        );
    }

    #[test]
    fn parse_target_argv_missing_required_flag() {
        let info = func_info(&["text"], vec![ty_string()], vec![false], ty_string());
        let err = parse_target_argv("./Test", "user.Test", &info, &[]).unwrap_err();
        assert_eq!(
            err.kind(),
            clap::error::ErrorKind::MissingRequiredArgument,
            "got: {err}"
        );
    }

    #[test]
    fn parse_target_argv_unknown_flag_errors() {
        let info = func_info(&["text"], vec![ty_string()], vec![false], ty_string());
        let err = parse_target_argv("./Test", "user.Test", &info, &["--txt".into(), "hi".into()])
            .unwrap_err();
        assert!(
            matches!(
                err.kind(),
                clap::error::ErrorKind::UnknownArgument | clap::error::ErrorKind::InvalidSubcommand
            ),
            "got: {err}"
        );
    }

    #[test]
    fn parse_target_argv_bool_invalid_value() {
        let info = func_info(&["flag"], vec![ty_bool()], vec![false], ty_string());
        let err = parse_target_argv(
            "./Test",
            "user.Test",
            &info,
            &["--flag".into(), "yes".into()],
        )
        .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::InvalidValue);
    }

    #[test]
    fn parse_target_argv_rejects_positional_token() {
        let info = func_info(&["text"], vec![ty_string()], vec![false], ty_string());
        let err = parse_target_argv("./Test", "user.Test", &info, &["hello".into()]).unwrap_err();
        assert!(
            !matches!(
                err.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            ),
            "got: {err}"
        );
    }

    #[test]
    fn parse_target_argv_help_request_is_classified() {
        let info = func_info(&["text"], vec![ty_string()], vec![false], ty_string());
        let err = parse_target_argv("./Test", "user.Test", &info, &["--help".into()]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
    }

    #[test]
    fn clap_help_uses_brand_accent_and_terminal_placeholders() {
        let info = func_info(&["text"], vec![ty_string()], vec![false], ty_string());
        let mut command = build_target_command("./Test", "user.Test", &info);
        let ansi = command.render_long_help().ansi().to_string();

        assert!(
            ansi.contains("\x1b[38;2;168;85;247m"),
            "missing brand accent: {ansi:?}"
        );
        assert!(
            ansi.contains("\x1b[35m"),
            "missing terminal magenta placeholder: {ansi:?}"
        );
        assert!(
            !ansi.contains("\x1b[38;2;233;213;255m"),
            "fixed pale placeholder in: {ansi:?}"
        );
        assert!(!ansi.contains("\x1b[38;5;"), "fixed 256-color in: {ansi:?}");
    }

    #[test]
    fn parse_target_argv_defaulted_primitive_can_be_omitted() {
        let info = func_info(
            &["text", "count"],
            vec![ty_string(), ty_int()],
            vec![false, true],
            ty_string(),
        );
        let parsed = parse_target_argv(
            "./Test",
            "user.Test",
            &info,
            &["--text".into(), "hi".into()],
        )
        .expect("missing defaulted `--count` should NOT error");
        assert!(parsed.cli_values.contains_key("text"));
        assert!(
            !parsed.cli_values.contains_key("count"),
            "defaulted-and-omitted params don't appear in cli_values"
        );
    }

    #[test]
    fn parse_target_argv_defaulted_primitive_can_be_overridden() {
        let info = func_info(&["count"], vec![ty_int()], vec![true], ty_string());
        let parsed = parse_target_argv(
            "./Test",
            "user.Test",
            &info,
            &["--count".into(), "42".into()],
        )
        .unwrap();
        assert_eq!(parsed.cli_values.len(), 1);
    }

    #[test]
    fn parse_target_argv_missing_required_skips_defaulted() {
        let info = func_info(
            &["text", "count"],
            vec![ty_string(), ty_int()],
            vec![false, true],
            ty_string(),
        );
        let err = parse_target_argv("./Test", "user.Test", &info, &[]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
        let rendered = format!("{err}");
        assert!(
            rendered.contains("--text"),
            "should name `--text`; got: {rendered}"
        );
        assert!(
            !rendered.contains("--count"),
            "must NOT cite defaulted `--count` as missing; got: {rendered}"
        );
    }

    #[test]
    fn parse_target_argv_defaulted_bool_omittable() {
        let info = func_info(&["flag"], vec![ty_bool()], vec![true], ty_string());
        let parsed =
            parse_target_argv("./Test", "user.Test", &info, &[]).expect("optional bool ok");
        assert!(parsed.cli_values.is_empty());
    }

    #[test]
    fn parse_target_argv_defaulted_satisfied_by_json_args() {
        let info = func_info(&["count"], vec![ty_int()], vec![true], ty_string());
        let parsed = parse_target_argv(
            "./Test",
            "user.Test",
            &info,
            &["--json-args".into(), r#"{"count": 42}"#.into()],
        )
        .unwrap();
        assert!(parsed.cli_values.is_empty());
        assert_eq!(
            parsed.json_source.as_deref(),
            Some(r#"{"count": 42}"#),
            "json_source should carry through verbatim"
        );
    }

    #[test]
    fn parse_multi_target_argv_defaulted_param_under_subcommand_omittable() {
        let mut info = func_info(
            &["text", "count"],
            vec![ty_string(), ty_int()],
            vec![false, true],
            ty_string(),
        );
        info.qualified_name = "user.summarize".into();
        info.display_name = "summarize".into();
        let entry = TargetEntry {
            qualified_name: "user.summarize".into(),
            display_name: "summarize".into(),
            subcommand_name: "summarize".into(),
        };
        let mut lookups = HashMap::new();
        lookups.insert("user.summarize".to_string(), info);

        let (chosen, parsed) = parse_multi_target_argv(
            "./cli",
            &[entry],
            &lookups,
            &["summarize".into(), "--text".into(), "hi".into()],
        )
        .expect("defaulted `count` should be omittable");
        assert_eq!(chosen, "user.summarize");
        assert!(parsed.cli_values.contains_key("text"));
        assert!(!parsed.cli_values.contains_key("count"));
    }

    #[test]
    fn parse_multi_target_argv_missing_required_under_subcommand_names_only_required() {
        let mut info = func_info(
            &["text", "count"],
            vec![ty_string(), ty_int()],
            vec![false, true],
            ty_string(),
        );
        info.qualified_name = "user.summarize".into();
        info.display_name = "summarize".into();
        let entry = TargetEntry {
            qualified_name: "user.summarize".into(),
            display_name: "summarize".into(),
            subcommand_name: "summarize".into(),
        };
        let mut lookups = HashMap::new();
        lookups.insert("user.summarize".to_string(), info);

        let err = parse_multi_target_argv("./cli", &[entry], &lookups, &["summarize".into()])
            .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
        let rendered = format!("{err}");
        assert!(rendered.contains("--text"), "got: {rendered}");
        assert!(
            !rendered.contains("--count"),
            "defaulted param must not appear in the missing-required list; got: {rendered}"
        );
    }

    #[test]
    fn parse_target_argv_primitive_satisfied_by_json_args() {
        let info = func_info(&["ty"], vec![ty_string()], vec![false], ty_string());
        let parsed = parse_target_argv(
            "./Test",
            "user.Test",
            &info,
            &["--json-args".into(), r#"{"ty":"x"}"#.into()],
        )
        .expect("--json-args alone should satisfy primitive param");
        assert!(parsed.cli_values.is_empty());
        assert_eq!(parsed.json_source.as_deref(), Some(r#"{"ty":"x"}"#));
    }

    fn target_entry(
        qualified: &str,
        info_param_names: &[&str],
        info_param_types: Vec<RuntimeTy>,
        info_param_defaults: Vec<bool>,
    ) -> (TargetEntry, UserFunctionInfo) {
        let display = qualified.strip_prefix("user.").unwrap_or(qualified);
        let sub = display.rsplit('.').next().unwrap_or(display);
        let mut info = func_info(
            info_param_names,
            info_param_types,
            info_param_defaults,
            ty_string(),
        );
        info.qualified_name = qualified.to_string();
        info.display_name = display.to_string();
        let entry = TargetEntry {
            qualified_name: qualified.to_string(),
            display_name: display.to_string(),
            subcommand_name: sub.to_string(),
        };
        (entry, info)
    }

    fn split_targets(
        pairs: Vec<(TargetEntry, UserFunctionInfo)>,
    ) -> (Vec<TargetEntry>, HashMap<String, UserFunctionInfo>) {
        let mut entries = Vec::with_capacity(pairs.len());
        let mut lookups = HashMap::with_capacity(pairs.len());
        for (entry, info) in pairs {
            lookups.insert(info.qualified_name.clone(), info);
            entries.push(entry);
        }
        (entries, lookups)
    }

    #[test]
    fn parse_multi_target_argv_dispatches_to_subcommand() {
        let (entries, lookups) = split_targets(vec![
            target_entry("user.describe", &["ty"], vec![ty_string()], vec![false]),
            target_entry(
                "user.greet",
                &["name", "excited"],
                vec![ty_string(), ty_bool()],
                vec![false, false],
            ),
        ]);

        let (chosen, parsed) = parse_multi_target_argv(
            "./cli",
            &entries,
            &lookups,
            &[
                "greet".into(),
                "--name".into(),
                "Avery".into(),
                "--excited".into(),
                "true".into(),
            ],
        )
        .expect("greet subcommand should parse");
        assert_eq!(chosen, "user.greet");
        assert_eq!(parsed.cli_values.len(), 2);
        assert!(parsed.json_source.is_none());
    }

    #[test]
    fn parse_multi_target_argv_empty_invocation_is_not_help_request() {
        let (entries, lookups) = split_targets(vec![target_entry(
            "user.describe",
            &["ty"],
            vec![ty_string()],
            vec![false],
        )]);
        let err = parse_multi_target_argv("./cli", &entries, &lookups, &[]).unwrap_err();
        assert!(
            !matches!(err.kind(), clap::error::ErrorKind::DisplayHelp),
            "empty must not classify as a help request (would route to exit 0); got: {err}"
        );
    }

    #[test]
    fn parse_multi_target_argv_subcommand_help_is_display_help() {
        let (entries, lookups) = split_targets(vec![target_entry(
            "user.describe",
            &["ty"],
            vec![ty_string()],
            vec![false],
        )]);
        let err = parse_multi_target_argv(
            "./cli",
            &entries,
            &lookups,
            &["describe".into(), "--help".into()],
        )
        .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
    }

    #[test]
    fn parse_multi_target_argv_unknown_subcommand_errors() {
        let (entries, lookups) = split_targets(vec![target_entry(
            "user.describe",
            &["ty"],
            vec![ty_string()],
            vec![false],
        )]);
        let err =
            parse_multi_target_argv("./cli", &entries, &lookups, &["greet".into()]).unwrap_err();
        assert!(
            matches!(
                err.kind(),
                clap::error::ErrorKind::InvalidSubcommand | clap::error::ErrorKind::UnknownArgument
            ),
            "got: {err}"
        );
    }

    #[test]
    fn parse_multi_target_argv_json_args_satisfies_primitive() {
        let (entries, lookups) = split_targets(vec![target_entry(
            "user.describe",
            &["ty"],
            vec![ty_string()],
            vec![false],
        )]);
        let (chosen, parsed) = parse_multi_target_argv(
            "./cli",
            &entries,
            &lookups,
            &[
                "describe".into(),
                "--json-args".into(),
                r#"{"ty":"x"}"#.into(),
            ],
        )
        .expect("--json-args alone should satisfy `ty`");
        assert_eq!(chosen, "user.describe");
        assert!(parsed.cli_values.is_empty());
        assert_eq!(parsed.json_source.as_deref(), Some(r#"{"ty":"x"}"#));
    }

    #[test]
    fn parse_multi_target_argv_missing_required_under_subcommand() {
        let (entries, lookups) = split_targets(vec![target_entry(
            "user.describe",
            &["ty"],
            vec![ty_string()],
            vec![false],
        )]);
        let err =
            parse_multi_target_argv("./cli", &entries, &lookups, &["describe".into()]).unwrap_err();
        assert_eq!(
            err.kind(),
            clap::error::ErrorKind::MissingRequiredArgument,
            "got: {err}"
        );
    }

    #[test]
    fn parse_multi_target_argv_subcommand_flags_are_isolated() {
        let (entries, lookups) = split_targets(vec![
            target_entry("user.describe", &["ty"], vec![ty_string()], vec![false]),
            target_entry(
                "user.greet",
                &["name", "excited"],
                vec![ty_string(), ty_bool()],
                vec![false, false],
            ),
        ]);
        let err = parse_multi_target_argv(
            "./cli",
            &entries,
            &lookups,
            &["describe".into(), "--name".into(), "Avery".into()],
        )
        .unwrap_err();
        assert!(
            matches!(
                err.kind(),
                clap::error::ErrorKind::UnknownArgument | clap::error::ErrorKind::InvalidSubcommand
            ),
            "describe shouldn't accept greet's `--name`; got: {err}"
        );
    }

    #[test]
    fn parse_multi_target_argv_does_not_accept_root_json_args() {
        let (entries, lookups) = split_targets(vec![target_entry(
            "user.describe",
            &["ty"],
            vec![ty_string()],
            vec![false],
        )]);
        let err = parse_multi_target_argv(
            "./cli",
            &entries,
            &lookups,
            &[
                "--json-args".into(),
                r#"{"ty":"x"}"#.into(),
                "describe".into(),
            ],
        )
        .unwrap_err();
        assert!(
            !matches!(err.kind(), clap::error::ErrorKind::DisplayHelp),
            "root `--json-args` should be a parse error, not help; got: {err}"
        );
    }
}
