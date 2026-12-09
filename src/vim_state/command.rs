use thiserror::Error;

use crate::expr::{Expr, ExprError, parse_expr};
use crate::storage::InterpMethod;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexSpec {
    Current,
    All,
    Single(isize),
    Slice {
        start: Option<isize>,
        stop: Option<isize>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedIndex {
    Single(usize),
    Range { start: usize, end_inc: usize },
}

impl IndexSpec {
    pub fn parse(raw: &str) -> Result<Self, CommandError> {
        let s = raw.trim();
        if s.is_empty() {
            return Err(CommandError::InvalidArgument {
                cmd: "isel",
                message: "empty index selector".to_string(),
            });
        }
        if s == "." {
            return Ok(Self::Current);
        }
        if s == ":" {
            return Ok(Self::All);
        }
        if let Some((lhs, rhs)) = s.split_once(':') {
            if rhs.contains(':') {
                return Err(CommandError::InvalidArgument {
                    cmd: "isel",
                    message: format!("stride slices ('{s}') are not supported yet; use start:stop"),
                });
            }
            let start = if lhs.is_empty() {
                None
            } else {
                Some(lhs.parse::<isize>().map_err(|_| CommandError::InvalidArgument {
                    cmd: "isel",
                    message: format!("invalid slice start '{lhs}' in '{s}'"),
                })?)
            };
            let stop = if rhs.is_empty() {
                None
            } else {
                Some(rhs.parse::<isize>().map_err(|_| CommandError::InvalidArgument {
                    cmd: "isel",
                    message: format!("invalid slice stop '{rhs}' in '{s}'"),
                })?)
            };
            Ok(Self::Slice { start, stop })
        } else {
            let idx = s.parse::<isize>().map_err(|_| CommandError::InvalidArgument {
                cmd: "isel",
                message: format!("invalid integer index '{s}' (use integer or start:stop)"),
            })?;
            Ok(Self::Single(idx))
        }
    }

    pub fn resolve(&self, len: usize, current: usize) -> Result<ResolvedIndex, String> {
        if len == 0 {
            return Err("cannot index an empty axis".to_string());
        }
        let len_i = len as isize;
        match *self {
            Self::Current => Ok(ResolvedIndex::Single(current.min(len - 1))),
            Self::All => Ok(ResolvedIndex::Range {
                start: 0,
                end_inc: len - 1,
            }),
            Self::Single(raw) => {
                let norm = if raw < 0 { len_i + raw } else { raw };
                if norm < 0 || norm >= len_i {
                    Err(format!("index {raw} out of bounds for axis length {len}"))
                } else {
                    Ok(ResolvedIndex::Single(norm as usize))
                }
            }
            Self::Slice { start, stop } => {
                let s = match start {
                    None => 0,
                    Some(v) => {
                        let n = if v < 0 { len_i + v } else { v };
                        n.clamp(0, len_i) as usize
                    }
                };
                let e = match stop {
                    None => len,
                    Some(v) => {
                        let n = if v < 0 { len_i + v } else { v };
                        n.clamp(0, len_i) as usize
                    }
                };
                if s >= e {
                    Err(format!(
                        "empty half-open slice [{s}:{e}) for axis length {len}"
                    ))
                } else {
                    Ok(ResolvedIndex::Range {
                        start: s,
                        end_inc: e - 1,
                    })
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueSpec {
    All,
    Single(String),
    Range {
        start: Option<String>,
        end: Option<String>,
    },
}

impl ValueSpec {
    pub fn parse(raw: &str) -> Result<Self, CommandError> {
        let s = raw.trim();
        if s.is_empty() {
            return Err(CommandError::InvalidArgument {
                cmd: "sel",
                message: "empty coordinate selector".to_string(),
            });
        }
        if s == ".." {
            return Ok(Self::All);
        }
        if let Some((lhs, rhs)) = s.split_once("..") {
            if rhs.contains("..") {
                return Err(CommandError::InvalidArgument {
                    cmd: "sel",
                    message: format!("invalid range '{s}': multiple '..' separators"),
                });
            }
            let start = (!lhs.is_empty()).then(|| lhs.to_string());
            let end = (!rhs.is_empty()).then(|| rhs.to_string());
            Ok(Self::Range { start, end })
        } else {
            Ok(Self::Single(s.to_string()))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexSelectionItem {
    pub axis: String,
    pub spec: IndexSpec,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueSelectionItem {
    pub axis: String,
    pub spec: ValueSpec,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetOp {
    ShowAll,
    Query(String),
    Toggle(String),
    Enable(String),
    Disable(String),
    Assign { key: String, value: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolNamespace {
    Var,
    Dim,
    Cmd,
    Fn,
    Opt,
}

impl SymbolNamespace {
    fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "var" | "v" => Some(Self::Var),
            "dim" | "axis" => Some(Self::Dim),
            "cmd" => Some(Self::Cmd),
            "fn" | "func" => Some(Self::Fn),
            "opt" | "set" => Some(Self::Opt),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InspectTarget {
    Overview,
    Special(String),
    Scoped { ns: SymbolNamespace, name: String },
    Auto(String),
}

impl InspectTarget {
    pub fn parse(raw: &str) -> Self {
        let s = raw.trim();
        if s.is_empty() {
            return Self::Overview;
        }
        if let Some(rest) = s.strip_prefix('@') {
            return Self::Special(rest.to_ascii_lowercase());
        }
        if let Some((prefix, name)) = s.split_once(':')
            && let Some(ns) = SymbolNamespace::parse(prefix)
            && !name.trim().is_empty()
        {
            return Self::Scoped {
                ns,
                name: name.trim().to_string(),
            };
        }
        Self::Auto(s.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum XSecPreset {
    #[default]
    Auto,
    Zonal,
    Meridional,
    TimeHeight,
    EnsembleHeight,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct XSecSpec {
    pub vertical_axis: Option<String>,
    pub axes: Vec<ValueSelectionItem>,
    pub preset: XSecPreset,
    pub samples: Option<usize>,
    pub interp: Option<InterpMethod>,
    pub max_dist_raw: Option<String>,
}

impl XSecSpec {
    pub fn zonal() -> Self {
        Self {
            preset: XSecPreset::Zonal,
            ..Default::default()
        }
    }

    pub fn meridional() -> Self {
        Self {
            preset: XSecPreset::Meridional,
            ..Default::default()
        }
    }

    pub fn max_dist_deg(&self) -> Option<f64> {
        self.max_dist_raw
            .as_deref()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WriteSource {
    #[default]
    Auto,
    Slice,
    Selection,
    TimeSeries,
    XSec,
}

impl WriteSource {
    fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "slice" | "map" => Some(Self::Slice),
            "sel" | "selection" => Some(Self::Selection),
            "ts" | "timeseries" => Some(Self::TimeSeries),
            "xsec" => Some(Self::XSec),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteTarget {
    File { path: String, force: bool },
    ShellPipe { command: String },
    BrowseDialog { force: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Sel(Vec<ValueSelectionItem>),
    ISel(Vec<IndexSelectionItem>),
    DisplayExpr { source: String, ast: Expr },
    Set(Vec<SetOp>),
    Info(InspectTarget),
    Help(InspectTarget),
    TimeSeries,
    XSec(XSecSpec),
    Only,
    Close,
    BufferList,
    BufferStep(isize),
    BufferSelect(String),
    Write {
        source: WriteSource,
        target: WriteTarget,
    },
    Shell(String),
    Edit {
        path: Option<String>,
        force: bool,
    },
    OpenLauncher,
    Diagnose,
    ExportToml {
        path: Option<String>,
        force: bool,
    },
    Zoom,
    Unzoom,
    Clear,
    ResetView,
    Quit,
}

#[derive(Debug, Error)]
pub enum CommandError {
    #[error("empty command")]
    Empty,

    #[error("unknown command ':{0}' (try ':help')")]
    UnknownCommand(String),

    #[error("missing argument for {0}")]
    MissingArgument(&'static str),

    #[error("invalid argument for ':{cmd}': {message}")]
    InvalidArgument { cmd: &'static str, message: String },

    #[error("expression error: {0}")]
    Expr(#[from] ExprError),
}

// Trailing `|` after `:!` or `:w !` belongs to the Unix shell rather than Ex command chaining.
pub fn parse_command_line(raw: &str) -> Result<Vec<Command>, CommandError> {
    let trimmed = raw.trim().trim_start_matches(':').trim();
    if trimmed.is_empty() {
        return Err(CommandError::Empty);
    }

    let mut commands = Vec::new();
    for segment in split_pipe_segments(trimmed) {
        let seg = segment.trim();
        if seg.is_empty() {
            continue;
        }
        commands.push(parse_single_command(seg)?);
    }

    if commands.is_empty() {
        return Err(CommandError::Empty);
    }
    Ok(commands)
}

pub fn parse_command(raw: &str) -> Result<Command, CommandError> {
    let mut cmds = parse_command_line(raw)?;
    if cmds.len() != 1 {
        return Err(CommandError::InvalidArgument {
            cmd: "pipeline",
            message: format!("expected a single command, got {}", cmds.len()),
        });
    }
    Ok(cmds.remove(0))
}

fn split_pipe_segments(input: &str) -> Vec<&str> {
    let mut segments = Vec::new();
    let mut start = 0;

    while start <= input.len() {
        let rem = &input[start..];
        let rem_cmd = rem.trim_start().trim_start_matches(':').trim_start();
        if rem_cmd.starts_with('!') || is_write_shell_pipe(rem_cmd) {
            segments.push(rem);
            return segments;
        }

        let mut depth = 0_usize;
        let mut quote: Option<char> = None;
        let mut escaped = false;
        let mut split_at = None;

        for (offset, ch) in rem.char_indices() {
            if let Some(q) = quote {
                if ch == q {
                    quote = None;
                }
                continue;
            }
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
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

fn is_write_shell_pipe(cmd: &str) -> bool {
    let (verb, rest) = match cmd.split_once(char::is_whitespace) {
        Some((v, r)) => (v.to_ascii_lowercase(), r.trim_start()),
        None => return false,
    };
    if !matches!(verb.as_str(), "w" | "w!" | "write" | "write!") {
        return false;
    }
    if rest.starts_with('!') {
        return true;
    }
    if let Some((tok, after)) = rest.split_once(char::is_whitespace)
        && WriteSource::parse(tok).is_some()
        && after.trim_start().starts_with('!')
    {
        return true;
    }
    false
}

fn strip_matching_quotes(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn parse_single_command(raw: &str) -> Result<Command, CommandError> {
    let trimmed = raw.trim().trim_start_matches(':').trim();
    if trimmed.is_empty() {
        return Err(CommandError::Empty);
    }

    if let Some(shell_rest) = trimmed.strip_prefix('!') {
        let cmd = shell_rest.trim();
        if cmd.is_empty() {
            return Err(CommandError::MissingArgument(":!<shell command>"));
        }
        return Ok(Command::Shell(cmd.to_string()));
    }

    let (verb, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((v, r)) => (v.to_ascii_lowercase(), r.trim()),
        None => (trimmed.to_ascii_lowercase(), ""),
    };

    match verb.as_str() {
        "q" | "quit" => Ok(Command::Quit),
        "zoom" => Ok(Command::Zoom),
        "unzoom" => Ok(Command::Unzoom),
        "clear" => Ok(Command::Clear),
        "reset" => Ok(Command::ResetView),

        "sel" => parse_sel(rest),
        "isel" => parse_isel(rest),

        "d" | "display" => {
            if rest.is_empty() {
                return Err(CommandError::MissingArgument(":d <var|expr>"));
            }
            let ast = parse_expr(rest)?;
            Ok(Command::DisplayExpr {
                source: rest.to_string(),
                ast,
            })
        }

        "set" => parse_set(rest),

        "i" | "info" => Ok(Command::Info(InspectTarget::parse(rest))),
        "h" | "help" => Ok(Command::Help(InspectTarget::parse(rest))),

        "ts" | "timeseries" => Ok(Command::TimeSeries),
        "xsec" => parse_xsec(rest),
        "only" | "on" => Ok(Command::Only),
        "close" | "clo" => Ok(Command::Close),

        "ls" | "buffers" | "files" => Ok(Command::BufferList),
        "bn" | "bnext" => {
            let n = if rest.is_empty() {
                1
            } else {
                rest.parse::<isize>().map_err(|_| CommandError::InvalidArgument {
                    cmd: "bn",
                    message: format!("expected integer count, got '{rest}'"),
                })?
            };
            Ok(Command::BufferStep(n))
        }
        "bp" | "bprev" | "bprevious" => {
            let n = if rest.is_empty() {
                1
            } else {
                rest.parse::<isize>().map_err(|_| CommandError::InvalidArgument {
                    cmd: "bp",
                    message: format!("expected integer count, got '{rest}'"),
                })?
            };
            Ok(Command::BufferStep(-n))
        }
        "b" | "buf" | "buffer" => {
            if rest.is_empty() {
                Ok(Command::BufferList)
            } else {
                Ok(Command::BufferSelect(rest.to_string()))
            }
        }

        "w" | "w!" | "write" | "write!" => {
            let force = verb.ends_with('!');
            parse_write(rest, force)
        }
        "e" | "e!" | "edit" | "edit!" => {
            let force = verb.ends_with('!');
            let path = if rest.is_empty() {
                None
            } else {
                Some(strip_matching_quotes(rest))
            };
            Ok(Command::Edit { path, force })
        }
        "open" | "launcher" => {
            if rest.is_empty() {
                Ok(Command::OpenLauncher)
            } else {
                Ok(Command::Edit {
                    path: Some(strip_matching_quotes(rest)),
                    force: false,
                })
            }
        }

        "diagnose" | "diag" => Ok(Command::Diagnose),
        "export-toml" | "export-toml!" | "export_toml" | "export_toml!" | "toml" | "toml!" => {
            let force = verb.ends_with('!');
            let path = if rest.is_empty() {
                None
            } else {
                Some(strip_matching_quotes(rest))
            };
            Ok(Command::ExportToml { path, force })
        }

        "r" | "read" => Err(CommandError::InvalidArgument {
            cmd: "io",
            message: format!(
                "':{}' is reserved for future Vim read-in I/O (use ':e <path>' to open or ':!<cmd>' to run Unix tools)",
                verb
            ),
        }),
        _ => Err(CommandError::UnknownCommand(verb)),
    }
}

fn parse_write(rest: &str, force: bool) -> Result<Command, CommandError> {
    if rest.is_empty() {
        return Ok(Command::Write {
            source: WriteSource::Auto,
            target: WriteTarget::BrowseDialog { force },
        });
    }
    if let Some(src) = WriteSource::parse(rest) {
        return Ok(Command::Write {
            source: src,
            target: WriteTarget::BrowseDialog { force },
        });
    }
    let (source, target_raw) = if let Some((first, tail)) = rest.split_once(char::is_whitespace)
        && let Some(src) = WriteSource::parse(first)
        && !tail.trim().is_empty()
    {
        (src, tail.trim())
    } else {
        (WriteSource::Auto, rest)
    };

    if let Some(pipe_cmd) = target_raw.strip_prefix('!') {
        let cmd = pipe_cmd.trim();
        if cmd.is_empty() {
            return Err(CommandError::MissingArgument(":w !<shell command>"));
        }
        Ok(Command::Write {
            source,
            target: WriteTarget::ShellPipe {
                command: cmd.to_string(),
            },
        })
    } else {
        let path = strip_matching_quotes(target_raw);
        if path.is_empty() {
            return Err(CommandError::MissingArgument(":w[!] <path.csv|path.nc>"));
        }
        Ok(Command::Write {
            source,
            target: WriteTarget::File { path, force },
        })
    }
}

fn parse_xsec(rest: &str) -> Result<Command, CommandError> {
    if rest.trim().is_empty() {
        return Ok(Command::XSec(XSecSpec::default()));
    }
    let mut spec = XSecSpec::default();
    for token in rest.split_whitespace() {
        if let Some((k, v)) = token.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if key.is_empty() || val.is_empty() {
                return Err(CommandError::InvalidArgument {
                    cmd: "xsec",
                    message: format!("invalid key=value token '{token}'"),
                });
            }
            match key.to_ascii_lowercase().as_str() {
                "v" | "vert" | "yaxis" | "y_axis" => {
                    spec.vertical_axis = Some(val.to_string());
                }
                "n" | "steps" | "samples" => {
                    let n = val.parse::<usize>().map_err(|_| CommandError::InvalidArgument {
                        cmd: "xsec",
                        message: format!("invalid sample count '{val}' (expected integer 2..=2048)"),
                    })?;
                    if !(2..=2048).contains(&n) {
                        return Err(CommandError::InvalidArgument {
                            cmd: "xsec",
                            message: format!("sample count {n} out of range (2..=2048)"),
                        });
                    }
                    spec.samples = Some(n);
                }
                "interp" | "method" => {
                    let m = InterpMethod::parse(val).ok_or_else(|| CommandError::InvalidArgument {
                        cmd: "xsec",
                        message: format!(
                            "unknown interpolation '{val}' (expected bilinear, bicubic, or nearest)"
                        ),
                    })?;
                    spec.interp = Some(m);
                }
                "r" | "radius" | "max_dist" => {
                    let r = val.parse::<f64>().map_err(|_| CommandError::InvalidArgument {
                        cmd: "xsec",
                        message: format!("invalid radius '{val}' (expected positive degrees)"),
                    })?;
                    if !r.is_finite() || r <= 0.0 {
                        return Err(CommandError::InvalidArgument {
                            cmd: "xsec",
                            message: format!("radius must be positive, got '{val}'"),
                        });
                    }
                    spec.max_dist_raw = Some(val.to_string());
                }
                _ => {
                    spec.axes.push(ValueSelectionItem {
                        axis: key.to_string(),
                        spec: ValueSpec::parse(val)?,
                    });
                }
            }
        } else {
            if token.contains(',') && token.contains("..") {
                return Err(CommandError::InvalidArgument {
                    cmd: "xsec",
                    message: "positional 'a,b..c,d' is ambiguous across multi-dimensional axes; \
                              use explicit axes such as ':xsec lon=126.5..129.5 lat=33.5..38.0'"
                        .to_string(),
                });
            }
            match token.to_ascii_lowercase().as_str() {
                "y" | "lat" | "latitude" | "zonal" | "ew" => spec.preset = XSecPreset::Zonal,
                "x" | "lon" | "longitude" | "meridional" | "ns" => {
                    spec.preset = XSecPreset::Meridional
                }
                "t" | "time" | "th" | "curtain" => spec.preset = XSecPreset::TimeHeight,
                "e" | "ens" | "ensemble" => spec.preset = XSecPreset::EnsembleHeight,
                other => {
                    return Err(CommandError::InvalidArgument {
                        cmd: "xsec",
                        message: format!(
                            "unknown argument '{other}' (use explicit axes e.g. ':xsec lon=126..130 lat=34..38', \
                             ':xsec time=..', ':xsec v=t lon=120..140', or preset lat|lon|time)"
                        ),
                    });
                }
            }
        }
    }
    Ok(Command::XSec(spec))
}

fn parse_sel(rest: &str) -> Result<Command, CommandError> {
    if rest.is_empty() {
        return Err(CommandError::MissingArgument(
            ":sel <axis>=<val|lo..hi> ...",
        ));
    }
    let mut items = Vec::new();
    for token in rest.split_whitespace() {
        let Some((axis, val)) = token.split_once('=') else {
            return Err(CommandError::InvalidArgument {
                cmd: "sel",
                message: format!(
                    "expected '<axis>=<val|lo..hi>', got '{token}' (e.g. :sel lon=124..132 lev=500)"
                ),
            });
        };
        let axis_clean = axis.trim();
        if axis_clean.is_empty() {
            return Err(CommandError::InvalidArgument {
                cmd: "sel",
                message: format!("empty axis name in '{token}'"),
            });
        }
        items.push(ValueSelectionItem {
            axis: axis_clean.to_string(),
            spec: ValueSpec::parse(val)?,
        });
    }
    Ok(Command::Sel(items))
}

fn parse_isel(rest: &str) -> Result<Command, CommandError> {
    if rest.is_empty() {
        return Err(CommandError::MissingArgument(":isel <axis>=<idx|a:b> ..."));
    }
    let mut items = Vec::new();
    for token in rest.split_whitespace() {
        let Some((axis, val)) = token.split_once('=') else {
            return Err(CommandError::InvalidArgument {
                cmd: "isel",
                message: format!(
                    "expected '<axis>=<idx|a:b>', got '{token}' (e.g. :isel x=20:80 t=-1)"
                ),
            });
        };
        let axis_clean = axis.trim();
        if axis_clean.is_empty() {
            return Err(CommandError::InvalidArgument {
                cmd: "isel",
                message: format!("empty axis name in '{token}'"),
            });
        }
        items.push(IndexSelectionItem {
            axis: axis_clean.to_string(),
            spec: IndexSpec::parse(val)?,
        });
    }
    Ok(Command::ISel(items))
}

fn parse_set(rest: &str) -> Result<Command, CommandError> {
    if rest.is_empty() {
        return Ok(Command::Set(vec![SetOp::ShowAll]));
    }
    let mut ops = Vec::new();
    for token in rest.split_whitespace() {
        if let Some((k, v)) = token.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key.is_empty() || val.is_empty() {
                return Err(CommandError::InvalidArgument {
                    cmd: "set",
                    message: format!("invalid assignment '{token}'"),
                });
            }
            ops.push(SetOp::Assign { key, value: val });
        } else if let Some(k) = token.strip_suffix('?') {
            let key = k.trim().to_ascii_lowercase();
            if key.is_empty() {
                return Err(CommandError::InvalidArgument {
                    cmd: "set",
                    message: "expected ':set <opt>?'".to_string(),
                });
            }
            ops.push(SetOp::Query(key));
        } else if let Some(k) = token.strip_suffix('!') {
            let key = k.trim().to_ascii_lowercase();
            if key.is_empty() {
                return Err(CommandError::InvalidArgument {
                    cmd: "set",
                    message: "expected ':set <opt>!'".to_string(),
                });
            }
            ops.push(SetOp::Toggle(key));
        } else {
            let lower = token.to_ascii_lowercase();
            if let Some(rest_key) = lower.strip_prefix("no")
                && !rest_key.is_empty()
            {
                ops.push(SetOp::Disable(rest_key.to_string()));
            } else {
                ops.push(SetOp::Enable(lower));
            }
        }
    }
    Ok(Command::Set(ops))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_orthogonal_sel_isel_set_info_help_and_pipes() {
        let cmds = parse_command_line(
            ":sel lon=124..132 lat=33..40 time=2026-07-01T12:00 | zoom | d hypot(u, v) | set cmap=turbo lock",
        )
        .expect("chained pipeline");
        assert_eq!(cmds.len(), 4);
        assert!(matches!(cmds[0], Command::Sel(ref items) if items.len() == 3));
        assert_eq!(cmds[1], Command::Zoom);
        assert!(matches!(cmds[2], Command::DisplayExpr { .. }));
        assert_eq!(
            cmds[3],
            Command::Set(vec![
                SetOp::Assign {
                    key: "cmap".to_string(),
                    value: "turbo".to_string()
                },
                SetOp::Enable("lock".to_string()),
            ])
        );
    }

    #[test]
    fn resolves_python_half_open_and_negative_isel_slices() {
        assert_eq!(
            IndexSpec::parse("10:20").unwrap().resolve(100, 0).unwrap(),
            ResolvedIndex::Range {
                start: 10,
                end_inc: 19
            }
        );
        assert_eq!(
            IndexSpec::parse("-1").unwrap().resolve(24, 0).unwrap(),
            ResolvedIndex::Single(23)
        );
        assert_eq!(
            IndexSpec::parse(":").unwrap().resolve(10, 0).unwrap(),
            ResolvedIndex::Range {
                start: 0,
                end_inc: 9
            }
        );
        assert!(IndexSpec::parse("20:20").unwrap().resolve(100, 0).is_err());
    }

    #[test]
    fn enforces_no_isel_abbreviation_and_i_maps_to_info() {
        assert_eq!(
            parse_command(":i t2m").unwrap(),
            Command::Info(InspectTarget::Auto("t2m".to_string()))
        );
        assert_eq!(
            parse_command(":i var:d").unwrap(),
            Command::Info(InspectTarget::Scoped {
                ns: SymbolNamespace::Var,
                name: "d".to_string(),
            })
        );
        assert_eq!(
            parse_command(":h isel").unwrap(),
            Command::Help(InspectTarget::Auto("isel".to_string()))
        );
        assert!(parse_command(":is x=0:10").is_err());
        assert_eq!(
            parse_command(":set cmap?").unwrap(),
            Command::Set(vec![SetOp::Query("cmap".to_string())])
        );
    }

    #[test]
    fn parses_shell_write_pipe_and_edit_preserving_unix_pipes() {
        assert_eq!(
            parse_command_line(":!cdo info % | head -n 5").unwrap(),
            vec![Command::Shell("cdo info % | head -n 5".to_string())]
        );

        let chained = parse_command_line(
            ":sel lon=124..132 lat=33..40 | w !awk -F, 'NR>1 {print $5}' | sort -n | tail -n 3",
        )
        .unwrap();
        assert_eq!(chained.len(), 2);
        assert!(matches!(chained[0], Command::Sel(_)));
        assert_eq!(
            chained[1],
            Command::Write {
                source: WriteSource::Auto,
                target: WriteTarget::ShellPipe {
                    command: "awk -F, 'NR>1 {print $5}' | sort -n | tail -n 3".to_string(),
                },
            }
        );

        let export_and_edit =
            parse_command_line(":w! ts /tmp/out.csv | e! /tmp/crop.nc").unwrap();
        assert_eq!(
            export_and_edit,
            vec![
                Command::Write {
                    source: WriteSource::TimeSeries,
                    target: WriteTarget::File {
                        path: "/tmp/out.csv".to_string(),
                        force: true,
                    },
                },
                Command::Edit {
                    path: Some("/tmp/crop.nc".to_string()),
                    force: true,
                },
            ]
        );

        assert_eq!(
            parse_command(":e").unwrap(),
            Command::Edit {
                path: None,
                force: false,
            }
        );

        assert_eq!(parse_command(":diagnose").unwrap(), Command::Diagnose);
        assert_eq!(parse_command(":diag").unwrap(), Command::Diagnose);
        assert_eq!(
            parse_command(":export-toml").unwrap(),
            Command::ExportToml {
                path: None,
                force: false,
            }
        );
        assert_eq!(
            parse_command(":export-toml! /tmp/fix.toml").unwrap(),
            Command::ExportToml {
                path: Some("/tmp/fix.toml".to_string()),
                force: true,
            }
        );
    }
}
