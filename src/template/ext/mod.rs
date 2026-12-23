//! Functions, filters and tests available in the templates: those of rsbct and
//! those of tera-contrib

use tera::{Kwargs, State, Tera, TeraResult};

use super::context::TemplateConfig;

mod calcul;
mod flatten;
mod sha256;

type TextFilter = fn(&str, Kwargs, &State) -> TeraResult<String>;

/// Filters whose output does not contain their input: an unresolved value
/// would go unnoticed in the generated file, it is refused
const TRANSFORMING_FILTERS: [(&str, TextFilter); 6] = [
    ("b64_encode", tera_contrib::base64::b64_encode),
    ("b64_decode", tera_contrib::base64::b64_decode),
    ("sha256", sha256::sha256_filter),
    ("slugify", |v, k, s| Ok(tera_contrib::slug::slug(v, k, s))),
    ("urlencode", |v, k, s| {
        Ok(tera_contrib::urlencode::urlencode(v, k, s))
    }),
    ("urlencode_strict", |v, k, s| {
        Ok(tera_contrib::urlencode::urlencode_strict(v, k, s))
    }),
];

/// `length` of Tera, with the check of the unresolved values
fn length(value: &tera::Value, config: &TemplateConfig) -> TeraResult<usize> {
    config.check_resolved(value.as_str().unwrap_or_default())?;
    value.len().ok_or_else(|| {
        tera::Error::message(format!("Value of type {} has no length", value.name()))
    })
}

/// Function `get_env(name="VAR", default="...")`
fn get_env(kwargs: Kwargs, _: &State) -> TeraResult<tera::Value> {
    let name: &str = kwargs.must_get("name")?;
    match std::env::var(name) {
        Ok(value) => Ok(tera::Value::from(value)),
        Err(_) => kwargs.get::<tera::Value>("default")?.ok_or_else(|| {
            tera::Error::message(format!(
                "get_env: the environment variable '{name}' does not exist"
            ))
        }),
    }
}

/// Tera instance with every extension. They must be registered before the
/// templates are added (checked while parsing).
pub(crate) fn build_tera(config: &TemplateConfig) -> Tera {
    let mut tera = Tera::default();
    tera.autoescape_on(Vec::<&str>::new());

    for (name, filter) in TRANSFORMING_FILTERS {
        let c = config.clone();
        tera.register_filter(name, move |value: &str, kwargs: Kwargs, state: &State| {
            c.check_resolved(value)?;
            filter(value, kwargs, state)
        });
    }
    let c = config.clone();
    tera.register_function("sha256", move |kwargs: Kwargs, _: &State| {
        let value = sha256::value_argument(&kwargs)?;
        c.check_resolved(value)?;
        Ok::<_, tera::Error>(sha256::sha256_string(value))
    });
    let c = config.clone();
    tera.register_filter(
        "calcul",
        move |value: &tera::Value, kwargs: Kwargs, state: &State| {
            c.check_resolved(value.as_str().unwrap_or_default())?;
            calcul::calcul_filter(value, kwargs, state)
        },
    );
    let c = config.clone();
    tera.register_filter(
        "length",
        move |value: &tera::Value, _: Kwargs, _: &State| length(value, &c),
    );
    tera.register_function(
        "flatten",
        flatten::FlattenFunction {
            config: config.clone(),
        },
    );
    let c = config.clone();
    tera.register_function("get_config", move |kwargs: Kwargs, state: &State| {
        c.function(kwargs, state)
    });
    let c = config.clone();
    tera.register_filter(
        "get_config",
        move |name: &str, kwargs: Kwargs, state: &State| c.filter(name, kwargs, state),
    );
    tera.register_function("get_env", get_env);

    // tera-contrib
    tera.register_test("matching", tera_contrib::regex::Matching::default());
    tera.register_filter("date", tera_contrib::dates::date);
    tera.register_function("now", tera_contrib::dates::now);
    tera.register_test("before", tera_contrib::dates::is_before);
    tera.register_test("after", tera_contrib::dates::is_after);
    tera.register_filter(
        "filesizeformat",
        tera_contrib::filesize_format::filesize_format,
    );
    tera.register_filter("json_encode", tera_contrib::json::json_encode);
    tera.register_filter("striptags", tera_contrib::regex::striptags);
    tera.register_filter("spaceless", tera_contrib::regex::spaceless);
    tera.register_filter("format", tera_contrib::format::format);
    tera.register_function("get_random", tera_contrib::rand::get_random);
    tera.register_filter("shuffle", tera_contrib::rand::shuffle);

    tera
}
