//! Documents restricted to some profiles by `spring.config.activate.on-profile`

const ON_PROFILE_KEY: &str = "spring.config.activate.on-profile";

/// Invalid profile expression, before the file path is attached
#[derive(Debug)]
pub(crate) struct InvalidExpression {
    pub(crate) expression: String,
    pub(crate) reason: String,
}

/// True when the document has no `on-profile` or when one of its profiles is
/// active
pub(crate) fn is_active(
    document: &[(String, String)],
    active: &[String],
) -> Result<bool, InvalidExpression> {
    let on_profile: Vec<&str> = document
        .iter()
        .filter(|(key, _)| {
            key.strip_prefix(ON_PROFILE_KEY)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['[', '.']))
        })
        .map(|(_, value)| value.as_str())
        .collect();
    Ok(on_profile.is_empty() || one_matches(&on_profile, active)?)
}

/// True when one of the expressions is true (YAML list or `a, b` value)
fn one_matches(expressions: &[&str], active: &[String]) -> Result<bool, InvalidExpression> {
    for expression in expressions.iter().flat_map(|e| e.split(',')) {
        let matches = ProfileExpression::new(expression, active)
            .evaluate()
            .map_err(|reason| InvalidExpression {
                expression: expression.trim().to_string(),
                reason,
            })?;
        if matches {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Spring profile expression: `prod`, `!dev`, `prod & cloud`,
/// `prod | staging`, parentheses.
struct ProfileExpression<'a> {
    tokens: Vec<&'a str>,
    position: usize,
    active: &'a [String],
}

impl<'a> ProfileExpression<'a> {
    fn new(expression: &'a str, active: &'a [String]) -> Self {
        let mut tokens = Vec::new();
        let mut start = None;
        for (i, c) in expression.char_indices() {
            let is_operator = matches!(c, '(' | ')' | '!' | '&' | '|');
            if is_operator || c.is_whitespace() {
                if let Some(s) = start.take() {
                    tokens.push(&expression[s..i]);
                }
                if is_operator {
                    tokens.push(&expression[i..=i]);
                }
            } else if start.is_none() {
                start = Some(i);
            }
        }
        if let Some(s) = start {
            tokens.push(&expression[s..]);
        }
        ProfileExpression {
            tokens,
            position: 0,
            active,
        }
    }

    fn evaluate(mut self) -> Result<bool, String> {
        if self.tokens.is_empty() {
            return Err("empty expression".to_string());
        }
        let result = self.or()?;
        match self.tokens.get(self.position) {
            None => Ok(result),
            Some(token) => Err(format!("unexpected '{token}'")),
        }
    }

    fn next_is(&self, token: &str) -> bool {
        self.tokens.get(self.position) == Some(&token)
    }

    fn or(&mut self) -> Result<bool, String> {
        let mut result = self.and()?;
        while self.next_is("|") {
            self.position += 1;
            result |= self.and()?;
        }
        Ok(result)
    }

    fn and(&mut self) -> Result<bool, String> {
        let mut result = self.not()?;
        while self.next_is("&") {
            self.position += 1;
            result &= self.not()?;
        }
        Ok(result)
    }

    fn not(&mut self) -> Result<bool, String> {
        if self.next_is("!") {
            self.position += 1;
            return Ok(!self.not()?);
        }
        self.atom()
    }

    fn atom(&mut self) -> Result<bool, String> {
        let token = *self
            .tokens
            .get(self.position)
            .ok_or("profile expected at the end of the expression")?;
        self.position += 1;
        match token {
            "(" => {
                let result = self.or()?;
                if !self.next_is(")") {
                    return Err("missing ')'".to_string());
                }
                self.position += 1;
                Ok(result)
            }
            ")" | "&" | "|" => Err(format!("unexpected '{token}'")),
            profile => Ok(self.active.iter().any(|p| p == profile)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active(on_profile: &[(&str, &str)]) -> bool {
        let document: Vec<(String, String)> = on_profile
            .iter()
            .map(|(k, v)| (format!("{ON_PROFILE_KEY}{k}"), (*v).to_string()))
            .collect();
        is_active(&document, &["prod".to_string()]).unwrap()
    }

    #[test]
    fn value_list_and_commas() {
        assert!(active(&[]));
        assert!(active(&[("", "prod")]));
        assert!(active(&[("", "dev, prod")]));
        assert!(active(&[("[0]", "dev"), ("[1]", "prod")]));
        assert!(!active(&[("", "dev, test")]));
        assert!(!active(&[("[0]", "dev"), ("[1]", "test")]));
        // Another key
        assert!(active(&[("-other", "dev")]));
    }

    #[test]
    fn invalid_expression_is_an_error() {
        let document = [(ON_PROFILE_KEY.to_string(), "prod &".to_string())];
        let err = is_active(&document, &[]).unwrap_err();
        assert_eq!(err.expression, "prod &");
    }

    #[test]
    fn profile_expressions() {
        let active = vec!["prod".to_string(), "cloud".to_string()];
        let eval = |e: &str| ProfileExpression::new(e, &active).evaluate();
        assert_eq!(eval("prod"), Ok(true));
        assert_eq!(eval("!prod"), Ok(false));
        assert_eq!(eval("!dev"), Ok(true));
        assert_eq!(eval("prod & cloud"), Ok(true));
        assert_eq!(eval("prod & !cloud"), Ok(false));
        assert_eq!(eval("dev | cloud"), Ok(true));
        assert_eq!(eval("(dev | prod) & !(test)"), Ok(true));
        assert!(eval("prod &").is_err());
        assert!(eval("(prod").is_err());
        assert!(eval("prod)").is_err());
        assert!(eval("").is_err());
    }
}
