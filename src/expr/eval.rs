use std::f32::consts::PI;
use std::sync::Arc;

use crate::descriptor::LogicalAxis;
use crate::storage::{CachedStorage, Slice2D, SliceRequest, StorageError};

use super::ExprError;
use super::ast::{BinaryOp, Expr, UnaryOp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EvalCoords {
    t: usize,
    z: usize,
    e: usize,
}

pub trait SliceProvider {
    fn current_coords(&self) -> (usize, usize, usize);

    fn axis_lens(&self) -> (usize, usize, usize);

    fn fetch_slice_at(
        &self,
        var: &str,
        t: usize,
        z: usize,
        e: usize,
        streaming: bool,
    ) -> Result<Arc<Slice2D>, StorageError>;

    fn variable_stagger(&self, var: &str) -> Option<LogicalAxis>;

    fn get_derived(&self, _key: &str) -> Option<Arc<Slice2D>> {
        None
    }

    fn put_derived(&self, _key: String, _slice: Arc<Slice2D>) {}

    fn time_len(&self) -> usize {
        self.axis_lens().0
    }

    fn z_len(&self) -> usize {
        self.axis_lens().1
    }

    fn ensemble_len(&self) -> usize {
        self.axis_lens().2
    }
}

pub struct StorageSliceProvider<'a> {
    storage: &'a CachedStorage,
    t: usize,
    z: usize,
    e: usize,
}

impl<'a> StorageSliceProvider<'a> {
    pub fn new(storage: &'a CachedStorage, t: usize, z: usize, e: usize) -> Self {
        Self { storage, t, z, e }
    }
}

impl SliceProvider for StorageSliceProvider<'_> {
    fn current_coords(&self) -> (usize, usize, usize) {
        (self.t, self.z, self.e)
    }

    fn axis_lens(&self) -> (usize, usize, usize) {
        let meta = self.storage.metadata();
        (
            meta.t_axis.as_ref().map_or(1, |a| a.len).max(1),
            meta.z_axis.as_ref().map_or(1, |a| a.len).max(1),
            meta.e_axis.as_ref().map_or(1, |a| a.len).max(1),
        )
    }

    fn fetch_slice_at(
        &self,
        var: &str,
        t: usize,
        z: usize,
        e: usize,
        streaming: bool,
    ) -> Result<Arc<Slice2D>, StorageError> {
        let req = SliceRequest::new(var, t, z, e);
        if streaming {
            self.storage.read_slice_2d_streaming(&req)
        } else {
            self.storage.get_slice_2d(&req)
        }
    }

    fn variable_stagger(&self, var: &str) -> Option<LogicalAxis> {
        self.storage
            .metadata()
            .variable(var)
            .and_then(|v| v.stagger_axis)
    }

    fn get_derived(&self, key: &str) -> Option<Arc<Slice2D>> {
        self.storage.get_derived(key)
    }

    fn put_derived(&self, key: String, slice: Arc<Slice2D>) {
        self.storage.put_derived(key, slice);
    }
}

#[derive(Debug, Clone)]
enum Value {
    Scalar(f32),
    Grid(Slice2D),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReductionOp {
    Mean,
    Std,
    Var,
    Min,
    Max,
    Sum,
    Range,
}

impl ReductionOp {
    fn tag(self) -> &'static str {
        match self {
            Self::Mean => "mean",
            Self::Std => "std",
            Self::Var => "var",
            Self::Min => "min",
            Self::Max => "max",
            Self::Sum => "sum",
            Self::Range => "range",
        }
    }
}

pub fn eval_expr(expr: &Expr, provider: &dyn SliceProvider) -> Result<Slice2D, ExprError> {
    let (t, z, e) = provider.current_coords();
    match eval_value(expr, provider, EvalCoords { t, z, e }, false)? {
        Value::Grid(slice) => Ok(slice),
        Value::Scalar(v) => Err(ExprError::ScalarResult(v)),
    }
}

fn eval_value(
    expr: &Expr,
    provider: &dyn SliceProvider,
    coords: EvalCoords,
    streaming: bool,
) -> Result<Value, ExprError> {
    match expr {
        Expr::Number(n) => Ok(Value::Scalar(*n)),
        Expr::Var(name) => match provider.fetch_slice_at(name, coords.t, coords.z, coords.e, streaming) {
            Ok(slice) => Ok(Value::Grid((*slice).clone())),
            Err(StorageError::VariableNotFound(_)) if name.eq_ignore_ascii_case("pi") => {
                Ok(Value::Scalar(PI))
            }
            Err(err) => Err(err.into()),
        },
        Expr::Unary { op, expr } => {
            let val = eval_value(expr, provider, coords, streaming)?;
            match (op, val) {
                (UnaryOp::Pos, v) => Ok(v),
                (UnaryOp::Neg, Value::Scalar(s)) => Ok(Value::Scalar(-s)),
                (UnaryOp::Neg, Value::Grid(g)) => {
                    let data = g.data.into_iter().map(|x| -x).collect();
                    Ok(Value::Grid(Slice2D::new(g.width, g.height, data)))
                }
            }
        }
        Expr::Binary { op, lhs, rhs } => {
            let lv = eval_value(lhs, provider, coords, streaming)?;
            let rv = eval_value(rhs, provider, coords, streaming)?;
            eval_binary(*op, lv, rv)
        }
        Expr::Call { name, args } => eval_call(name, args, provider, coords, streaming),
    }
}

fn eval_binary(op: BinaryOp, lhs: Value, rhs: Value) -> Result<Value, ExprError> {
    let apply = |a: f32, b: f32| match op {
        BinaryOp::Add => a + b,
        BinaryOp::Sub => a - b,
        BinaryOp::Mul => a * b,
        BinaryOp::Div => a / b,
        BinaryOp::Pow => a.powf(b),
    };

    match (lhs, rhs) {
        (Value::Scalar(a), Value::Scalar(b)) => Ok(Value::Scalar(apply(a, b))),
        (Value::Grid(g), Value::Scalar(s)) => {
            let data = g.data.into_iter().map(|a| apply(a, s)).collect();
            Ok(Value::Grid(Slice2D::new(g.width, g.height, data)))
        }
        (Value::Scalar(s), Value::Grid(g)) => {
            let data = g.data.into_iter().map(|b| apply(s, b)).collect();
            Ok(Value::Grid(Slice2D::new(g.width, g.height, data)))
        }
        (Value::Grid(a), Value::Grid(b)) => {
            let (a, b) = align_grids_with_auto_destagger(a, b)?;
            let data = a
                .data
                .iter()
                .zip(b.data.iter())
                .map(|(&x, &y)| apply(x, y))
                .collect();
            Ok(Value::Grid(Slice2D::new(a.width, a.height, data)))
        }
    }
}

fn eval_call(
    name: &str,
    args: &[Expr],
    provider: &dyn SliceProvider,
    coords: EvalCoords,
    streaming: bool,
) -> Result<Value, ExprError> {
    let fname = name.to_ascii_lowercase();
    match fname.as_str() {
        "sqrt" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::sqrt),
        "abs" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::abs),
        "log" | "ln" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::ln),
        "log10" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::log10),
        "exp" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::exp),
        "sin" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::sin),
        "cos" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::cos),
        "tan" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::tan),
        "asin" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::asin),
        "acos" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::acos),
        "atan" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::atan),
        "deg2rad" | "rad" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::to_radians),
        "rad2deg" | "deg" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::to_degrees),
        "floor" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::floor),
        "ceil" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::ceil),
        "round" => eval_unary_fn(&fname, args, provider, coords, streaming, f32::round),
        "sign" => eval_unary_fn(&fname, args, provider, coords, streaming, |x| {
            if !x.is_finite() {
                f32::NAN
            } else if x > 0.0 {
                1.0
            } else if x < 0.0 {
                -1.0
            } else {
                0.0
            }
        }),

        "hypot" => eval_binary_fn(&fname, args, provider, coords, streaming, f32::hypot),
        "atan2" => eval_binary_fn(&fname, args, provider, coords, streaming, f32::atan2),
        "pow" => eval_binary_fn(&fname, args, provider, coords, streaming, f32::powf),
        "wdir" => eval_binary_fn(&fname, args, provider, coords, streaming, |u, v| {
            if !u.is_finite() || !v.is_finite() {
                f32::NAN
            } else if u.abs() < 1e-12 && v.abs() < 1e-12 {
                0.0
            } else {
                (270.0 - v.atan2(u).to_degrees()).rem_euclid(360.0)
            }
        }),
        "min" => eval_binary_fn(&fname, args, provider, coords, streaming, |a, b| {
            if a.is_nan() || b.is_nan() {
                f32::NAN
            } else {
                a.min(b)
            }
        }),
        "max" => eval_binary_fn(&fname, args, provider, coords, streaming, |a, b| {
            if a.is_nan() || b.is_nan() {
                f32::NAN
            } else {
                a.max(b)
            }
        }),
        "mask_lt" | "mask_below" => {
            eval_binary_fn(&fname, args, provider, coords, streaming, |x, thresh| {
                if !x.is_finite() || x < thresh {
                    f32::NAN
                } else {
                    x
                }
            })
        }
        "mask_gt" | "mask_above" => {
            eval_binary_fn(&fname, args, provider, coords, streaming, |x, thresh| {
                if !x.is_finite() || x > thresh {
                    f32::NAN
                } else {
                    x
                }
            })
        }

        "clip" | "clamp" => {
            if args.len() != 3 {
                return Err(ExprError::ArityMismatch {
                    func: fname,
                    expected: 3,
                    got: args.len(),
                });
            }
            let x = eval_value(&args[0], provider, coords, streaming)?;
            let lo = expect_scalar(eval_value(&args[1], provider, coords, streaming)?, "clip min")?;
            let hi = expect_scalar(eval_value(&args[2], provider, coords, streaming)?, "clip max")?;
            match x {
                Value::Scalar(v) => Ok(Value::Scalar(v.clamp(lo, hi))),
                Value::Grid(g) => {
                    let data = g
                        .data
                        .into_iter()
                        .map(|v| if v.is_nan() { f32::NAN } else { v.clamp(lo, hi) })
                        .collect();
                    Ok(Value::Grid(Slice2D::new(g.width, g.height, data)))
                }
            }
        }

        "destagger" => eval_destagger(args, provider, coords, streaming),

        "diff" | "diff_t" => eval_axis_diff(&fname, LogicalAxis::T, args, provider, coords, streaming),
        "diff_z" => eval_axis_diff(&fname, LogicalAxis::Z, args, provider, coords, streaming),
        "roll_t" | "ma_t" => eval_rolling_time_mean(&fname, args, provider, coords),

        "mean_e" => eval_axis_reduction(&fname, ReductionOp::Mean, LogicalAxis::E, args, provider, coords),
        "std_e" => eval_axis_reduction(&fname, ReductionOp::Std, LogicalAxis::E, args, provider, coords),
        "var_e" => eval_axis_reduction(&fname, ReductionOp::Var, LogicalAxis::E, args, provider, coords),
        "min_e" => eval_axis_reduction(&fname, ReductionOp::Min, LogicalAxis::E, args, provider, coords),
        "max_e" => eval_axis_reduction(&fname, ReductionOp::Max, LogicalAxis::E, args, provider, coords),
        "sum_e" => eval_axis_reduction(&fname, ReductionOp::Sum, LogicalAxis::E, args, provider, coords),
        "range_e" => eval_axis_reduction(&fname, ReductionOp::Range, LogicalAxis::E, args, provider, coords),
        "anom_e" => eval_axis_anomaly(&fname, LogicalAxis::E, false, args, provider, coords, streaming),
        "zscore_e" => eval_axis_anomaly(&fname, LogicalAxis::E, true, args, provider, coords, streaming),

        "mean_t" => eval_axis_reduction(&fname, ReductionOp::Mean, LogicalAxis::T, args, provider, coords),
        "std_t" => eval_axis_reduction(&fname, ReductionOp::Std, LogicalAxis::T, args, provider, coords),
        "var_t" => eval_axis_reduction(&fname, ReductionOp::Var, LogicalAxis::T, args, provider, coords),
        "min_t" => eval_axis_reduction(&fname, ReductionOp::Min, LogicalAxis::T, args, provider, coords),
        "max_t" => eval_axis_reduction(&fname, ReductionOp::Max, LogicalAxis::T, args, provider, coords),
        "sum_t" => eval_axis_reduction(&fname, ReductionOp::Sum, LogicalAxis::T, args, provider, coords),
        "range_t" => eval_axis_reduction(&fname, ReductionOp::Range, LogicalAxis::T, args, provider, coords),
        "anom_t" => eval_axis_anomaly(&fname, LogicalAxis::T, false, args, provider, coords, streaming),
        "zscore_t" => eval_axis_anomaly(&fname, LogicalAxis::T, true, args, provider, coords, streaming),

        "mean_z" => eval_axis_reduction(&fname, ReductionOp::Mean, LogicalAxis::Z, args, provider, coords),
        "std_z" => eval_axis_reduction(&fname, ReductionOp::Std, LogicalAxis::Z, args, provider, coords),
        "var_z" => eval_axis_reduction(&fname, ReductionOp::Var, LogicalAxis::Z, args, provider, coords),
        "min_z" => eval_axis_reduction(&fname, ReductionOp::Min, LogicalAxis::Z, args, provider, coords),
        "max_z" => eval_axis_reduction(&fname, ReductionOp::Max, LogicalAxis::Z, args, provider, coords),
        "sum_z" => eval_axis_reduction(&fname, ReductionOp::Sum, LogicalAxis::Z, args, provider, coords),
        "range_z" => eval_axis_reduction(&fname, ReductionOp::Range, LogicalAxis::Z, args, provider, coords),
        "anom_z" => eval_axis_anomaly(&fname, LogicalAxis::Z, false, args, provider, coords, streaming),
        "zscore_z" => eval_axis_anomaly(&fname, LogicalAxis::Z, true, args, provider, coords, streaming),

        _ => Err(ExprError::UnknownFunction(name.to_string())),
    }
}

fn eval_unary_fn(
    fname: &str,
    args: &[Expr],
    provider: &dyn SliceProvider,
    coords: EvalCoords,
    streaming: bool,
    f: fn(f32) -> f32,
) -> Result<Value, ExprError> {
    if args.len() != 1 {
        return Err(ExprError::ArityMismatch {
            func: fname.to_string(),
            expected: 1,
            got: args.len(),
        });
    }
    match eval_value(&args[0], provider, coords, streaming)? {
        Value::Scalar(s) => Ok(Value::Scalar(f(s))),
        Value::Grid(g) => {
            let data = g.data.into_iter().map(f).collect();
            Ok(Value::Grid(Slice2D::new(g.width, g.height, data)))
        }
    }
}

fn eval_binary_fn(
    fname: &str,
    args: &[Expr],
    provider: &dyn SliceProvider,
    coords: EvalCoords,
    streaming: bool,
    f: fn(f32, f32) -> f32,
) -> Result<Value, ExprError> {
    if args.len() != 2 {
        return Err(ExprError::ArityMismatch {
            func: fname.to_string(),
            expected: 2,
            got: args.len(),
        });
    }
    let a = eval_value(&args[0], provider, coords, streaming)?;
    let b = eval_value(&args[1], provider, coords, streaming)?;
    match (a, b) {
        (Value::Scalar(x), Value::Scalar(y)) => Ok(Value::Scalar(f(x, y))),
        (Value::Grid(g), Value::Scalar(y)) => {
            let data = g.data.into_iter().map(|x| f(x, y)).collect();
            Ok(Value::Grid(Slice2D::new(g.width, g.height, data)))
        }
        (Value::Scalar(x), Value::Grid(g)) => {
            let data = g.data.into_iter().map(|y| f(x, y)).collect();
            Ok(Value::Grid(Slice2D::new(g.width, g.height, data)))
        }
        (Value::Grid(ga), Value::Grid(gb)) => {
            let (ga, gb) = align_grids_with_auto_destagger(ga, gb)?;
            let data = ga
                .data
                .iter()
                .zip(gb.data.iter())
                .map(|(&x, &y)| f(x, y))
                .collect();
            Ok(Value::Grid(Slice2D::new(ga.width, ga.height, data)))
        }
    }
}

fn eval_destagger(
    args: &[Expr],
    provider: &dyn SliceProvider,
    coords: EvalCoords,
    streaming: bool,
) -> Result<Value, ExprError> {
    if args.is_empty() || args.len() > 2 {
        return Err(ExprError::ArityMismatch {
            func: "destagger".to_string(),
            expected: 1,
            got: args.len(),
        });
    }
    let inferred_axis = match &args[0] {
        Expr::Var(var_name) => provider.variable_stagger(var_name),
        _ => None,
    };
    let explicit_axis = match args.get(1) {
        Some(Expr::Var(s)) if s.eq_ignore_ascii_case("x") => Some(LogicalAxis::X),
        Some(Expr::Var(s)) if s.eq_ignore_ascii_case("y") => Some(LogicalAxis::Y),
        Some(_) => {
            return Err(ExprError::InvalidArgument {
                func: "destagger".to_string(),
                message: "optional second argument must be 'x' or 'y'".to_string(),
            });
        }
        None => None,
    };
    let axis = explicit_axis.or(inferred_axis).unwrap_or(LogicalAxis::X);
    let Value::Grid(slice) = eval_value(&args[0], provider, coords, streaming)? else {
        return Err(ExprError::InvalidArgument {
            func: "destagger".to_string(),
            message: "first argument must evaluate to a 2D grid".to_string(),
        });
    };
    Ok(Value::Grid(destagger_slice(&slice, axis)?))
}

fn eval_axis_diff(
    fname: &str,
    axis: LogicalAxis,
    args: &[Expr],
    provider: &dyn SliceProvider,
    coords: EvalCoords,
    streaming: bool,
) -> Result<Value, ExprError> {
    if args.is_empty() || args.len() > 2 {
        return Err(ExprError::ArityMismatch {
            func: fname.to_string(),
            expected: 1,
            got: args.len(),
        });
    }
    let lag: usize = if let Some(lag_expr) = args.get(1) {
        let raw = expect_scalar(eval_value(lag_expr, provider, coords, streaming)?, fname)?;
        if !raw.is_finite() || raw < 1.0 || (raw.fract()).abs() > 1e-4 {
            return Err(ExprError::InvalidArgument {
                func: fname.to_string(),
                message: format!("lag must be a positive integer >= 1, got {raw}"),
            });
        }
        raw.round() as usize
    } else {
        1
    };

    let cur = eval_value(&args[0], provider, coords, streaming)?;
    let prev_coords = match axis {
        LogicalAxis::T => {
            if coords.t < lag {
                return Ok(nan_like_value(cur));
            }
            EvalCoords {
                t: coords.t - lag,
                ..coords
            }
        }
        LogicalAxis::Z => {
            if coords.z < lag {
                return Ok(nan_like_value(cur));
            }
            EvalCoords {
                z: coords.z - lag,
                ..coords
            }
        }
        _ => unreachable!(),
    };
    let prev = eval_value(&args[0], provider, prev_coords, streaming)?;
    eval_binary(BinaryOp::Sub, cur, prev)
}

fn eval_rolling_time_mean(
    fname: &str,
    args: &[Expr],
    provider: &dyn SliceProvider,
    coords: EvalCoords,
) -> Result<Value, ExprError> {
    if args.len() != 2 {
        return Err(ExprError::ArityMismatch {
            func: fname.to_string(),
            expected: 2,
            got: args.len(),
        });
    }
    let w_raw = expect_scalar(eval_value(&args[1], provider, coords, false)?, fname)?;
    if !w_raw.is_finite() || w_raw < 1.0 || (w_raw.fract()).abs() > 1e-4 {
        return Err(ExprError::InvalidArgument {
            func: fname.to_string(),
            message: format!("rolling window must be an integer >= 1, got {w_raw}"),
        });
    }
    let w = (w_raw.round() as usize).max(1);
    let t_len = provider.time_len();
    let half_lo = (w - 1) / 2;
    let half_hi = w - 1 - half_lo;
    let t0 = coords.t.saturating_sub(half_lo);
    let t1 = (coords.t + half_hi).min(t_len.saturating_sub(1));

    let cache_key = format!(
        "roll_t:{w}:t={t0}..{t1}:z={}:e={}:{}",
        coords.z, coords.e, args[0]
    );
    if let Some(cached) = provider.get_derived(&cache_key) {
        return Ok(Value::Grid((*cached).clone()));
    }

    let use_streaming = (t1 - t0 + 1) > 16;
    let mut acc: Option<StreamingAccumulator> = None;
    for t in t0..=t1 {
        let step_val = eval_value(
            &args[0],
            provider,
            EvalCoords { t, ..coords },
            use_streaming,
        )?;
        match step_val {
            Value::Scalar(s) => {
                return Ok(Value::Scalar(s));
            }
            Value::Grid(g) => {
                let a = acc.get_or_insert_with(|| {
                    StreamingAccumulator::new(g.width, g.height, ReductionOp::Mean)
                });
                a.push(&g)?;
            }
        }
    }

    let acc = acc.ok_or_else(|| ExprError::InvalidArgument {
        func: fname.to_string(),
        message: "empty rolling window".to_string(),
    })?;
    let out = acc.finalize(ReductionOp::Mean);
    provider.put_derived(cache_key, Arc::new(out.clone()));
    Ok(Value::Grid(out))
}

fn reduction_cache_key(
    op: ReductionOp,
    axis: LogicalAxis,
    inner: &Expr,
    coords: EvalCoords,
) -> String {
    match axis {
        LogicalAxis::T => format!("red:{}:t:z={}:e={}:{}", op.tag(), coords.z, coords.e, inner),
        LogicalAxis::Z => format!("red:{}:z:t={}:e={}:{}", op.tag(), coords.t, coords.e, inner),
        LogicalAxis::E => format!("red:{}:e:t={}:z={}:{}", op.tag(), coords.t, coords.z, inner),
        other => format!(
            "red:{}:{}:t={}:z={}:e={}:{}",
            op.tag(),
            other.as_str(),
            coords.t,
            coords.z,
            coords.e,
            inner
        ),
    }
}

fn eval_axis_reduction(
    fname: &str,
    op: ReductionOp,
    axis: LogicalAxis,
    args: &[Expr],
    provider: &dyn SliceProvider,
    coords: EvalCoords,
) -> Result<Value, ExprError> {
    if args.len() != 1 {
        return Err(ExprError::ArityMismatch {
            func: fname.to_string(),
            expected: 1,
            got: args.len(),
        });
    }
    let inner = &args[0];
    let cache_key = reduction_cache_key(op, axis, inner, coords);
    if let Some(cached) = provider.get_derived(&cache_key) {
        return Ok(Value::Grid((*cached).clone()));
    }

    let (t_len, z_len, e_len) = provider.axis_lens();
    let axis_len = match axis {
        LogicalAxis::T => t_len,
        LogicalAxis::Z => z_len,
        LogicalAxis::E => e_len,
        _ => 1,
    };
    if axis_len == 0 {
        return Err(ExprError::InvalidArgument {
            func: fname.to_string(),
            message: format!("cannot reduce empty axis '{}'", axis.as_str()),
        });
    }

    let use_streaming = axis_len > 16;
    let mut acc: Option<StreamingAccumulator> = None;

    for k in 0..axis_len {
        let step_coords = match axis {
            LogicalAxis::T => EvalCoords { t: k, ..coords },
            LogicalAxis::Z => EvalCoords { z: k, ..coords },
            LogicalAxis::E => EvalCoords { e: k, ..coords },
            _ => coords,
        };
        let step_val = eval_value(inner, provider, step_coords, use_streaming)?;
        match step_val {
            Value::Scalar(s) => {
                let res = match op {
                    ReductionOp::Mean | ReductionOp::Min | ReductionOp::Max => s,
                    ReductionOp::Std | ReductionOp::Var | ReductionOp::Range => 0.0,
                    ReductionOp::Sum => s * (axis_len as f32),
                };
                return Ok(Value::Scalar(res));
            }
            Value::Grid(g) => {
                let a = acc.get_or_insert_with(|| StreamingAccumulator::new(g.width, g.height, op));
                a.push(&g)?;
            }
        }
    }

    let acc = acc.ok_or_else(|| ExprError::InvalidArgument {
        func: fname.to_string(),
        message: "reduction produced no slices".to_string(),
    })?;

    if matches!(op, ReductionOp::Std | ReductionOp::Var) {
        let mean_slice = acc.finalize(ReductionOp::Mean);
        let mean_key = reduction_cache_key(ReductionOp::Mean, axis, inner, coords);
        provider.put_derived(mean_key, Arc::new(mean_slice));
    }

    let result = acc.finalize(op);
    provider.put_derived(cache_key, Arc::new(result.clone()));
    Ok(Value::Grid(result))
}

fn eval_axis_anomaly(
    fname: &str,
    axis: LogicalAxis,
    standardize: bool,
    args: &[Expr],
    provider: &dyn SliceProvider,
    coords: EvalCoords,
    streaming: bool,
) -> Result<Value, ExprError> {
    if args.len() != 1 {
        return Err(ExprError::ArityMismatch {
            func: fname.to_string(),
            expected: 1,
            got: args.len(),
        });
    }
    let cur = eval_value(&args[0], provider, coords, streaming)?;
    if standardize {
        let std_val = eval_axis_reduction(fname, ReductionOp::Std, axis, args, provider, coords)?;
        let mean_val = eval_axis_reduction(fname, ReductionOp::Mean, axis, args, provider, coords)?;
        let diff_val = eval_binary(BinaryOp::Sub, cur, mean_val)?;
        match (diff_val, std_val) {
            (Value::Scalar(_), Value::Scalar(_)) => Ok(Value::Scalar(f32::NAN)),
            (Value::Grid(dg), Value::Grid(sg)) => {
                let (dg, sg) = align_grids_with_auto_destagger(dg, sg)?;
                let data = dg
                    .data
                    .iter()
                    .zip(sg.data.iter())
                    .map(|(&d, &s)| {
                        if d.is_finite() && s.is_finite() && s > 1e-12 {
                            d / s
                        } else {
                            f32::NAN
                        }
                    })
                    .collect();
                Ok(Value::Grid(Slice2D::new(dg.width, dg.height, data)))
            }
            (Value::Grid(dg), Value::Scalar(s)) => {
                let data = dg
                    .data
                    .into_iter()
                    .map(|d| {
                        if d.is_finite() && s.is_finite() && s > 1e-12 {
                            d / s
                        } else {
                            f32::NAN
                        }
                    })
                    .collect();
                Ok(Value::Grid(Slice2D::new(dg.width, dg.height, data)))
            }
            (Value::Scalar(_), Value::Grid(sg)) => Ok(Value::Grid(Slice2D::new(
                sg.width,
                sg.height,
                vec![f32::NAN; sg.data.len()],
            ))),
        }
    } else {
        let mean_val = eval_axis_reduction(fname, ReductionOp::Mean, axis, args, provider, coords)?;
        eval_binary(BinaryOp::Sub, cur, mean_val)
    }
}

struct StreamingAccumulator {
    width: usize,
    height: usize,
    op: ReductionOp,
    count: Vec<u32>,
    mean: Vec<f64>,
    m2: Vec<f64>,
    sum: Vec<f64>,
    min_v: Vec<f64>,
    max_v: Vec<f64>,
}

impl StreamingAccumulator {
    fn new(width: usize, height: usize, op: ReductionOp) -> Self {
        let n = width * height;
        let need_mean = matches!(op, ReductionOp::Mean | ReductionOp::Std | ReductionOp::Var);
        let need_m2 = matches!(op, ReductionOp::Std | ReductionOp::Var);
        let need_sum = matches!(op, ReductionOp::Sum);
        let need_min = matches!(op, ReductionOp::Min | ReductionOp::Range);
        let need_max = matches!(op, ReductionOp::Max | ReductionOp::Range);
        Self {
            width,
            height,
            op,
            count: vec![0; n],
            mean: if need_mean { vec![0.0; n] } else { Vec::new() },
            m2: if need_m2 { vec![0.0; n] } else { Vec::new() },
            sum: if need_sum { vec![0.0; n] } else { Vec::new() },
            min_v: if need_min {
                vec![f64::INFINITY; n]
            } else {
                Vec::new()
            },
            max_v: if need_max {
                vec![f64::NEG_INFINITY; n]
            } else {
                Vec::new()
            },
        }
    }

    fn push(&mut self, slice: &Slice2D) -> Result<(), ExprError> {
        if slice.width != self.width || slice.height != self.height {
            return Err(ExprError::ShapeMismatch {
                lhs: (self.width, self.height),
                rhs: (slice.width, slice.height),
            });
        }
        let n = slice.data.len();
        match self.op {
            ReductionOp::Mean => {
                for idx in 0..n {
                    let v = slice.data[idx];
                    if v.is_finite() {
                        let c = self.count[idx] + 1;
                        self.count[idx] = c;
                        let d = f64::from(v);
                        self.mean[idx] += (d - self.mean[idx]) / f64::from(c);
                    }
                }
            }
            ReductionOp::Std | ReductionOp::Var => {
                for idx in 0..n {
                    let v = slice.data[idx];
                    if v.is_finite() {
                        let c = self.count[idx] + 1;
                        self.count[idx] = c;
                        let d = f64::from(v);
                        let delta = d - self.mean[idx];
                        self.mean[idx] += delta / f64::from(c);
                        let delta2 = d - self.mean[idx];
                        self.m2[idx] += delta * delta2;
                    }
                }
            }
            ReductionOp::Sum => {
                for idx in 0..n {
                    let v = slice.data[idx];
                    if v.is_finite() {
                        self.count[idx] += 1;
                        self.sum[idx] += f64::from(v);
                    }
                }
            }
            ReductionOp::Min => {
                for idx in 0..n {
                    let v = slice.data[idx];
                    if v.is_finite() {
                        self.count[idx] += 1;
                        let d = f64::from(v);
                        if d < self.min_v[idx] {
                            self.min_v[idx] = d;
                        }
                    }
                }
            }
            ReductionOp::Max => {
                for idx in 0..n {
                    let v = slice.data[idx];
                    if v.is_finite() {
                        self.count[idx] += 1;
                        let d = f64::from(v);
                        if d > self.max_v[idx] {
                            self.max_v[idx] = d;
                        }
                    }
                }
            }
            ReductionOp::Range => {
                for idx in 0..n {
                    let v = slice.data[idx];
                    if v.is_finite() {
                        self.count[idx] += 1;
                        let d = f64::from(v);
                        if d < self.min_v[idx] {
                            self.min_v[idx] = d;
                        }
                        if d > self.max_v[idx] {
                            self.max_v[idx] = d;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn finalize(&self, out_op: ReductionOp) -> Slice2D {
        let n = self.width * self.height;
        let mut out = Vec::with_capacity(n);
        for idx in 0..n {
            let c = self.count[idx];
            if c == 0 {
                out.push(f32::NAN);
                continue;
            }
            let val = match out_op {
                ReductionOp::Mean => self.mean[idx],
                ReductionOp::Var => (self.m2[idx] / f64::from(c)).max(0.0),
                ReductionOp::Std => (self.m2[idx] / f64::from(c)).max(0.0).sqrt(),
                ReductionOp::Sum => self.sum[idx],
                ReductionOp::Min => self.min_v[idx],
                ReductionOp::Max => self.max_v[idx],
                ReductionOp::Range => self.max_v[idx] - self.min_v[idx],
            };
            out.push(val as f32);
        }
        Slice2D::new(self.width, self.height, out)
    }
}

fn nan_like_value(val: Value) -> Value {
    match val {
        Value::Scalar(_) => Value::Scalar(f32::NAN),
        Value::Grid(g) => Value::Grid(Slice2D::new(
            g.width,
            g.height,
            vec![f32::NAN; g.data.len()],
        )),
    }
}

pub fn destagger_slice(slice: &Slice2D, axis: LogicalAxis) -> Result<Slice2D, ExprError> {
    match axis {
        LogicalAxis::X => {
            if slice.width < 2 {
                return Err(ExprError::InvalidArgument {
                    func: "destagger".to_string(),
                    message: "grid width must be >= 2 for X destaggering".to_string(),
                });
            }
            let new_w = slice.width - 1;
            let mut out = Vec::with_capacity(new_w * slice.height);
            for j in 0..slice.height {
                let row = j * slice.width;
                for i in 0..new_w {
                    out.push(0.5 * (slice.data[row + i] + slice.data[row + i + 1]));
                }
            }
            Ok(Slice2D::new(new_w, slice.height, out))
        }
        LogicalAxis::Y => {
            if slice.height < 2 {
                return Err(ExprError::InvalidArgument {
                    func: "destagger".to_string(),
                    message: "grid height must be >= 2 for Y destaggering".to_string(),
                });
            }
            let new_h = slice.height - 1;
            let mut out = Vec::with_capacity(slice.width * new_h);
            for j in 0..new_h {
                let row0 = j * slice.width;
                let row1 = (j + 1) * slice.width;
                for i in 0..slice.width {
                    out.push(0.5 * (slice.data[row0 + i] + slice.data[row1 + i]));
                }
            }
            Ok(Slice2D::new(slice.width, new_h, out))
        }
        other => Err(ExprError::InvalidArgument {
            func: "destagger".to_string(),
            message: format!("cannot destagger horizontal slice along axis {other:?}"),
        }),
    }
}

fn align_grids_with_auto_destagger(
    mut a: Slice2D,
    mut b: Slice2D,
) -> Result<(Slice2D, Slice2D), ExprError> {
    if a.width == b.width + 1 {
        a = destagger_slice(&a, LogicalAxis::X)?;
    } else if b.width == a.width + 1 {
        b = destagger_slice(&b, LogicalAxis::X)?;
    }

    if a.height == b.height + 1 {
        a = destagger_slice(&a, LogicalAxis::Y)?;
    } else if b.height == a.height + 1 {
        b = destagger_slice(&b, LogicalAxis::Y)?;
    }

    if a.width != b.width || a.height != b.height {
        return Err(ExprError::ShapeMismatch {
            lhs: (a.width, a.height),
            rhs: (b.width, b.height),
        });
    }
    Ok((a, b))
}

fn expect_scalar(val: Value, ctx: &str) -> Result<f32, ExprError> {
    match val {
        Value::Scalar(s) => Ok(s),
        Value::Grid(_) => Err(ExprError::InvalidArgument {
            func: ctx.to_string(),
            message: "expected scalar constant, got 2D grid".to_string(),
        }),
    }
}
