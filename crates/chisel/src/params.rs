//! Parametric `$param` engine for JSON model and shape recipes.
//!
//! Recipes can declare a `"params"` schema block and embed `"$name"` or
//! arithmetic expressions (`"0.5 * $height + 0.12"`, `"-0.5 * $width"`,
//! `"($height - 0.2) / 3"`) anywhere in JSON strings — object fields, array
//! elements, lathe profiles, or socket coordinates. [`apply_params`] evaluates
//! every parametric expression and collapses it directly into a JSON number.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Metadata and bounds for one tunable parameter of a recipe.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ParamSpec {
    pub default: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

/// Extract parameter specifications from `recipe["params"]` plus any implicit
/// `$ident` tokens referenced in string expressions across the recipe.
pub fn extract_params(recipe: &Value) -> BTreeMap<String, ParamSpec> {
    let mut out = declared_params(recipe);
    let mut implicit = Vec::new();
    collect_refs(recipe, &mut implicit);
    for name in implicit {
        out.entry(name.clone()).or_insert_with(|| ParamSpec {
            default: 1.0,
            min: None,
            max: None,
            step: None,
            unit: String::new(),
            label: name,
        });
    }
    out
}

fn declared_params(recipe: &Value) -> BTreeMap<String, ParamSpec> {
    let mut out = BTreeMap::new();
    let Some(obj) = recipe.get("params").and_then(Value::as_object) else {
        return out;
    };
    for (k, v) in obj {
        if let Some(num) = v.as_f64() {
            out.insert(
                k.clone(),
                ParamSpec {
                    default: num,
                    min: None,
                    max: None,
                    step: None,
                    unit: String::new(),
                    label: k.clone(),
                },
            );
        } else if let Ok(mut spec) = serde_json::from_value::<ParamSpec>(v.clone()) {
            if spec.label.is_empty() {
                spec.label = k.clone();
            }
            out.insert(k.clone(), spec);
        }
    }
    out
}

fn collect_refs(v: &Value, refs: &mut Vec<String>) {
    match v {
        Value::String(s) if s.contains('$') => {
            let bytes = s.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'$' {
                    i += 1;
                    let start = i;
                    while i < bytes.len() && is_ident_char(bytes[i], i == start) {
                        i += 1;
                    }
                    if i > start {
                        refs.push(s[start..i].to_string());
                    }
                } else {
                    i += 1;
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_refs(item, refs);
            }
        }
        Value::Object(map) => {
            for (k, val) in map {
                if k != "params" {
                    collect_refs(val, refs);
                }
            }
        }
        _ => {}
    }
}

fn is_ident_char(b: u8, first: bool) -> bool {
    if first {
        b.is_ascii_alphabetic() || b == b'_'
    } else {
        b.is_ascii_alphanumeric() || b == b'_'
    }
}

/// Substitute `$param` references and arithmetic expressions across `recipe`
/// using `"params"` defaults overridden by `overrides`, returning a concrete
/// JSON value with `"params"` stripped and expressions collapsed to numbers.
pub fn apply_params(recipe: &Value, overrides: &BTreeMap<String, f64>) -> Result<Value, String> {
    let declared = declared_params(recipe);
    let mut env: BTreeMap<String, f64> = BTreeMap::new();
    for (k, spec) in &declared {
        env.insert(k.clone(), clamp_spec(spec.default, spec));
    }
    for (k, &val) in overrides {
        if !val.is_finite() {
            return Err(format!("parameter '{k}' override must be finite"));
        }
        let v = match declared.get(k) {
            Some(spec) => clamp_spec(val, spec),
            None => val,
        };
        env.insert(k.clone(), v);
    }
    let mut out = substitute_value(recipe, &env, true)?;
    if let Value::Object(map) = &mut out {
        map.remove("params");
    }
    Ok(out)
}

fn clamp_spec(mut v: f64, spec: &ParamSpec) -> f64 {
    if let Some(lo) = spec.min {
        v = v.max(lo);
    }
    if let Some(hi) = spec.max {
        v = v.min(hi);
    }
    v
}

fn substitute_value(v: &Value, env: &BTreeMap<String, f64>, root: bool) -> Result<Value, String> {
    match v {
        Value::String(s) if has_param_token(s) => {
            let val = eval_expr(s, env)?;
            if !val.is_finite() {
                return Err(format!("expression '{s}' evaluated to non-finite {val}"));
            }
            if (val - val.round()).abs() < 1e-9 && val >= (i64::MIN as f64) && val <= (i64::MAX as f64) {
                return Ok(serde_json::json!(val.round() as i64));
            }
            let num = serde_json::Number::from_f64(val)
                .ok_or_else(|| format!("expression '{s}' evaluated to non-finite {val}"))?;
            Ok(Value::Number(num))
        }
        Value::Array(arr) => {
            let mut next = Vec::with_capacity(arr.len());
            for item in arr {
                next.push(substitute_value(item, env, false)?);
            }
            Ok(Value::Array(next))
        }
        Value::Object(map) => {
            let mut next = serde_json::Map::with_capacity(map.len());
            for (k, val) in map {
                if root && k == "params" {
                    continue;
                }
                next.insert(k.clone(), substitute_value(val, env, false)?);
            }
            Ok(Value::Object(next))
        }
        other => Ok(other.clone()),
    }
}

fn has_param_token(s: &str) -> bool {
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() && is_ident_char(bytes[i + 1], true) {
            return true;
        }
    }
    false
}

struct ExprParser<'a> {
    s: &'a [u8],
    raw: &'a str,
    pos: usize,
    env: &'a BTreeMap<String, f64>,
}

fn eval_expr(raw: &str, env: &BTreeMap<String, f64>) -> Result<f64, String> {
    let mut p = ExprParser {
        s: raw.as_bytes(),
        raw,
        pos: 0,
        env,
    };
    let v = p.parse_add()?;
    p.skip_ws();
    if p.pos != p.s.len() {
        return Err(format!(
            "unexpected trailing '{}' in expression '{}'",
            &raw[p.pos..],
            raw
        ));
    }
    if !v.is_finite() {
        return Err(format!("expression '{raw}' produced non-finite value"));
    }
    Ok(v)
}

impl<'a> ExprParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.s.len() && self.s[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.s.get(self.pos).copied()
    }

    fn parse_add(&mut self) -> Result<f64, String> {
        let mut lhs = self.parse_mul()?;
        while let Some(op) = self.peek() {
            if op == b'+' || op == b'-' {
                self.pos += 1;
                let rhs = self.parse_mul()?;
                lhs = if op == b'+' { lhs + rhs } else { lhs - rhs };
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<f64, String> {
        let mut lhs = self.parse_unary()?;
        while let Some(op) = self.peek() {
            if op == b'*' || op == b'/' {
                self.pos += 1;
                let rhs = self.parse_unary()?;
                if op == b'/' {
                    if rhs.abs() < 1e-15 {
                        return Err(format!("division by zero in '{}'", self.raw));
                    }
                    lhs /= rhs;
                } else {
                    lhs *= rhs;
                }
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(b'+') => {
                self.pos += 1;
                self.parse_unary()
            }
            Some(b'-') => {
                self.pos += 1;
                Ok(-self.parse_unary()?)
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<f64, String> {
        self.skip_ws();
        let Some(&b) = self.s.get(self.pos) else {
            return Err(format!("unexpected end of expression '{}'", self.raw));
        };
        if b == b'(' {
            self.pos += 1;
            let val = self.parse_add()?;
            if self.peek() != Some(b')') {
                return Err(format!("missing ')' in '{}'", self.raw));
            }
            self.pos += 1;
            return Ok(val);
        }
        if b == b'$' {
            self.pos += 1;
            let start = self.pos;
            while self.pos < self.s.len() && is_ident_char(self.s[self.pos], self.pos == start) {
                self.pos += 1;
            }
            if self.pos == start {
                return Err(format!("bare '$' without parameter name in '{}'", self.raw));
            }
            let name = &self.raw[start..self.pos];
            return self
                .env
                .get(name)
                .copied()
                .ok_or_else(|| format!("unknown parameter '${name}' in '{}'", self.raw));
        }
        if is_ident_char(b, true) {
            let start = self.pos;
            while self.pos < self.s.len() && is_ident_char(self.s[self.pos], false) {
                self.pos += 1;
            }
            let func = &self.raw[start..self.pos];
            if self.peek() != Some(b'(') {
                return Err(format!(
                    "unexpected identifier '{func}' (did you mean '${func}'?) in '{}'",
                    self.raw
                ));
            }
            self.pos += 1;
            let mut args = vec![self.parse_add()?];
            while self.peek() == Some(b',') {
                self.pos += 1;
                args.push(self.parse_add()?);
            }
            if self.peek() != Some(b')') {
                return Err(format!("missing ')' after {func}(...) in '{}'", self.raw));
            }
            self.pos += 1;
            return match (func, args.as_slice()) {
                ("abs", [x]) => Ok(x.abs()),
                ("sqrt", [x]) if *x >= 0.0 => Ok(x.sqrt()),
                ("sin", [x]) => Ok(x.sin()),
                ("cos", [x]) => Ok(x.cos()),
                ("floor", [x]) => Ok(x.floor()),
                ("ceil", [x]) => Ok(x.ceil()),
                ("round", [x]) => Ok(x.round()),
                ("min", [a, b]) => Ok(a.min(*b)),
                ("max", [a, b]) => Ok(a.max(*b)),
                _ => Err(format!(
                    "unsupported function call '{func}' with {} arg(s) in '{}'",
                    args.len(),
                    self.raw
                )),
            };
        }
        // Numeric literal (float or scientific notation).
        let start = self.pos;
        let mut saw_digit = false;
        while self.pos < self.s.len() && self.s[self.pos].is_ascii_digit() {
            self.pos += 1;
            saw_digit = true;
        }
        if self.pos < self.s.len() && self.s[self.pos] == b'.' {
            self.pos += 1;
            while self.pos < self.s.len() && self.s[self.pos].is_ascii_digit() {
                self.pos += 1;
                saw_digit = true;
            }
        }
        if saw_digit
            && self.pos < self.s.len()
            && (self.s[self.pos] == b'e' || self.s[self.pos] == b'E')
        {
            self.pos += 1;
            if self.pos < self.s.len()
                && (self.s[self.pos] == b'+' || self.s[self.pos] == b'-')
            {
                self.pos += 1;
            }
            while self.pos < self.s.len() && self.s[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
        }
        if !saw_digit {
            return Err(format!(
                "expected number or '$param' at '{}' in '{}'",
                &self.raw[start..],
                self.raw
            ));
        }
        self.raw[start..self.pos]
            .parse::<f64>()
            .map_err(|e| format!("invalid number in '{}': {e}", self.raw))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_and_evaluates_arithmetic_params_into_numbers() {
        let recipe: Value = serde_json::json!({
            "name": "pedestal",
            "params": {
                "height": { "default": 2.0, "min": 0.4, "max": 5.0, "step": 0.1, "unit": "m", "label": "Height" },
                "width": 0.8
            },
            "nodes": [
                {
                    "prim": "box",
                    "w": "$width",
                    "h": "$height",
                    "d": "$width",
                    "y": "0.5 * $height"
                },
                {
                    "prim": "box",
                    "w": "1.25 * $width",
                    "h": 0.12,
                    "d": "1.25 * $width",
                    "y": "$height + 0.06",
                    "x": "-0.5 * $width + 0.5 * $width"
                }
            ]
        });

        let specs = extract_params(&recipe);
        assert_eq!(specs.len(), 2);
        assert_eq!(specs["height"].default, 2.0);
        assert_eq!(specs["height"].unit, "m");
        assert_eq!(specs["width"].default, 0.8);

        let mut ov = BTreeMap::new();
        ov.insert("height".to_string(), 3.0);
        let concrete = apply_params(&recipe, &ov).unwrap();
        assert!(concrete.get("params").is_none(), "params stripped");
        assert_eq!(concrete["nodes"][0]["h"].as_f64().unwrap(), 3.0);
        assert_eq!(concrete["nodes"][0]["y"].as_f64().unwrap(), 1.5);
        assert!((concrete["nodes"][1]["y"].as_f64().unwrap() - 3.06).abs() < 1e-6);

        let model: infinite_manifest::model::Model = serde_json::from_value(concrete).unwrap();
        model.validate().unwrap();
    }

    #[test]
    fn rejects_unknown_parameters_and_bad_syntax() {
        let bad: Value = serde_json::json!({
            "nodes": [{ "prim": "sphere", "r": "0.5 * $missing" }]
        });
        assert!(apply_params(&bad, &BTreeMap::new()).is_err());

        let syntax: Value = serde_json::json!({
            "params": { "r": 1.0 },
            "nodes": [{ "prim": "sphere", "r": "0.5 * $r +" }]
        });
        assert!(apply_params(&syntax, &BTreeMap::new()).is_err());
    }
}
