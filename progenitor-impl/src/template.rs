// Copyright 2022 Oxide Computer Company
// Modified for Aomi: mock-server path matchers removed.

use std::collections::HashMap;

use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::{Error, Result};

#[derive(Eq, PartialEq, Clone, Debug)]
enum Component {
    Constant(String),
    Parameter(String),
}

#[derive(Eq, PartialEq, Clone, Debug)]
pub struct PathTemplate {
    components: Vec<Component>,
}

impl PathTemplate {
    pub fn compile(&self, rename: HashMap<&String, &String>, client: TokenStream) -> TokenStream {
        let mut fmt = String::new();
        fmt.push_str("{}");
        for c in self.components.iter() {
            match c {
                Component::Constant(n) => fmt.push_str(n),
                Component::Parameter(_) => fmt.push_str("{}"),
            }
        }

        let components = self.components.iter().filter_map(|component| {
            if let Component::Parameter(n) = &component {
                let param = format_ident!(
                    "{}",
                    rename
                        .get(&n)
                        .unwrap_or_else(|| panic!("missing path name mapping {}", n)),
                );
                Some(quote! {
                    encode_path(&#param.to_string())
                })
            } else {
                None
            }
        });

        quote! {
            format!(#fmt, #client.baseurl, #(#components,)*)
        }
    }

    pub fn names(&self) -> Vec<String> {
        self.components
            .iter()
            .filter_map(|c| match c {
                Component::Parameter(name) => Some(name.to_string()),
                Component::Constant(_) => None,
            })
            .collect()
    }
}

pub fn parse(t: &str) -> Result<PathTemplate> {
    enum State {
        Start,
        ConstantOrParameter,
        Parameter,
        Constant,
    }

    let mut s = State::Start;
    let mut a = String::new();
    let mut components = Vec::new();

    for c in t.chars() {
        match s {
            State::Start => {
                if c == '/' {
                    s = State::Constant;
                    a = c.to_string();
                } else {
                    return Err(Error::InvalidPath(
                        "path must start with a slash".to_string(),
                    ));
                }
            }
            State::ConstantOrParameter => {
                if c == '{' {
                    s = State::Parameter;
                    a = String::new();
                } else {
                    s = State::Constant;
                    a = c.to_string();
                }
            }
            State::Constant => {
                if c == '{' {
                    components.push(Component::Constant(a));
                    a = String::new();
                    s = State::Parameter;
                } else if c == '}' {
                    return Err(Error::InvalidPath("unexpected }".to_string()));
                } else if c != '/' || !a.ends_with('/') {
                    a.push(c);
                }
            }
            State::Parameter => {
                if c == '}' {
                    if a.contains('/') || a.contains('{') {
                        return Err(Error::InvalidPath(format!(
                            "invalid parameter name {:?}",
                            a,
                        )));
                    }
                    components.push(Component::Parameter(a));
                    a = String::new();
                    s = State::ConstantOrParameter;
                } else {
                    a.push(c);
                }
            }
        }
    }

    match s {
        State::Start => return Err(Error::InvalidPath("empty path".to_string())),
        State::ConstantOrParameter => (),
        State::Constant => components.push(Component::Constant(a)),
        State::Parameter => return Err(Error::InvalidPath("unterminated parameter".to_string())),
    }

    Ok(PathTemplate { components })
}

impl std::fmt::Display for PathTemplate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.components
            .iter()
            .try_for_each(|component| match component {
                Component::Constant(s) => f.write_str(s),
                Component::Parameter(s) => write!(f, "{{{}}}", s),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, parse};

    #[test]
    fn paths_preserve_parameter_order_and_normalize_slashes() {
        for (source, path, names) in [
            ("/info", "/info", vec![]),
            ("/{a}-{b}-{c}", "/{a}-{b}-{c}", vec!["a", "b", "c"]),
            (
                "//normalise/////{id}:x///slashes",
                "/normalise/{id}:x/slashes",
                vec!["id"],
            ),
        ] {
            let parsed = parse(source).unwrap();
            assert_eq!(parsed.to_string(), path);
            assert_eq!(parsed.names(), names);
        }
    }

    #[test]
    fn invalid_paths_are_refused() {
        for path in ["", "relative", "/oops}", "/{unfinished", "/{a/b}"] {
            assert!(matches!(parse(path), Err(Error::InvalidPath(_))), "{path}");
        }
    }
}
