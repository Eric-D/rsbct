//! `calcul` filter: arithmetic with byte units (`1g - 512m` gives `512m`)

use std::str::FromStr;
use std::sync::LazyLock;

use exmex::{BinOp, Express, FlatEx, MakeOperators, MatchLiteral, Operator};
use regex::Regex;
use tera::{Kwargs, State, TeraResult, Value};

use crate::redact::show_values;
use crate::static_regex;

/// Number, with an optional byte unit
static LITERAL: LazyLock<Regex> = LazyLock::new(|| {
    static_regex(
        r"(?i)^(\d+(?:\.\d*)?|\.\d+)(?:\s*(bytes?|kibibytes?|mebibytes?|gibibytes?|tebibytes?|[kmgt]ib|[kmgt]b|[kmgt]|b)\b)?",
    )
});

const KIB: f64 = 1024.0;

/// Byte unit, as written in the expression
#[derive(Clone, Debug)]
struct Unit {
    bytes: f64,
    label: String,
}

impl Unit {
    fn new(label: &str) -> Self {
        let bytes = match label.as_bytes().first().map(u8::to_ascii_lowercase) {
            Some(b'k') => KIB,
            Some(b'm') => KIB * KIB,
            Some(b'g') => KIB * KIB * KIB,
            Some(b't') => KIB * KIB * KIB * KIB,
            _ => 1.0,
        };
        Unit {
            bytes,
            label: label.to_string(),
        }
    }
}

/// Smallest unit, the first one if they are equal: the result is expressed in it
fn smallest(a: Option<Unit>, b: Option<Unit>) -> Option<Unit> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if b.bytes < a.bytes { b } else { a }),
        (a, b) => a.or(b),
    }
}

/// Operand: a number, or a quantity of bytes when it has a unit. The operators
/// of exmex cannot fail: the first error is carried up to the result.
#[derive(Clone, Debug, Default)]
struct Operand {
    /// In bytes for a quantity
    value: f64,
    unit: Option<Unit>,
    error: Option<&'static str>,
}

impl From<f64> for Operand {
    fn from(value: f64) -> Self {
        Operand {
            value,
            ..Operand::default()
        }
    }
}

impl FromStr for Operand {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let captures = LITERAL.captures(text).ok_or("not a number")?;
        let number: f64 = captures[1].parse().map_err(|_| "not a number")?;
        let unit = captures.get(2).map(|label| Unit::new(label.as_str()));
        Ok(Operand {
            value: number * unit.as_ref().map_or(1.0, |u| u.bytes),
            unit,
            error: None,
        })
    }
}

type Units = Result<Option<Unit>, &'static str>;

impl Operand {
    fn binary(
        self,
        other: Self,
        apply: fn(f64, f64) -> f64,
        units: fn(Option<Unit>, Option<Unit>) -> Units,
    ) -> Self {
        let error = self.error.or(other.error);
        let (unit, unit_error) = match units(self.unit, other.unit) {
            Ok(unit) => (unit, None),
            Err(error) => (None, Some(error)),
        };
        Operand {
            value: apply(self.value, other.value),
            unit,
            error: error.or(unit_error),
        }
    }

    /// `+`, `-`, `min`, `max`: a number without unit counts as bytes
    fn same_kind(self, other: Self, apply: fn(f64, f64) -> f64) -> Self {
        self.binary(other, apply, |a, b| Ok(smallest(a, b)))
    }

    fn multiply(self, other: Self) -> Self {
        self.binary(
            other,
            |a, b| a * b,
            |a, b| match (a, b) {
                (Some(_), Some(_)) => Err("a quantity cannot be multiplied by another quantity"),
                (a, b) => Ok(a.or(b)),
            },
        )
    }

    /// The ratio of two quantities is a number
    fn divide(self, other: Self) -> Self {
        self.binary(
            other,
            |a, b| a / b,
            |a, b| match (a, b) {
                (Some(_), Some(_)) => Ok(None),
                (None, Some(_)) => Err("a number cannot be divided by a quantity"),
                (a, None) => Ok(a),
            },
        )
    }

    fn numbers_only(self, other: Self, apply: fn(f64, f64) -> f64) -> Self {
        self.binary(other, apply, |a, b| match (a, b) {
            (None, None) => Ok(None),
            _ => Err(NUMBER_EXPECTED),
        })
    }

    /// Function keeping the unit (`floor`, `abs`...), applied to the bytes
    fn keep_unit(mut self, apply: fn(f64) -> f64) -> Self {
        self.value = apply(self.value);
        self
    }

    /// Function of a number (`sqrt`, `ln`...)
    fn number(self, apply: fn(f64) -> f64) -> Self {
        self.numbers_only(0.0.into(), |a, _| a).keep_unit(apply)
    }
}

const NUMBER_EXPECTED: &str = "this operator or function does not accept a quantity with a unit";

#[derive(Clone, Debug)]
struct LiteralMatcher;

impl MatchLiteral for LiteralMatcher {
    fn is_literal(text: &str) -> Option<&str> {
        LITERAL.find(text).map(|literal| literal.as_str())
    }
}

type Function = fn(Operand) -> Operand;

/// Operators and functions of exmex for the floats, with the same priorities
#[derive(Clone, Debug)]
struct Operators;

impl MakeOperators<Operand> for Operators {
    fn make<'a>() -> Vec<Operator<'a, Operand>> {
        fn bin(prio: i64, apply: fn(Operand, Operand) -> Operand) -> BinOp<Operand> {
            BinOp {
                apply,
                prio,
                is_commutative: false,
            }
        }
        const NUMBER_FUNCTIONS: [(&str, Function); 21] = [
            ("signum", |a| a.number(f64::signum)),
            ("sin", |a| a.number(f64::sin)),
            ("cos", |a| a.number(f64::cos)),
            ("tan", |a| a.number(f64::tan)),
            ("asin", |a| a.number(f64::asin)),
            ("acos", |a| a.number(f64::acos)),
            ("atan", |a| a.number(f64::atan)),
            ("sinh", |a| a.number(f64::sinh)),
            ("cosh", |a| a.number(f64::cosh)),
            ("tanh", |a| a.number(f64::tanh)),
            ("asinh", |a| a.number(f64::asinh)),
            ("acosh", |a| a.number(f64::acosh)),
            ("atanh", |a| a.number(f64::atanh)),
            ("exp", |a| a.number(f64::exp)),
            ("sqrt", |a| a.number(f64::sqrt)),
            ("cbrt", |a| a.number(f64::cbrt)),
            ("ln", |a| a.number(f64::ln)),
            ("log", |a| a.number(f64::ln)),
            ("log2", |a| a.number(f64::log2)),
            ("log10", |a| a.number(f64::log10)),
            ("fract", |a| a.number(f64::fract)),
        ];
        const CONSTANTS: [(&str, f64); 7] = [
            ("pi", std::f64::consts::PI),
            ("PI", std::f64::consts::PI),
            ("π", std::f64::consts::PI),
            ("e", std::f64::consts::E),
            ("E", std::f64::consts::E),
            ("TAU", std::f64::consts::TAU),
            ("τ", std::f64::consts::TAU),
        ];

        let mut operators = vec![
            Operator::make_bin("^", bin(4, |a, b| a.numbers_only(b, f64::powf))),
            Operator::make_bin("/", bin(3, Operand::divide)),
            Operator::make_bin("*", bin(2, Operand::multiply)),
            Operator::make_bin_unary("-", bin(1, |a, b| a.same_kind(b, |a, b| a - b)), |a| {
                a.keep_unit(|v| -v)
            }),
            Operator::make_bin_unary("+", bin(0, |a, b| a.same_kind(b, |a, b| a + b)), |a| a),
            Operator::make_bin("min", bin(0, |a, b| a.same_kind(b, f64::min))),
            Operator::make_bin("max", bin(0, |a, b| a.same_kind(b, f64::max))),
            Operator::make_bin("atan2", bin(0, |a, b| a.numbers_only(b, f64::atan2))),
            Operator::make_unary("abs", |a| a.keep_unit(f64::abs)),
            Operator::make_unary("floor", |a| a.keep_unit(f64::floor)),
            Operator::make_unary("round", |a| a.keep_unit(f64::round)),
            Operator::make_unary("ceil", |a| a.keep_unit(f64::ceil)),
            Operator::make_unary("trunc", |a| a.keep_unit(f64::trunc)),
        ];
        operators.extend(NUMBER_FUNCTIONS.map(|(name, f)| Operator::make_unary(name, f)));
        operators.extend(CONSTANTS.map(|(name, v)| Operator::make_constant(name, v.into())));
        operators
    }
}

#[derive(Debug, PartialEq)]
enum CalculError {
    /// The message quotes the expression, which may come from the configuration
    Syntax(String),
    Compute(&'static str),
}

/// Evaluates an arithmetic expression, always with floats: a number, or a
/// text with a unit (`512m`)
fn evaluate(expr: &str) -> Result<Value, CalculError> {
    let syntax = |e: exmex::ExError| CalculError::Syntax(e.to_string());
    let flatex = FlatEx::<Operand, Operators, LiteralMatcher>::parse(expr).map_err(syntax)?;
    if let Some(name) = flatex.var_names().first() {
        return Err(CalculError::Syntax(format!("unknown identifier '{name}'")));
    }
    let result = flatex.eval(&[]).map_err(syntax)?;
    if let Some(error) = result.error {
        return Err(CalculError::Compute(error));
    }
    if !result.value.is_finite() {
        return Err(CalculError::Compute("the result is not a finite number"));
    }
    Ok(match result.unit {
        Some(unit) => Value::from(format!("{}{}", result.value / unit.bytes, unit.label)),
        None => number(result.value),
    })
}

/// Tera shows a whole float with `.0` (`2.0`): an integer is returned when the
/// result has no decimal part (`2`)
fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9.0e15 {
        // Whole and below 2^53: the conversion is exact
        #[allow(clippy::cast_possible_truncation)]
        Value::from(value as i64)
    } else {
        Value::from(value)
    }
}

/// Filter `{{ expr | calcul(default=...) }}`
pub(crate) fn calcul_filter(value: &Value, kwargs: Kwargs, _: &State) -> TeraResult<Value> {
    let error = match (value.as_str(), value.as_number()) {
        (None, None) => "the filter expects a string or a number".to_string(),
        (text, _) => match evaluate(text.unwrap_or(&value.to_string())) {
            Ok(result) => return Ok(result),
            Err(CalculError::Compute(e)) => e.to_string(),
            Err(CalculError::Syntax(e)) if show_values() => {
                format!("cannot compute '{value}': {e}")
            }
            Err(CalculError::Syntax(_)) => {
                "cannot compute the expression (--show-values shows it)".to_string()
            }
        },
    };
    // `default=true`: the input, `default=false`: no default value
    match kwargs.get::<Value>("default")? {
        Some(default) if default.as_bool() == Some(true) => Ok(value.clone()),
        Some(default) if default.as_bool() != Some(false) => Ok(default),
        _ => Err(tera::Error::message(format!("calcul: {error}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calc(expr: &str) -> String {
        match evaluate(expr) {
            Ok(value) => value.to_string(),
            Err(e) => panic!("{expr}: {e:?}"),
        }
    }

    #[test]
    fn numbers() {
        for (expr, expected) in [
            ("1 + 1", "2"),
            ("(3 + 4) * 2", "14"),
            ("42", "42"),
            ("7 / 2", "3.5"),
            (".5 + 1.", "1.5"),
            ("2^10", "1024"),
            ("10 - 2 - 3", "5"),
            ("16 / 4 / 2", "2"),
            ("2 + 3 * 4 - 6 / 2", "11"),
            ("sqrt(16) + abs(-1)", "5"),
            ("round(2.5) + ceil(1.2) + floor(1.8)", "6"),
            ("max(1, 3) - min(4, 5)", "-1"),
            ("floor(pi * 100) - floor(PI * 100)", "0"),
            ("ln(e)", "1"),
            // The unary minus comes before the power: (-2)^2
            ("-2^2", "4"),
            ("-(2^2)", "-4"),
        ] {
            assert_eq!(calc(expr), expected, "{expr}");
        }
    }

    #[test]
    fn quantities_in_the_smallest_unit() {
        for (expr, expected) in [
            ("512b", "512b"),
            ("1 MiB * 2", "2MiB"),
            ("2 * 1 MiB", "2MiB"),
            ("1.5G / 2", "0.75G"),
            (".5g", "0.5g"),
            ("1g - 512m", "512m"),
            ("1mb + 1k", "1025k"),
            ("1kb + 1k", "2kb"),
            ("1t / 1024", "0.0009765625t"),
            ("max(1g, 512m)", "1024m"),
            ("-1g + 2g", "1g"),
            // A number without unit counts as bytes
            ("1k + 1", "1.0009765625k"),
            ("1 k + 1024", "2k"),
            // Real case: floor(${POD_RESOURCES_LIMIT_MEMORY:1168113664}b)
            ("floor(1168113664b)", "1168113664b"),
            ("floor(1168113664b * 0.75)", "876085248b"),
            ("floor(2147483648b * 0.75)", "1610612736b"),
        ] {
            assert_eq!(calc(expr), expected, "{expr}");
        }
    }

    #[test]
    fn ratio_of_two_quantities_is_a_number() {
        assert_eq!(calc("1g / 512m"), "2");
        assert_eq!(calc("512m / 1g"), "0.5");
        assert_eq!(calc("floor(1g / 300m)"), "3");
        assert_eq!(calc("1g / 512m * 1k"), "2k");
        assert_eq!(calc("sqrt(4g / 1g)"), "2");
    }

    #[test]
    fn operations_without_meaning_for_quantities() {
        for expr in [
            "1g * 1g",
            "1 / 1g",
            "2 ^ 1k",
            "1k ^ 2",
            "sqrt(4m)",
            "ln(1g) + 1",
        ] {
            assert!(
                matches!(evaluate(expr), Err(CalculError::Compute(_))),
                "'{expr}' should be refused"
            );
        }
    }

    #[test]
    fn unsupported_syntaxes() {
        for expr in [
            "",
            "invalid + 1",
            "x +",
            // Empty variable
            "floor(b)",
            "10 % 3",
            "3 > 2",
            "1 == 1 && 2 == 2",
            "if(4 > 3, 10, 20)",
            "max(1, 3, 2)",
            "1.5e3",
            "5mo",
            "math::log2(8)",
            "str::to_uppercase(\"prod\")",
        ] {
            assert!(
                matches!(evaluate(expr), Err(CalculError::Syntax(_))),
                "'{expr}' should be refused"
            );
        }
    }

    #[test]
    fn non_finite_result() {
        for expr in ["1 / 0", "0 / 0", "1g / 0"] {
            assert!(
                matches!(evaluate(expr), Err(CalculError::Compute(_))),
                "'{expr}' should be refused"
            );
        }
    }
}
