//! Pure-Rust unified launcher parser supporting Ex pipelines, macOS CLI flags,
//! hybrid flag+pipe inputs, and copied manual snippets with Unicode normalization.

use std::path::PathBuf;

use crate::descriptor::{CliOverrides, ConcatAxis, DuplicateTimePolicy};
use crate::vim_state::{ColormapId, Command, WriteTarget, parse_command_line};

/// Post-open text panel triggered when CLI inspection flags are entered in the Windows launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostOpenPanel {
    Diagnose,
    ExportToml,
    Help,
    Profiles,
}

impl PostOpenPanel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Diagnose => "diagnose",
            Self::ExportToml => "export-toml",
            Self::Help => "help",
            Self::Profiles => "profiles",
        }
    }
}

/// Structured result of parsing the Windows launcher command input box.
#[derive(Debug, Clone, Default)]
pub struct ParsedLauncherInput {
    pub overrides: CliOverrides,
    pub descriptor_path: Option<PathBuf>,
    pub extra_datasets: Vec<PathBuf>,
    pub cache_slices: Option<usize>,
    pub demo: bool,
    pub demo_points: bool,
    pub commands: Vec<Command>,
    pub post_open_panel: Option<PostOpenPanel>,
    pub summary_steps: Vec<String>,
}

/// Normalize pasted Unicode punctuation, whitespace, and optional leading `ncvi` binary tokens.
pub fn normalize_launcher_text(raw: &str) -> String {
    let cleaned_bom = raw.trim().trim_start_matches('\u{feff}');
    let mut stage1 = String::with_capacity(cleaned_bom.len());
    let mut chars = cleaned_bom.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                stage1.push(' ');
            }
            '\n' | '\t' | '\u{00a0}' | '\u{200b}' => stage1.push(' '),
            '‘' | '’' => stage1.push('\''),
            '“' | '”' => stage1.push('"'),
            '−' => stage1.push('-'),
            '—' => {
                if chars.peek().is_some_and(char::is_ascii_alphabetic) {
                    stage1.push_str("--");
                } else {
                    stage1.push('-');
                }
            }
            '–' => {
                let prev_boundary = stage1.is_empty() || stage1.ends_with(' ');
                let look: String = chars.clone().take(2).collect();
                let two_alpha = look.len() == 2 && look.chars().all(|c| c.is_ascii_alphabetic());
                if prev_boundary && two_alpha {
                    stage1.push_str("--");
                } else {
                    stage1.push('-');
                }
            }
            other => stage1.push(other),
        }
    }

    let trimmed = stage1.trim();
    strip_leading_binary_token(trimmed).trim().to_string()
}

fn strip_leading_binary_token(s: &str) -> &str {
    for prefix in ["ncvi.exe", "ncvi"] {
        if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
            let rest = &s[prefix.len()..];
            if rest.is_empty() {
                return "";
            }
            if rest.starts_with(char::is_whitespace) {
                return rest.trim_start();
            }
        }
    }
    s
}

/// Split top-level `|` segments while treating `\` inside quotes as literal (Windows path safe).
pub fn split_windows_safe_pipe_segments(input: &str) -> Vec<&str> {
    let mut segments = Vec::new();
    let mut start = 0_usize;

    while start <= input.len() {
        let rem = &input[start..];
        let mut depth = 0_usize;
        let mut quote: Option<char> = None;
        let mut split_at = None;

        for (offset, ch) in rem.char_indices() {
            if let Some(q) = quote {
                if ch == q {
                    quote = None;
                }
                continue;
            }
            match ch {
                '\'' | '"' => quote = Some(ch),
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                '|' if depth == 0 => {
                    split_at = Some(offset);
                    break;
                }
                _ => {}
            }
        }

        if let Some(offset) = split_at {
            segments.push(&rem[..offset]);
            start += offset + 1;
        } else {
            segments.push(rem);
            break;
        }
    }
    segments
}

/// Tokenize a CLI-flag segment respecting quotes without treating `\` as a quote escape.
pub fn tokenize_cli_args(seg: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut in_token = false;

    for ch in seg.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                in_token = true;
            }
            c if c.is_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            c => {
                current.push(c);
                in_token = true;
            }
        }
    }

    if quote.is_some() {
        return Err("unclosed quote in launcher options".to_string());
    }
    if in_token {
        tokens.push(current);
    }
    Ok(tokens)
}

/// Parse the launcher command input using the active platform's shell support policy.
pub fn parse_launcher_input(raw: &str) -> Result<ParsedLauncherInput, String> {
    parse_launcher_input_with_options(raw, !cfg!(target_os = "windows"))
}

/// Parse the launcher command input (Ex pipelines, CLI flags, or hybrid flag+pipe segments).
pub fn parse_launcher_input_with_options(
    raw: &str,
    allow_shell: bool,
) -> Result<ParsedLauncherInput, String> {
    let normalized = normalize_launcher_text(raw);
    if normalized.is_empty() {
        return Ok(ParsedLauncherInput::default());
    }

    let mut out = ParsedLauncherInput::default();
    for raw_seg in split_windows_safe_pipe_segments(&normalized) {
        let seg = raw_seg.trim();
        if seg.is_empty() {
            continue;
        }

        if is_cli_flag_segment(seg) {
            parse_cli_flag_segment(seg, allow_shell, &mut out)?;
        } else {
            let cmds = parse_command_line(seg).map_err(|e| e.to_string())?;
            append_validated_commands(cmds, allow_shell, &mut out)?;
        }
    }

    Ok(out)
}

/// Merge launcher command-line `CliOverrides` on top of launcher GUI control defaults.
pub fn merge_launcher_overrides(ui_base: &CliOverrides, parsed: &CliOverrides) -> CliOverrides {
    CliOverrides {
        profile: parsed.profile.clone().or_else(|| ui_base.profile.clone()),
        format: parsed.format.or(ui_base.format),
        variable: parsed.variable.clone().or_else(|| ui_base.variable.clone()),
        colormap: parsed.colormap.clone().or_else(|| ui_base.colormap.clone()),
        vmin: parsed.vmin.or(ui_base.vmin),
        vmax: parsed.vmax.or(ui_base.vmax),
        t_dim: parsed.t_dim.clone().or_else(|| ui_base.t_dim.clone()),
        z_dim: parsed.z_dim.clone().or_else(|| ui_base.z_dim.clone()),
        y_dim: parsed.y_dim.clone().or_else(|| ui_base.y_dim.clone()),
        x_dim: parsed.x_dim.clone().or_else(|| ui_base.x_dim.clone()),
        e_dim: parsed.e_dim.clone().or_else(|| ui_base.e_dim.clone()),
        griddes_file: parsed
            .griddes_file
            .clone()
            .or_else(|| ui_base.griddes_file.clone()),
        proj: parsed.proj.clone().or_else(|| ui_base.proj.clone()),
        concat_axis: parsed.concat_axis.or(ui_base.concat_axis),
        duplicate_time: parsed.duplicate_time.or(ui_base.duplicate_time),
    }
}

fn is_cli_flag_segment(seg: &str) -> bool {
    let mut chars = seg.chars();
    matches!(
        (chars.next(), chars.next()),
        (Some('-'), Some(c)) if c == '-' || c.is_ascii_alphabetic()
    )
}

fn take_flag_value<'a>(
    flag_tok: &str,
    inline_val: Option<&'a str>,
    tokens: &'a [String],
    idx: &mut usize,
) -> Result<String, String> {
    if let Some(v) = inline_val {
        if v.is_empty() {
            return Err(format!("missing value for option '{flag_tok}'"));
        }
        return Ok(v.to_string());
    }
    let next_idx = *idx + 1;
    let Some(val) = tokens.get(next_idx) else {
        return Err(format!("missing value for option '{flag_tok}'"));
    };
    *idx = next_idx;
    Ok(val.clone())
}

fn parse_cli_flag_segment(
    seg: &str,
    allow_shell: bool,
    out: &mut ParsedLauncherInput,
) -> Result<(), String> {
    let tokens = tokenize_cli_args(seg)?;
    let mut i = 0_usize;

    while i < tokens.len() {
        let tok = &tokens[i];
        if !tok.starts_with('-') || tok == "-" {
            let p = PathBuf::from(tok);
            let is_toml = p
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("toml"));
            if is_toml && out.descriptor_path.is_none() {
                out.summary_steps.push(format!("descriptor={tok}"));
                out.descriptor_path = Some(p);
            } else {
                out.summary_steps.push(format!("dataset={tok}"));
                out.extra_datasets.push(p);
            }
            i += 1;
            continue;
        }

        let (flag, inline_val) = match tok.split_once('=') {
            Some((lhs, rhs)) if tok.starts_with("--") || lhs.len() == 2 => (lhs, Some(rhs)),
            _ => (tok.as_str(), None),
        };

        match flag {
            "-p" | "--profile" => {
                let v = take_flag_value(flag, inline_val, &tokens, &mut i)?;
                out.summary_steps.push(format!("profile={v}"));
                out.overrides.profile = Some(v);
            }
            "-d" | "--descriptor" => {
                let v = take_flag_value(flag, inline_val, &tokens, &mut i)?;
                out.summary_steps.push(format!("descriptor={v}"));
                out.descriptor_path = Some(PathBuf::from(v));
            }
            "--griddes" => {
                let v = take_flag_value(flag, inline_val, &tokens, &mut i)?;
                out.summary_steps.push(format!("griddes={v}"));
                out.overrides.griddes_file = Some(PathBuf::from(v));
            }
            "--proj" => {
                let v = take_flag_value(flag, inline_val, &tokens, &mut i)?;
                out.summary_steps.push(format!("proj={v}"));
                out.overrides.proj = Some(v);
            }
            "--concat-axis" => {
                let v = take_flag_value(flag, inline_val, &tokens, &mut i)?;
                let parsed = ConcatAxis::parse(&v).ok_or_else(|| {
                    format!(
                        "invalid --concat-axis '{v}' (expected: auto, t/time, e/ensemble, buffers)"
                    )
                })?;
                out.summary_steps.push(format!("concat={v}"));
                out.overrides.concat_axis = Some(parsed);
            }
            "--buffers" => {
                out.summary_steps.push("concat=buffers".to_string());
                out.overrides.concat_axis = Some(ConcatAxis::Buffers);
            }
            "--duplicate-time" => {
                let v = take_flag_value(flag, inline_val, &tokens, &mut i)?;
                let parsed = DuplicateTimePolicy::parse(&v).ok_or_else(|| {
                    format!(
                        "invalid --duplicate-time '{v}' (expected: last, first, keep, error)"
                    )
                })?;
                out.summary_steps.push(format!("dup-time={v}"));
                out.overrides.duplicate_time = Some(parsed);
            }
            "--cache-slices" => {
                let v = take_flag_value(flag, inline_val, &tokens, &mut i)?;
                let n = v
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| format!("invalid --cache-slices '{v}' (expected positive integer)"))?;
                out.summary_steps.push(format!("cache={n}"));
                out.cache_slices = Some(n);
            }
            "-v" | "--var" => {
                let v = take_flag_value(flag, inline_val, &tokens, &mut i)?;
                out.summary_steps.push(format!("var={v}"));
                out.overrides.variable = Some(v);
            }
            "--cmap" => {
                let v = take_flag_value(flag, inline_val, &tokens, &mut i)?;
                let cmap = ColormapId::parse(&v).ok_or_else(|| {
                    format!("unknown colormap '{v}' (viridis|turbo|rdbu|plasma|gray)")
                })?;
                out.summary_steps.push(format!("cmap={}", cmap.name()));
                out.overrides.colormap = Some(cmap.name().to_string());
            }
            "-t" | "--time" => {
                let v = take_flag_value(flag, inline_val, &tokens, &mut i)?;
                let line = if let Some(idx) = v.strip_prefix('#') {
                    format!("isel t={idx}")
                } else {
                    format!("sel time={v}")
                };
                let cmds = parse_command_line(&line).map_err(|e| e.to_string())?;
                append_validated_commands(cmds, allow_shell, out)?;
            }
            "-z" | "--level" => {
                let v = take_flag_value(flag, inline_val, &tokens, &mut i)?;
                let line = if let Some(idx) = v.strip_prefix('#') {
                    format!("isel z={idx}")
                } else {
                    format!("sel lev={v}")
                };
                let cmds = parse_command_line(&line).map_err(|e| e.to_string())?;
                append_validated_commands(cmds, allow_shell, out)?;
            }
            "--expr" => {
                let v = take_flag_value(flag, inline_val, &tokens, &mut i)?;
                let cmds = parse_command_line(&format!("d {v}")).map_err(|e| e.to_string())?;
                append_validated_commands(cmds, allow_shell, out)?;
            }
            "-c" | "--cmd" => {
                let v = take_flag_value(flag, inline_val, &tokens, &mut i)?;
                let cmds = parse_command_line(&v).map_err(|e| e.to_string())?;
                append_validated_commands(cmds, allow_shell, out)?;
            }
            "--demo" => {
                out.demo = true;
                out.summary_steps.push("demo".to_string());
            }
            "--demo-points" => {
                out.demo_points = true;
                out.summary_steps.push("demo-points".to_string());
            }
            "--diagnose" => {
                out.post_open_panel = Some(PostOpenPanel::Diagnose);
                out.summary_steps.push("panel=diagnose".to_string());
            }
            "--emit-toml" => {
                out.post_open_panel = Some(PostOpenPanel::ExportToml);
                out.summary_steps.push("panel=export-toml".to_string());
            }
            "-h" | "--help" => {
                out.post_open_panel = Some(PostOpenPanel::Help);
                out.summary_steps.push("panel=help".to_string());
            }
            "--list-profiles" => {
                out.post_open_panel = Some(PostOpenPanel::Profiles);
                out.summary_steps.push("panel=profiles".to_string());
            }
            "--check-only" | "--json" => {
                // Non-fatal in GUI launcher: ignore CLI-only stdout mode flags gracefully.
            }
            _ => return Err(format!("unknown option '{tok}'")),
        }

        i += 1;
    }

    Ok(())
}

fn append_validated_commands(
    cmds: Vec<Command>,
    allow_shell: bool,
    out: &mut ParsedLauncherInput,
) -> Result<(), String> {
    for cmd in cmds {
        if !allow_shell
            && matches!(
                cmd,
                Command::Shell(_)
                    | Command::Write {
                        target: WriteTarget::ShellPipe { .. },
                        ..
                    }
            )
        {
            return Err(
                "external shell commands (:!, :w !) are not supported on Windows — use ':w <file.csv|file.nc>' or ':export-toml'"
                    .to_string(),
            );
        }
        out.summary_steps.push(summarize_command(&cmd));
        out.commands.push(cmd);
    }
    Ok(())
}

fn summarize_command(cmd: &Command) -> String {
    match cmd {
        Command::Sel(_) => "sel".to_string(),
        Command::ISel(_) => "isel".to_string(),
        Command::DisplayExpr { source, .. } => format!("d {source}"),
        Command::Set(_) => "set".to_string(),
        Command::Info(_) => "info".to_string(),
        Command::Help(_) => "help".to_string(),
        Command::TimeSeries => "ts".to_string(),
        Command::XSec(_) => "xsec".to_string(),
        Command::Only => "only".to_string(),
        Command::Close => "close".to_string(),
        Command::BufferList => "ls".to_string(),
        Command::BufferStep(n) => {
            if *n >= 0 {
                "bn".to_string()
            } else {
                "bp".to_string()
            }
        }
        Command::BufferSelect(q) => format!("b {q}"),
        Command::Write { .. } => "w".to_string(),
        Command::Shell(_) => "!".to_string(),
        Command::Edit { .. } => "e".to_string(),
        Command::OpenLauncher => "open".to_string(),
        Command::Diagnose => "diagnose".to_string(),
        Command::ExportToml { .. } => "export-toml".to_string(),
        Command::Zoom => "zoom".to_string(),
        Command::Unzoom => "unzoom".to_string(),
        Command::Clear => "clear".to_string(),
        Command::ResetView => "reset".to_string(),
        Command::Quit => "q".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pure_ex_pipeline_and_strips_ncvi_prefix() {
        let parsed = parse_launcher_input_with_options(
            "ncvi sel lon=124..132 lat=33..40 | zoom | d hypot(u10, v10) | set cmap=turbo | ts",
            false,
        )
        .expect("parse Ex pipeline");

        assert_eq!(parsed.commands.len(), 5);
        assert!(matches!(parsed.commands[0], Command::Sel(_)));
        assert!(matches!(parsed.commands[1], Command::Zoom));
        assert!(matches!(parsed.commands[2], Command::DisplayExpr { .. }));
        assert!(matches!(parsed.commands[3], Command::Set(_)));
        assert!(matches!(parsed.commands[4], Command::TimeSeries));
        assert_eq!(
            parsed.summary_steps,
            vec!["sel", "zoom", "d hypot(u10, v10)", "set", "ts"]
        );
    }

    #[test]
    fn parses_pure_cli_flags_and_hybrid_pipes() {
        let pure_cli = parse_launcher_input_with_options(
            "ncvi.exe -p era5 -v t2m -t #3 -z 500 --cmap rdbu --buffers",
            false,
        )
        .expect("parse CLI flags");
        assert_eq!(pure_cli.overrides.profile.as_deref(), Some("era5"));
        assert_eq!(pure_cli.overrides.variable.as_deref(), Some("t2m"));
        assert_eq!(pure_cli.overrides.colormap.as_deref(), Some("rdbu"));
        assert_eq!(pure_cli.overrides.concat_axis, Some(ConcatAxis::Buffers));
        assert_eq!(pure_cli.commands.len(), 2);
        assert!(matches!(pure_cli.commands[0], Command::ISel(_)));
        assert!(matches!(pure_cli.commands[1], Command::Sel(_)));

        let hybrid = parse_launcher_input_with_options(
            "-p era5 -v t2m | sel lon=124..132 lat=33..40 | zoom | ts",
            false,
        )
        .expect("parse hybrid CLI+Ex pipeline");
        assert_eq!(hybrid.overrides.profile.as_deref(), Some("era5"));
        assert_eq!(hybrid.overrides.variable.as_deref(), Some("t2m"));
        assert_eq!(hybrid.commands.len(), 3);
        assert!(matches!(hybrid.commands[0], Command::Sel(_)));
        assert!(matches!(hybrid.commands[1], Command::Zoom));
        assert!(matches!(hybrid.commands[2], Command::TimeSeries));
    }

    #[test]
    fn normalizes_unicode_punctuation_and_handles_windows_backslash_paths() {
        let pasted = "\u{feff}ncvi –p “era5” —cmap ‘turbo’\r\n-d \"C:\\Users\\홍길동\\내 드라이브\\보정.toml\" -c “sel lon=124..132 | zoom”\u{00a0}| e \"C:\\Data\\run.zarr\\\"";
        let parsed = parse_launcher_input_with_options(pasted, false)
            .expect("normalized pasted input must parse cleanly");

        assert_eq!(parsed.overrides.profile.as_deref(), Some("era5"));
        assert_eq!(parsed.overrides.colormap.as_deref(), Some("turbo"));
        assert_eq!(
            parsed.descriptor_path,
            Some(PathBuf::from(r"C:\Users\홍길동\내 드라이브\보정.toml"))
        );
        assert_eq!(parsed.commands.len(), 3);
        assert!(matches!(parsed.commands[0], Command::Sel(_)));
        assert!(matches!(parsed.commands[1], Command::Zoom));
        assert_eq!(
            parsed.commands[2],
            Command::Edit {
                path: Some(r"C:\Data\run.zarr\".to_string()),
                force: false
            }
        );
    }

    #[test]
    fn maps_diagnostic_flags_to_panels_and_rejects_shell_on_windows() {
        let diag = parse_launcher_input_with_options("--diagnose --demo", false).unwrap();
        assert!(diag.demo);
        assert_eq!(diag.post_open_panel, Some(PostOpenPanel::Diagnose));

        let toml_flag = parse_launcher_input_with_options("--emit-toml", false).unwrap();
        assert_eq!(toml_flag.post_open_panel, Some(PostOpenPanel::ExportToml));

        let err_shell = parse_launcher_input_with_options("!dir", false).unwrap_err();
        assert!(err_shell.contains("not supported on Windows"));

        let err_pipe = parse_launcher_input_with_options("-c \"w !findstr foo\"", false).unwrap_err();
        assert!(err_pipe.contains("not supported on Windows"));

        let err_unknown = parse_launcher_input_with_options("--bogus-flag", false).unwrap_err();
        assert!(err_unknown.contains("unknown option"));
    }

    #[test]
    fn merges_parsed_overrides_over_ui_defaults() {
        let ui = CliOverrides {
            profile: Some("cmip6".to_string()),
            concat_axis: Some(ConcatAxis::Auto),
            ..Default::default()
        };
        let parsed = CliOverrides {
            profile: Some("era5".to_string()),
            variable: Some("t2m".to_string()),
            ..Default::default()
        };
        let merged = merge_launcher_overrides(&ui, &parsed);
        assert_eq!(merged.profile.as_deref(), Some("era5"));
        assert_eq!(merged.variable.as_deref(), Some("t2m"));
        assert_eq!(merged.concat_axis, Some(ConcatAxis::Auto));
    }
}
