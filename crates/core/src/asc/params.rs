//! A shader's `[params]` and `ramps`: what the header declares, and the
//! values the user picked in `config.toml`.

use std::fmt;

use toml::{Table, Value};

use super::{Problem, check_cell_char};
use crate::Rgb;

/// Most params a shader can declare.
pub const MAX_PARAMS: usize = 32;
/// Longest param or ramp name.
pub const MAX_NAME: usize = 32;
/// Longest label shown in the app.
pub const MAX_LABEL: usize = 32;
/// Most options of a `choice` param.
pub const MAX_OPTIONS: usize = 16;
/// Most ramps a shader can declare.
pub const MAX_RAMPS: usize = 16;
/// Most characters in one ramp.
pub const MAX_RAMP_CHARS: usize = 64;

/// Checks a param or ramp name: `[a-z][a-z0-9_]*`, at most 32 characters.
pub fn check_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let ok = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && name.len() <= MAX_NAME;
    if ok {
        Ok(())
    } else {
        Err(format!(
            "\"{name}\" must be a lowercase name like `speed` or `hot_color` \
             (a–z, 0–9 and _, starting with a letter, at most {MAX_NAME} characters)"
        ))
    }
}

/// A named character ramp from the header's `ramps`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ramp {
    pub name: String,
    /// Dark to bright; 1 to 64 characters.
    pub chars: String,
}

/// One entry of the header's `[params]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: String,
    /// Shown in the app; 1 to 32 characters.
    pub label: String,
    pub kind: ParamKind,
}

/// What kind of value a param holds, with its default and limits.
#[derive(Clone, Debug, PartialEq)]
pub enum ParamKind {
    Number {
        default: f32,
        min: f32,
        max: f32,
        step: Option<f32>,
    },
    Color {
        default: Rgb,
    },
    Toggle {
        default: bool,
    },
    Choice {
        /// Index into `options`.
        default: usize,
        options: Vec<String>,
    },
}

/// A param's value.
#[derive(Clone, Debug, PartialEq)]
pub enum ParamValue {
    Number(f32),
    Color(Rgb),
    Toggle(bool),
    /// Index into the param's options.
    Choice(usize),
}

impl fmt::Display for ParamValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParamValue::Number(v) => write!(f, "{v}"),
            ParamValue::Color(c) => write!(f, "{c}"),
            ParamValue::Toggle(b) => write!(f, "{b}"),
            ParamValue::Choice(i) => write!(f, "option {i}"),
        }
    }
}

impl Param {
    /// The `type` written in the header.
    pub fn type_name(&self) -> &'static str {
        match self.kind {
            ParamKind::Number { .. } => "number",
            ParamKind::Color { .. } => "color",
            ParamKind::Toggle { .. } => "toggle",
            ParamKind::Choice { .. } => "choice",
        }
    }

    pub fn default_value(&self) -> ParamValue {
        match &self.kind {
            ParamKind::Number { default, .. } => ParamValue::Number(*default),
            ParamKind::Color { default } => ParamValue::Color(*default),
            ParamKind::Toggle { default } => ParamValue::Toggle(*default),
            ParamKind::Choice { default, .. } => ParamValue::Choice(*default),
        }
    }

    /// Reads a value from `config.toml`. Out-of-range values and values of
    /// the wrong type are errors; the caller falls back to the default.
    pub fn value_from_toml(&self, v: &Value) -> Result<ParamValue, String> {
        let name = &self.name;
        match &self.kind {
            ParamKind::Number { min, max, .. } => {
                let n = number(v).ok_or_else(|| format!("`{name}` must be a number"))?;
                if !(*min..=*max).contains(&n) {
                    return Err(format!("`{name}` must be from {min} to {max}"));
                }
                Ok(ParamValue::Number(n))
            }
            ParamKind::Color { .. } => v
                .as_str()
                .and_then(Rgb::from_hex)
                .map(ParamValue::Color)
                .ok_or_else(|| format!("`{name}` must be a color like \"#ff8800\"")),
            ParamKind::Toggle { .. } => v
                .as_bool()
                .map(ParamValue::Toggle)
                .ok_or_else(|| format!("`{name}` must be true or false")),
            ParamKind::Choice { options, .. } => v
                .as_str()
                .and_then(|s| options.iter().position(|o| o == s))
                .map(ParamValue::Choice)
                .ok_or_else(|| format!("`{name}` must be one of {}", quoted(options))),
        }
    }

    /// The value as it is written in `config.toml`. `None` if it doesn't fit
    /// this param.
    pub fn value_to_toml(&self, value: &ParamValue) -> Option<Value> {
        match (&self.kind, value) {
            (ParamKind::Number { .. }, ParamValue::Number(n)) => Some(Value::Float(f64::from(*n))),
            (ParamKind::Color { .. }, ParamValue::Color(c)) => Some(Value::String(c.to_string())),
            (ParamKind::Toggle { .. }, ParamValue::Toggle(b)) => Some(Value::Boolean(*b)),
            (ParamKind::Choice { options, .. }, ParamValue::Choice(i)) => {
                options.get(*i).map(|o| Value::String(o.clone()))
            }
            _ => None,
        }
    }

    /// Parses one `[params]` entry from the header.
    pub(super) fn parse(
        name: &str,
        v: Value,
        line: usize,
        warnings: &mut Vec<Problem>,
    ) -> Result<Param, Problem> {
        let at = |m: String| Problem::at(line, m);
        check_name(name).map_err(|e| at(format!("param {e}")))?;
        let Value::Table(mut t) = v else {
            return Err(at(format!(
                "param `{name}` must be a table like {{ type = \"number\", ... }}"
            )));
        };
        let mut take = |key: &str| t.remove(key);
        let label = match take("label") {
            Some(Value::String(s)) if (1..=MAX_LABEL).contains(&s.chars().count()) => s,
            _ => {
                return Err(at(format!(
                    "param `{name}` needs a `label` of 1 to {MAX_LABEL} characters"
                )));
            }
        };
        let ty = match take("type") {
            Some(Value::String(s)) => s,
            _ => {
                return Err(at(format!(
                    "param `{name}` needs a `type`: number, color, toggle or choice"
                )));
            }
        };
        let default =
            take("default").ok_or_else(|| at(format!("param `{name}` needs a `default`")))?;
        let kind = match ty.as_str() {
            "number" => {
                let mut bound = |key: &str| {
                    take(key)
                        .as_ref()
                        .and_then(number)
                        .ok_or_else(|| at(format!("number param `{name}` needs a numeric `{key}`")))
                };
                let (min, max) = (bound("min")?, bound("max")?);
                let default = number(&default)
                    .ok_or_else(|| at(format!("param `{name}`: `default` must be a number")))?;
                if min >= max {
                    return Err(at(format!("param `{name}`: `min` must be less than `max`")));
                }
                if !(min..=max).contains(&default) {
                    return Err(at(format!(
                        "param `{name}`: `default` must be from `min` to `max`"
                    )));
                }
                let step = match take("step") {
                    None => None,
                    Some(v) => match number(&v) {
                        Some(s) if s > 0.0 && s <= max - min => Some(s),
                        _ => {
                            return Err(at(format!(
                                "param `{name}`: `step` must be above 0 and at most `max` - `min`"
                            )));
                        }
                    },
                };
                ParamKind::Number {
                    default,
                    min,
                    max,
                    step,
                }
            }
            "color" => ParamKind::Color {
                default: default.as_str().and_then(Rgb::from_hex).ok_or_else(|| {
                    at(format!(
                        "param `{name}`: `default` must be a color like \"#ff8800\""
                    ))
                })?,
            },
            "toggle" => ParamKind::Toggle {
                default: default.as_bool().ok_or_else(|| {
                    at(format!("param `{name}`: `default` must be true or false"))
                })?,
            },
            "choice" => {
                let bad = || {
                    at(format!(
                        "choice param `{name}` needs `options`: 1 to {MAX_OPTIONS} different \
                         strings of 1 to {MAX_LABEL} characters"
                    ))
                };
                let Some(Value::Array(items)) = take("options") else {
                    return Err(bad());
                };
                if items.len() > MAX_OPTIONS {
                    return Err(bad());
                }
                let mut options: Vec<String> = Vec::new();
                for item in items {
                    match item {
                        Value::String(s)
                            if (1..=MAX_LABEL).contains(&s.chars().count())
                                && !options.contains(&s) =>
                        {
                            options.push(s)
                        }
                        _ => return Err(bad()),
                    }
                }
                if options.is_empty() || options.len() > MAX_OPTIONS {
                    return Err(bad());
                }
                let default = default
                    .as_str()
                    .and_then(|d| options.iter().position(|o| o == d))
                    .ok_or_else(|| {
                        at(format!(
                            "param `{name}`: `default` must be one of {}",
                            quoted(&options)
                        ))
                    })?;
                ParamKind::Choice { default, options }
            }
            other => {
                return Err(at(format!(
                    "param `{name}` has unknown type \"{other}\" \
                     (expected number, color, toggle or choice)"
                )));
            }
        };
        for key in t.keys() {
            warnings.push(at(format!(
                "unknown key `{key}` in param `{name}` is ignored"
            )));
        }
        Ok(Param {
            name: name.to_owned(),
            label,
            kind,
        })
    }

    /// The canonical inline table written for this param.
    pub(super) fn to_toml_line(&self) -> String {
        let mut parts = vec![format!("type = \"{}\"", self.type_name())];
        match &self.kind {
            ParamKind::Number {
                default,
                min,
                max,
                step,
            } => {
                parts.push(format!("default = {}", float(*default)));
                parts.push(format!("min = {}", float(*min)));
                parts.push(format!("max = {}", float(*max)));
                if let Some(s) = step {
                    parts.push(format!("step = {}", float(*s)));
                }
            }
            ParamKind::Color { default } => parts.push(format!("default = \"{default}\"")),
            ParamKind::Toggle { default } => parts.push(format!("default = {default}")),
            ParamKind::Choice { default, options } => {
                parts.push(format!("default = {}", toml_str(&options[*default])));
                let list: Vec<String> = options.iter().map(|o| toml_str(o)).collect();
                parts.push(format!("options = [{}]", list.join(", ")));
            }
        }
        parts.push(format!("label = {}", toml_str(&self.label)));
        format!("{} = {{ {} }}", self.name, parts.join(", "))
    }

    /// Checks what the writer is about to emit.
    pub(super) fn validate(&self) -> Result<(), String> {
        check_name(&self.name).map_err(|e| format!("param {e}"))?;
        if !(1..=MAX_LABEL).contains(&self.label.chars().count()) {
            return Err(format!("param `{}` needs a label", self.name));
        }
        let ok = match &self.kind {
            ParamKind::Number {
                default,
                min,
                max,
                step,
            } => {
                min.is_finite()
                    && max.is_finite()
                    && default.is_finite()
                    && min < max
                    && (min..=max).contains(&default)
                    && step.is_none_or(|s| s.is_finite() && s > 0.0 && s <= max - min)
            }
            ParamKind::Color { .. } | ParamKind::Toggle { .. } => true,
            ParamKind::Choice { default, options } => {
                *default < options.len()
                    && options.len() <= MAX_OPTIONS
                    && options
                        .iter()
                        .all(|o| (1..=MAX_LABEL).contains(&o.chars().count()))
                    && options
                        .iter()
                        .enumerate()
                        .all(|(i, o)| !options[..i].contains(o))
            }
        };
        if ok {
            Ok(())
        } else {
            Err(format!("param `{}` has invalid limits", self.name))
        }
    }
}

/// Resolves the values of `params` from the user's table in `config.toml`
/// (`[params."<wallpaper>"]`). Missing values take the default; bad ones
/// take the default and produce a warning.
pub fn resolve_values(params: &[Param], user: Option<&Table>) -> (Vec<ParamValue>, Vec<String>) {
    let mut warnings = Vec::new();
    let values = params
        .iter()
        .map(|p| match user.and_then(|t| t.get(&p.name)) {
            None => p.default_value(),
            Some(v) => p.value_from_toml(v).unwrap_or_else(|e| {
                warnings.push(format!("{e}; using the default"));
                p.default_value()
            }),
        })
        .collect();
    if let Some(t) = user {
        for key in t.keys() {
            if !params.iter().any(|p| &p.name == key) {
                warnings.push(format!("the wallpaper has no param `{key}`; ignored"));
            }
        }
    }
    (values, warnings)
}

/// Parses the header's `ramps` table.
pub(super) fn parse_ramps(v: Value, line: usize) -> Result<Vec<Ramp>, Problem> {
    let at = |m: String| Problem::at(line, m);
    let Value::Table(t) = v else {
        return Err(at("`ramps` must be a table like { rain = \" .:|\" }".into()));
    };
    if t.len() > MAX_RAMPS {
        return Err(at(format!("at most {MAX_RAMPS} ramps")));
    }
    let mut ramps = Vec::new();
    for (name, v) in t {
        check_name(&name).map_err(|e| at(format!("ramp {e}")))?;
        let Value::String(chars) = v else {
            return Err(at(format!("ramp `{name}` must be a string")));
        };
        let n = chars.chars().count();
        if !(1..=MAX_RAMP_CHARS).contains(&n) {
            return Err(at(format!(
                "ramp `{name}` must have 1 to {MAX_RAMP_CHARS} characters"
            )));
        }
        for c in chars.chars() {
            check_cell_char(c).map_err(|e| at(format!("ramp `{name}`: {e}")))?;
        }
        ramps.push(Ramp { name, chars });
    }
    Ok(ramps)
}

pub(super) fn ramps_to_toml(ramps: &[Ramp]) -> String {
    let entries: Vec<String> = ramps
        .iter()
        .map(|r| format!("{} = {}", r.name, toml_str(&r.chars)))
        .collect();
    format!("{{ {} }}", entries.join(", "))
}

fn number(v: &Value) -> Option<f32> {
    let n = match v {
        Value::Integer(i) => *i as f64,
        Value::Float(f) => *f,
        _ => return None,
    };
    let n = n as f32;
    n.is_finite().then_some(n)
}

/// A TOML float that reads back as the same `f32`.
fn float(v: f32) -> String {
    let s = format!("{v}");
    if s.contains(['.', 'e', 'E']) {
        s
    } else {
        format!("{s}.0")
    }
}

fn quoted(options: &[String]) -> String {
    options
        .iter()
        .map(|o| format!("\"{o}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A basic TOML string on one physical line: a raw newline would let a
/// `---` inside a label end the header early.
fn toml_str(s: &str) -> String {
    super::write::toml_string(s)
}
