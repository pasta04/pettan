//! The adjustment parameter table (spec 01 §6.1): the single definition of names, ranges,
//! defaults and steps, shared by commands, the GUI and the Stream Deck plugin.

use crate::error::{Error, Result};
use crate::model::{Adjustments, BinarizeMethod};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamKind {
    Number,
    Bool,
    Enum(&'static [&'static str]),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParamSpec {
    pub name: &'static str,
    pub kind: ParamKind,
    /// Bool uses 0/1, Enum uses indices.
    pub min: f32,
    pub max: f32,
    pub default: f32,
    /// One step in internal units (wheel notch, dial tick).
    pub step: f32,
    /// Displayed value = internal value × display_scale.
    pub display_scale: f32,
    pub digits: u8,
}

const fn num(name: &'static str, min: f32, max: f32, default: f32) -> ParamSpec {
    ParamSpec {
        name,
        kind: ParamKind::Number,
        min,
        max,
        default,
        step: 1.0,
        display_scale: 1.0,
        digits: 0,
    }
}

const fn boolean(name: &'static str) -> ParamSpec {
    ParamSpec {
        name,
        kind: ParamKind::Bool,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        step: 1.0,
        display_scale: 1.0,
        digits: 0,
    }
}

pub const BINARIZE_METHODS: &[&str] = &["fixed", "adaptive"];

pub const PARAMS: &[ParamSpec] = &[
    ParamSpec {
        step: 0.05,
        digits: 2,
        ..num("exposure", -5.0, 5.0, 0.0)
    },
    num("brightness", -100.0, 100.0, 0.0),
    num("contrast", -100.0, 100.0, 0.0),
    num("highlights", -100.0, 100.0, 0.0),
    num("shadows", -100.0, 100.0, 0.0),
    ParamSpec {
        step: 1.0 / 255.0,
        display_scale: 255.0,
        ..num("black_point", 0.0, 1.0, 0.0)
    },
    ParamSpec {
        step: 1.0 / 255.0,
        display_scale: 255.0,
        ..num("white_point", 0.0, 1.0, 1.0)
    },
    ParamSpec {
        step: 0.01,
        digits: 2,
        ..num("gamma", 0.1, 10.0, 1.0)
    },
    num("temperature", -100.0, 100.0, 0.0),
    num("tint", -100.0, 100.0, 0.0),
    num("saturation", -100.0, 100.0, 0.0),
    num("vibrance", -100.0, 100.0, 0.0),
    num("hue", -180.0, 180.0, 0.0),
    num("sharpen", 0.0, 100.0, 0.0),
    num("denoise", 0.0, 100.0, 0.0),
    boolean("grayscale"),
    boolean("invert"),
    boolean("binarize.enabled"),
    ParamSpec {
        kind: ParamKind::Enum(BINARIZE_METHODS),
        max: 1.0,
        ..boolean("binarize.method")
    },
    num("binarize.threshold", 0.0, 255.0, 128.0),
    num("binarize.radius", 2.0, 200.0, 25.0),
    num("binarize.offset", -64.0, 64.0, 10.0),
    num("binarize.softness", 0.0, 100.0, 0.0),
];

/// Minimum gap kept between black and white points.
pub const LEVEL_GAP: f32 = 1.0 / 255.0;

pub fn spec(name: &str) -> Option<&'static ParamSpec> {
    PARAMS.iter().find(|p| p.name == name)
}

fn spec_or_err(name: &str) -> Result<&'static ParamSpec> {
    spec(name).ok_or_else(|| Error::invalid(format!("不明な調整パラメータです: {name}")))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamValue {
    Number(f32),
    Bool(bool),
    Enum(usize),
}

/// An f32 as JSON using its shortest decimal form (0.05, not 0.05000000074505806).
pub fn f32_json(v: f32) -> Value {
    format!("{v}")
        .parse::<f64>()
        .map(|x| json!(x))
        .unwrap_or(Value::Null)
}

impl ParamValue {
    pub fn to_json(self, spec: &ParamSpec) -> Value {
        match (self, spec.kind) {
            (ParamValue::Number(v), _) => f32_json(v),
            (ParamValue::Bool(b), _) => json!(b),
            (ParamValue::Enum(i), ParamKind::Enum(values)) => json!(values[i]),
            (ParamValue::Enum(i), _) => json!(i),
        }
    }
}

fn number_mut<'a>(a: &'a mut Adjustments, name: &str) -> Option<&'a mut f32> {
    Some(match name {
        "exposure" => &mut a.exposure,
        "brightness" => &mut a.brightness,
        "contrast" => &mut a.contrast,
        "highlights" => &mut a.highlights,
        "shadows" => &mut a.shadows,
        "black_point" => &mut a.black_point,
        "white_point" => &mut a.white_point,
        "gamma" => &mut a.gamma,
        "temperature" => &mut a.temperature,
        "tint" => &mut a.tint,
        "saturation" => &mut a.saturation,
        "vibrance" => &mut a.vibrance,
        "hue" => &mut a.hue,
        "sharpen" => &mut a.sharpen,
        "denoise" => &mut a.denoise,
        "binarize.threshold" => &mut a.binarize.threshold,
        "binarize.radius" => &mut a.binarize.radius,
        "binarize.offset" => &mut a.binarize.offset,
        "binarize.softness" => &mut a.binarize.softness,
        _ => return None,
    })
}

fn bool_mut<'a>(a: &'a mut Adjustments, name: &str) -> Option<&'a mut bool> {
    Some(match name {
        "grayscale" => &mut a.grayscale,
        "invert" => &mut a.invert,
        "binarize.enabled" => &mut a.binarize.enabled,
        _ => return None,
    })
}

pub fn get(a: &Adjustments, name: &str) -> Result<ParamValue> {
    let mut copy = a.clone();
    if let Some(v) = number_mut(&mut copy, name) {
        return Ok(ParamValue::Number(*v));
    }
    if let Some(v) = bool_mut(&mut copy, name) {
        return Ok(ParamValue::Bool(*v));
    }
    if name == "binarize.method" {
        return Ok(ParamValue::Enum(match a.binarize.method {
            BinarizeMethod::Fixed => 0,
            BinarizeMethod::Adaptive => 1,
        }));
    }
    Err(Error::invalid(format!("不明な調整パラメータです: {name}")))
}

/// Sets one parameter, clamping numbers into range. Does not apply the black/white gap rule.
fn set_raw(a: &mut Adjustments, name: &str, v: ParamValue) -> Result<()> {
    let spec = spec_or_err(name)?;
    match (spec.kind, v) {
        (ParamKind::Number, ParamValue::Number(x)) => {
            if !x.is_finite() {
                return Err(Error::invalid(format!("{name} に有限の数値を指定してください")));
            }
            *number_mut(a, name).expect("table and accessors agree") = x.clamp(spec.min, spec.max);
        }
        (ParamKind::Bool, ParamValue::Bool(b)) => *bool_mut(a, name).expect("table and accessors agree") = b,
        (ParamKind::Enum(_), ParamValue::Enum(i)) => {
            a.binarize.method = if i == 0 {
                BinarizeMethod::Fixed
            } else {
                BinarizeMethod::Adaptive
            };
        }
        _ => return Err(Error::invalid(format!("{name} の値の型が違います"))),
    }
    Ok(())
}

/// Keeps `white_point − black_point ≥ 1/255`, moving whichever side(s) the command changed.
fn enforce_level_gap(a: &mut Adjustments, black_changed: bool, white_changed: bool) {
    if a.white_point - a.black_point >= LEVEL_GAP - 1e-7 {
        return;
    }
    if black_changed && !white_changed {
        a.black_point = (a.white_point - LEVEL_GAP).max(0.0);
        if a.white_point - a.black_point < LEVEL_GAP - 1e-7 {
            a.white_point = a.black_point + LEVEL_GAP;
        }
    } else {
        a.white_point = a.black_point + LEVEL_GAP;
        if a.white_point > 1.0 {
            a.white_point = 1.0;
            a.black_point = 1.0 - LEVEL_GAP;
        }
    }
}

/// Sets one parameter with clamping and the level-gap rule.
pub fn set(a: &mut Adjustments, name: &str, v: ParamValue) -> Result<()> {
    set_raw(a, name, v)?;
    enforce_level_gap(a, name == "black_point", name == "white_point");
    Ok(())
}

fn parse_value(spec: &ParamSpec, v: &Value) -> Result<ParamValue> {
    let bad = || Error::invalid(format!("{} の値が不正です: {v}", spec.name));
    match spec.kind {
        ParamKind::Number => v.as_f64().map(|x| ParamValue::Number(x as f32)).ok_or_else(bad),
        ParamKind::Bool => v.as_bool().map(ParamValue::Bool).ok_or_else(bad),
        ParamKind::Enum(values) => v
            .as_str()
            .and_then(|s| values.iter().position(|x| *x == s))
            .map(ParamValue::Enum)
            .ok_or_else(|| {
                Error::invalid(format!(
                    "{} は {} のどれかを指定してください",
                    spec.name,
                    values.join(" / ")
                ))
            }),
    }
}

/// Applies a partial object such as `{"contrast": 20, "binarize": {"enabled": true}}`.
/// Returns the dotted names that were given. Nothing changes on error.
pub fn apply_partial(a: &mut Adjustments, values: &Value) -> Result<Vec<&'static str>> {
    let obj = values
        .as_object()
        .ok_or_else(|| Error::invalid("values にはオブジェクトを指定してください"))?;
    let mut next = a.clone();
    let mut names = Vec::new();
    for (key, v) in obj {
        if key == "binarize" {
            let sub = v
                .as_object()
                .ok_or_else(|| Error::invalid("binarize にはオブジェクトを指定してください"))?;
            for (k2, v2) in sub {
                let spec = spec_or_err(&format!("binarize.{k2}"))?;
                set_raw(&mut next, spec.name, parse_value(spec, v2)?)?;
                names.push(spec.name);
            }
        } else {
            let spec = spec_or_err(key)?;
            if spec.name.starts_with("binarize.") {
                return Err(Error::invalid(format!(
                    "{key} は binarize の中に指定してください"
                )));
            }
            set_raw(&mut next, spec.name, parse_value(spec, v)?)?;
            names.push(spec.name);
        }
    }
    enforce_level_gap(
        &mut next,
        names.contains(&"black_point"),
        names.contains(&"white_point"),
    );
    *a = next;
    Ok(names)
}

/// Relative change: numbers add `delta` and clamp, booleans toggle, enums cycle.
pub fn nudge(a: &mut Adjustments, name: &str, delta: f32) -> Result<ParamValue> {
    if !delta.is_finite() {
        return Err(Error::invalid("delta に有限の数値を指定してください"));
    }
    let next = match get(a, name)? {
        ParamValue::Number(v) => ParamValue::Number(v + delta),
        ParamValue::Bool(b) => ParamValue::Bool(!b),
        ParamValue::Enum(i) => ParamValue::Enum((i + 1) % BINARIZE_METHODS.len()),
    };
    set(a, name, next)?;
    get(a, name)
}

/// Resets the named parameters (all when `names` is `None`) to their defaults.
pub fn reset(a: &mut Adjustments, names: Option<&[String]>) -> Result<()> {
    match names {
        None => *a = Adjustments::default(),
        Some(list) => {
            let defaults = Adjustments::default();
            let mut next = a.clone();
            for n in list {
                let v = get(&defaults, n)?;
                set_raw(&mut next, n, v)?;
            }
            enforce_level_gap(&mut next, false, true);
            *a = next;
        }
    }
    Ok(())
}

/// The table as JSON, for `examples/dump_params.rs` and the Stream Deck plugin.
pub fn table_json() -> Value {
    Value::Array(
        PARAMS
            .iter()
            .map(|p| {
                let mut o = json!({
                    "name": p.name,
                    "kind": match p.kind { ParamKind::Number => "number", ParamKind::Bool => "bool", ParamKind::Enum(_) => "enum" },
                    "min": f32_json(p.min),
                    "max": f32_json(p.max),
                    "default": f32_json(p.default),
                    "step": f32_json(p.step),
                    "display_scale": f32_json(p.display_scale),
                    "digits": p.digits,
                });
                if let ParamKind::Enum(values) = p.kind {
                    o["values"] = json!(values);
                }
                o
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_matches_defaults() {
        let d = Adjustments::default();
        for p in PARAMS {
            let v = get(&d, p.name).unwrap();
            let as_f = match v {
                ParamValue::Number(x) => x,
                ParamValue::Bool(b) => b as u8 as f32,
                ParamValue::Enum(i) => i as f32,
            };
            assert_eq!(as_f, p.default, "{}", p.name);
            assert!(p.min <= p.default && p.default <= p.max, "{}", p.name);
        }
    }

    #[test]
    fn partial_update_clamps_and_reports() {
        let mut a = Adjustments::default();
        let names = apply_partial(
            &mut a,
            &json!({"contrast": 500, "binarize": {"enabled": true, "method": "adaptive"}}),
        )
        .unwrap();
        assert_eq!(a.contrast, 100.0);
        assert!(a.binarize.enabled);
        assert_eq!(a.binarize.method, BinarizeMethod::Adaptive);
        let mut names = names;
        names.sort();
        assert_eq!(names, vec!["binarize.enabled", "binarize.method", "contrast"]);
    }

    #[test]
    fn partial_update_is_atomic() {
        let mut a = Adjustments::default();
        assert!(apply_partial(&mut a, &json!({"contrast": 10, "bogus": 1})).is_err());
        assert_eq!(a, Adjustments::default());
        assert!(apply_partial(&mut a, &json!({"grayscale": 1})).is_err());
        assert!(apply_partial(&mut a, &json!({"binarize.threshold": 3})).is_err());
        assert!(apply_partial(&mut a, &json!({"binarize": {"method": "x"}})).is_err());
    }

    #[test]
    fn level_gap_moves_changed_side() {
        let mut a = Adjustments::default();
        apply_partial(&mut a, &json!({"white_point": 0.3})).unwrap();
        apply_partial(&mut a, &json!({"black_point": 0.9})).unwrap();
        assert!((a.black_point - (0.3 - LEVEL_GAP)).abs() < 1e-6);
        assert_eq!(a.white_point, 0.3);

        let mut a = Adjustments {
            black_point: 0.5,
            ..Default::default()
        };
        apply_partial(&mut a, &json!({"white_point": 0.1})).unwrap();
        assert!((a.white_point - (0.5 + LEVEL_GAP)).abs() < 1e-6);

        let mut a = Adjustments::default();
        apply_partial(&mut a, &json!({"black_point": 1.0, "white_point": 0.2})).unwrap();
        assert_eq!(a.white_point, 1.0);
        assert!((a.black_point - (1.0 - LEVEL_GAP)).abs() < 1e-6);
    }

    #[test]
    fn nudge_kinds() {
        let mut a = Adjustments::default();
        assert_eq!(nudge(&mut a, "exposure", 7.0).unwrap(), ParamValue::Number(5.0));
        assert_eq!(nudge(&mut a, "invert", -1.0).unwrap(), ParamValue::Bool(true));
        assert_eq!(
            nudge(&mut a, "binarize.method", 1.0).unwrap(),
            ParamValue::Enum(1)
        );
        assert_eq!(
            nudge(&mut a, "binarize.method", 1.0).unwrap(),
            ParamValue::Enum(0)
        );
        assert!(nudge(&mut a, "nope", 1.0).is_err());
        assert!(nudge(&mut a, "contrast", f32::NAN).is_err());
    }

    #[test]
    fn reset_some_and_all() {
        let mut a = Adjustments {
            contrast: 30.0,
            hue: 40.0,
            ..Default::default()
        };
        reset(&mut a, Some(&["contrast".to_string()])).unwrap();
        assert_eq!((a.contrast, a.hue), (0.0, 40.0));
        reset(&mut a, None).unwrap();
        assert!(a.is_identity());
    }

    #[test]
    fn table_json_shape() {
        let t = table_json();
        let arr = t.as_array().unwrap();
        assert_eq!(arr.len(), PARAMS.len());
        let m = arr.iter().find(|p| p["name"] == "binarize.method").unwrap();
        assert_eq!(m["values"], json!(["fixed", "adaptive"]));
    }
}
