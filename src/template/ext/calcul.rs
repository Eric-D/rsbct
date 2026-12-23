//! `calcul` filter: arithmetic with byte units (`1g / 2` gives `512m`)

use exmex::{Express, FlatEx, FloatOpsFactory, MakeOperators, Operator};
use regex::{Captures, Regex};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;
use tera::{Kwargs, State, TeraResult};

use crate::redact::show_values;
use crate::static_regex;

static UNIT_RE: LazyLock<Regex> = LazyLock::new(|| {
    static_regex(
        r"(?i)(\d+(?:\.\d+)?)\s*(bytes?|kibibytes?|mebibytes?|gibibytes?|tebibytes?|[kmgt]ib|[kmgt]b|[kmgt]|b)\b",
    )
});

/// Replaces the quantities with a unit (`512m`) by their value in bytes, and
/// returns the smallest unit used (the result is expressed in it)
fn replace_units(expr: &str) -> (String, Option<(f64, String)>) {
    let mut min_multiplier: Option<f64> = None;
    let mut min_unit_str: Option<String> = None;

    let replaced = UNIT_RE
        .replace_all(expr, |caps: &Captures| {
            let val: f64 = caps[1].parse().unwrap_or(0.0);
            let unit_str = &caps[2];
            let multiplier: f64 = match unit_str.to_lowercase().as_str() {
                "b" | "byte" | "bytes" => 1.0,
                "k" | "kb" | "kib" | "kibibyte" | "kibibytes" => 1024.0,
                "m" | "mb" | "mib" | "mebibyte" | "mebibytes" => 1024.0 * 1024.0,
                "g" | "gb" | "gib" | "gibibyte" | "gibibytes" => 1024.0 * 1024.0 * 1024.0,
                "t" | "tb" | "tib" | "tebibyte" | "tebibytes" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
                _ => 1.0,
            };

            if min_multiplier.is_none_or(|min| multiplier < min) {
                min_multiplier = Some(multiplier);
                min_unit_str = Some(unit_str.to_string());
            }

            (val * multiplier).to_string()
        })
        .into_owned();

    let unit_info = match (min_multiplier, min_unit_str) {
        (Some(m), Some(u)) => Some((m, u)),
        _ => None,
    };

    (replaced, unit_info)
}

/// exmex operators (`+ - * / ^`, `floor`, `round`, `ceil`, `abs`, `sqrt`,
/// `min`, `max`, `ln`, `PI`, `e`...) plus the lower case constant `pi`.
#[derive(Clone, Debug)]
struct CalculOpsFactory;

impl MakeOperators<f64> for CalculOpsFactory {
    fn make<'a>() -> Vec<Operator<'a, f64>> {
        let mut ops = FloatOpsFactory::<f64>::make();
        ops.push(Operator::make_constant("pi", std::f64::consts::PI));
        ops
    }
}

/// Evaluates an arithmetic expression without variable, always with floats.
fn eval_expr(expr: &str) -> Result<f64, String> {
    let flatex = FlatEx::<f64, CalculOpsFactory>::parse(expr).map_err(|e| e.to_string())?;
    if let Some(name) = flatex.var_names().first() {
        return Err(format!("unknown identifier '{name}'"));
    }
    flatex.eval(&[]).map_err(|e| e.to_string())
}

/// Tera filter `{{ expr | calcul(default=...) }}`
pub(crate) fn calcul_filter(
    value: &tera::Value,
    kwargs: Kwargs,
    _: &State,
) -> TeraResult<tera::Value> {
    let value = serde_json::to_value(value).map_err(tera::Error::message)?;
    let mut args = HashMap::new();
    if let Some(default) = kwargs.get::<tera::Value>("default")? {
        args.insert(
            "default".to_string(),
            serde_json::to_value(&default).map_err(tera::Error::message)?,
        );
    }
    calcul(&value, &args)
        .map(|v| tera::Value::from_serializable(&v))
        .map_err(tera::Error::message)
}

/// Tera 2 shows a whole float with `.0` (`2.0`): an integer is returned when
/// the result has no decimal part (`2`).
fn integer_if_whole(value: Value) -> Value {
    match value.as_f64() {
        // Whole and below 2^53: the conversion is exact
        #[allow(clippy::cast_possible_truncation)]
        Some(f) if value.is_f64() && f.fract() == 0.0 && f.abs() < 9.0e15 => Value::from(f as i64),
        _ => value,
    }
}

pub(crate) fn calcul(value: &Value, args: &HashMap<String, Value>) -> Result<Value, String> {
    let default_val = args.get("default").and_then(|v| {
        if v.as_bool() == Some(false) {
            None
        } else if v.as_bool() == Some(true) {
            Some(value.clone())
        } else {
            Some(v.clone())
        }
    });

    let expr_raw = match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => {
            return if let Some(def) = default_val {
                Ok(def)
            } else {
                Err("the 'calcul' filter expects a string or a number".to_string())
            };
        }
    };

    let (expr, unit_info) = replace_units(&expr_raw);

    let result = eval_expr(&expr).and_then(|number| {
        if !number.is_finite() {
            return Err(format!("non finite result ({number})"));
        }
        Ok(match unit_info {
            Some((multiplier, unit_str)) => {
                Value::String(format!("{}{}", number / multiplier, unit_str))
            }
            None => Value::from(number),
        })
    });

    match result {
        Ok(value) => Ok(integer_if_whole(value)),
        Err(e) => {
            if let Some(def) = default_val {
                Ok(def)
            } else {
                // The expression often comes from the configuration
                Err(if show_values() {
                    format!("calcul: cannot compute '{expr}' (from '{expr_raw}'): {e}")
                } else {
                    "calcul: cannot compute the expression (--show-values shows it)".to_string()
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_calcul_simple() {
        let val = json!("1 + 1");
        let result = calcul(&val, &HashMap::new()).unwrap();
        assert_eq!(result, json!(2));
    }

    #[test]
    fn test_calcul_complex() {
        let val = json!("(3 + 4) * 2");
        let result = calcul(&val, &HashMap::new()).unwrap();
        assert_eq!(result, json!(14));
    }

    #[test]
    fn test_calcul_with_number() {
        let val = json!(42);
        let result = calcul(&val, &HashMap::new()).unwrap();
        assert_eq!(result, json!(42));
    }

    #[test]
    fn test_calcul_without_units() {
        let val = json!("11 + 1");
        let result = calcul(&val, &HashMap::new()).unwrap();
        // no unit specified
        assert_eq!(result, json!(12));
    }
    #[test]
    fn test_calcul_with_units() {
        let val = json!("1k + 1");
        let result = calcul(&val, &HashMap::new()).unwrap();
        // Lowest unit specified is 'k'
        assert_eq!(result, json!("1.0009765625k"));

        let val = json!("1 MiB * 2");
        let result = calcul(&val, &HashMap::new()).unwrap();
        assert_eq!(result, json!("2MiB"));

        let val = json!("512b");
        let result = calcul(&val, &HashMap::new()).unwrap();
        assert_eq!(result, json!("512b"));

        let val = json!("1.5G / 2");
        let result = calcul(&val, &HashMap::new()).unwrap();
        assert_eq!(result, json!("0.75G"));

        let val = json!("1mb + 1k");
        let result = calcul(&val, &HashMap::new()).unwrap();
        assert_eq!(result, json!("1025k"));

        let val = json!("1kb + 1k");
        let result = calcul(&val, &HashMap::new()).unwrap();
        assert_eq!(result, json!("2kb"));

        let val = json!("1 k + 1024");
        let result = calcul(&val, &HashMap::new()).unwrap();
        assert_eq!(result, json!("2k"));
    }

    #[test]
    fn test_calcul_error() {
        let val = json!("invalid + 1");
        let result = calcul(&val, &HashMap::new());
        assert!(result.is_err());
    }

    #[test]
    fn test_calcul_error_with_default_flag() {
        let val = json!("invalid + 1");
        let mut args = HashMap::new();
        args.insert("default".to_string(), json!(true));
        let result = calcul(&val, &args).unwrap();
        assert_eq!(result, json!("invalid + 1"));
    }

    #[test]
    fn test_calcul_error_with_invalid_type_and_default_flag() {
        let val = json!([1, 2, 3]);
        let mut args = HashMap::new();
        args.insert("default".to_string(), json!(true));
        let result = calcul(&val, &args).unwrap();
        assert_eq!(result, json!([1, 2, 3]));
    }

    #[test]
    fn test_calcul_error_with_custom_default_value() {
        let val = json!("invalid + 1");
        let mut args = HashMap::new();
        args.insert("default".to_string(), json!(0));
        let result = calcul(&val, &args).unwrap();
        assert_eq!(result, json!(0));
    }

    fn calc(expr: &str) -> Value {
        calcul(&json!(expr), &HashMap::new()).unwrap()
    }

    #[test]
    fn test_calcul_pod_memory_limit() {
        // Real case: floor(${POD_RESOURCES_LIMIT_MEMORY:1168113664}b) once resolved
        assert_eq!(calc("floor(1168113664b)"), json!("1168113664b"));
        assert_eq!(calc("floor(1168113664b * 0.75)"), json!("876085248b"));
        assert_eq!(calc("floor(2147483648b * 0.75)"), json!("1610612736b"));

        // Empty variable: error, and default=true returns the input
        let args = HashMap::from([("default".to_string(), json!(true))]);
        assert_eq!(
            calcul(&json!("floor(b)"), &args).unwrap(),
            json!("floor(b)")
        );
    }

    #[test]
    fn test_calcul_float_arithmetic() {
        assert_eq!(calc("7 / 2"), json!(3.5));
        assert_eq!(calc("2^10"), json!(1024));
        assert_eq!(calc("sqrt(16) + abs(-1)"), json!(5));
        assert_eq!(calc("round(2.5) + ceil(1.2) + floor(1.8)"), json!(6));
        assert_eq!(calc("max(1, 3) - min(4, 5)"), json!(-1));
        assert_eq!(calc("floor(pi * 100)"), json!(314));
        assert_eq!(calc("floor(PI * 100)"), json!(314));
        assert_eq!(calc("ln(e)"), json!(1));
        assert_eq!(calc("max(1g, 512m)"), json!("1024m"));
    }

    #[test]
    fn test_calcul_unary_minus_before_power() {
        // exmex applies the unary minus before the power: (-2)^2
        assert_eq!(calc("-2^2"), json!(4));
        assert_eq!(calc("-(2^2)"), json!(-4));
    }

    #[test]
    fn test_calcul_unsupported_syntaxes() {
        for expr in [
            "10 % 3",
            "3 > 2",
            "1 == 1 && 2 == 2",
            "if(4 > 3, 10, 20)",
            "max(1, 3, 2)",
            "1.5e3",
            "math::log2(8)",
            "str::to_uppercase(\"prod\")",
        ] {
            assert!(
                calcul(&json!(expr), &HashMap::new()).is_err(),
                "'{expr}' should be refused"
            );
        }
    }

    #[test]
    fn test_calcul_non_finite_result() {
        assert!(calcul(&json!("1 / 0"), &HashMap::new()).is_err());
        let args = HashMap::from([("default".to_string(), json!(0))]);
        assert_eq!(calcul(&json!("1 / 0"), &args).unwrap(), json!(0));
    }
}
