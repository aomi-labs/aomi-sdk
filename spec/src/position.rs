//! Read-only position extension descriptors. This checker never runs a package.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    version: u8,
    sources: Vec<Source>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    id: String,
    source: String,
    #[serde(default)]
    args: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct View {
    version: u8,
    tabs: Vec<Tab>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tab {
    label: String,
    blocks: Vec<Block>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Block {
    Metric {
        label: String,
        value: String,
        hint: Option<String>,
    },
    Rows {
        rows: Vec<(String, String)>,
    },
    Note {
        text: String,
    },
    Gauge {
        label: String,
        value: Value,
        limit: Value,
    },
    Slider {
        key: String,
        label: String,
        min: f64,
        max: f64,
        step: f64,
        initial: f64,
        unit: String,
    },
    Range {
        lower: f64,
        upper: f64,
        value: Value,
        points: Vec<f64>,
    },
    Bars {
        label: String,
        points: Vec<f64>,
    },
}

fn identifier(s: &str) -> bool {
    s.len() <= 64
        && s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
fn text(s: &str, max: usize) -> Result<()> {
    ensure!(
        !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control),
        "invalid text (expected 1..={max} printable characters)"
    );
    Ok(())
}
fn points_ok(points: &[f64]) -> Result<()> {
    ensure!(
        (1..=256).contains(&points.len()) && points.iter().all(|x| *x >= 0. && x.is_finite()),
        "invalid series"
    );
    Ok(())
}

/// Names needed from the derivation result. The frontend treats all strings as text.
#[derive(Default, Debug)]
pub struct Bindings {
    /// Includes numeric and textual references.
    pub required: BTreeSet<String>,
    numeric: BTreeSet<String>,
}

impl Bindings {
    fn binding(&mut self, s: &str, numeric: bool) -> Result<()> {
        text(s, 256)?;
        if let Some(name) = s
            .strip_prefix('$')
            .filter(|t| !t.starts_with(|c: char| c.is_ascii_digit()))
        {
            ensure!(identifier(name), "invalid binding {s}");
            self.required.insert(name.to_owned());
            if numeric {
                self.numeric.insert(name.to_owned());
            }
        } else {
            ensure!(!numeric, "expected numeric binding");
        }
        Ok(())
    }
    fn number(&mut self, v: &Value, min: f64, max: f64) -> Result<()> {
        if let Some(s) = v.as_str() {
            return self.binding(s, true);
        }
        ensure!(
            v.as_f64().is_some_and(|n| (min..=max).contains(&n)),
            "invalid numeric field"
        );
        Ok(())
    }
    /// Check that each referenced field has a displayable scalar value.
    pub fn check_result(&self, result: &Value) -> Result<()> {
        for name in &self.required {
            let value = &result[name];
            ensure!(
                value.is_number() || (!self.numeric.contains(name) && value.is_string()),
                "missing or invalid binding ${name}"
            );
        }
        Ok(())
    }
}

/// Check extension tabs, controls and data references.
pub fn check_view(bytes: &[u8]) -> Result<Bindings> {
    ensure!(bytes.len() <= 65536, "oversize view");
    let view: View = serde_json::from_slice(bytes)?;
    ensure!(
        view.version == 1 && (1..=4).contains(&view.tabs.len()),
        "expected v1 with 1–4 tabs"
    );
    let mut labels = BTreeSet::from(["holdings".to_owned(), "details".to_owned()]);
    let mut sliders = BTreeSet::new();
    let mut bindings = Bindings::default();
    for tab in view.tabs {
        text(&tab.label, 24)?;
        ensure!(
            labels.insert(tab.label.trim().to_lowercase()),
            "reserved or duplicate tab"
        );
        ensure!((1..=20).contains(&tab.blocks.len()), "invalid block count");
        for block in tab.blocks {
            match block {
                Block::Metric { label, value, hint } => {
                    text(&label, 96)?;
                    bindings.binding(&value, false)?;
                    if let Some(hint) = hint {
                        text(&hint, 256)?;
                    }
                }
                Block::Rows { rows } => {
                    ensure!((1..=24).contains(&rows.len()), "invalid row count");
                    for (label, value) in rows {
                        text(&label, 96)?;
                        bindings.binding(&value, false)?;
                    }
                }
                Block::Note { text: s } => text(&s, 1024)?,
                Block::Gauge {
                    label,
                    value,
                    limit,
                } => {
                    text(&label, 96)?;
                    bindings.number(&value, 0., 100.)?;
                    bindings.number(&limit, f64::MIN_POSITIVE, 100.)?;
                }
                Block::Slider {
                    key,
                    label,
                    min,
                    max,
                    step,
                    initial,
                    unit,
                } => {
                    text(&label, 96)?;
                    text(&unit, 16)?;
                    ensure!(
                        identifier(&key) && sliders.insert(key),
                        "invalid or duplicate slider key"
                    );
                    ensure!(
                        min < max
                            && (min..=max).contains(&initial)
                            && step > 0.
                            && (1.0..=10000.).contains(&((max - min) / step)),
                        "invalid slider bounds"
                    );
                }
                Block::Range {
                    lower,
                    upper,
                    value,
                    points,
                } => {
                    ensure!(lower > 0. && lower < upper, "invalid range");
                    bindings.number(&value, 0., f64::MAX)?;
                    points_ok(&points)?;
                }
                Block::Bars { label, points } => {
                    text(&label, 96)?;
                    points_ok(&points)?;
                }
            }
        }
    }
    Ok(bindings)
}

fn field(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
/// Validate an ordered, read-only source plan. The host authorizes each source.
pub fn check_query(bytes: &[u8]) -> Result<()> {
    ensure!(bytes.len() <= 16384, "oversize query");
    let plan: Query = serde_json::from_slice(bytes)?;
    ensure!(
        plan.version == 1 && (1..=16).contains(&plan.sources.len()),
        "expected v1 with 1–16 sources"
    );
    let mut ids = BTreeSet::new();
    for s in plan.sources {
        ensure!(
            field(&s.id) && s.id != "wallet" && s.source.split('.').all(field),
            "invalid source {}",
            s.id
        );
        ensure!(s.args.len() <= 16, "too many arguments");
        for (key, arg) in s.args {
            ensure!(field(&key) && arg.len() <= 512, "invalid argument {key}");
            if let Some(reference) = arg.strip_prefix('$') {
                ensure!(
                    reference == "wallet"
                        || reference
                            .split_once('.')
                            .is_some_and(|(id, key)| ids.contains(id) && field(key)),
                    "invalid reference {arg}"
                );
            }
        }
        ensure!(ids.insert(s.id), "duplicate source ID");
    }
    Ok(())
}

fn read(path: &Path, max: u64) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path).with_context(|| path.display().to_string())?;
    ensure!(
        meta.is_file() && meta.len() <= max,
        "expected a regular file up to {max} bytes at {}",
        path.display()
    );
    Ok(fs::read(path)?)
}

fn check_formats(bytes: &[u8], bindings: &Bindings) -> Result<()> {
    let formats: BTreeMap<String, String> = serde_json::from_slice(bytes)?;
    for (key, format) in formats {
        ensure!(
            bindings.required.contains(&key),
            "unknown formatted binding {key}"
        );
        let mut parts = format.split(':');
        let unit = parts.next().unwrap_or_default();
        let scale = parts.next().and_then(|s| s.parse::<u64>().ok());
        let precision = parts.next().and_then(|s| s.parse::<u8>().ok());
        ensure!(
            (matches!(unit, "$" | "%") || (unit.len() <= 16 && field(unit)))
                && matches!(scale, Some(1..=1_000_000_000_000_000))
                && matches!(precision, Some(0..=12))
                && parts.next().is_none(),
            "invalid format for {key}"
        );
    }
    Ok(())
}

/// Read-only files supplied by one position extension.
#[derive(Debug, Clone, Copy)]
pub struct PositionView<'a> {
    pub query: &'a [u8],
    pub view: &'a [u8],
    pub derive: &'a [u8],
    pub formats: Option<&'a [u8]>,
}

#[cfg(feature = "release")]
pub(crate) fn paths(dir: &str) -> [String; 4] {
    ["query.json", "view.json", "derive.star", "formats.json"]
        .map(|file| format!("positions/{dir}/{file}"))
}

impl<'a> PositionView<'a> {
    #[cfg(feature = "release")]
    pub(crate) fn from_members(dir: &str, members: &'a BTreeMap<String, Vec<u8>>) -> Option<Self> {
        let [query, view, derive, formats] =
            paths(dir).map(|path| members.get(&path).map(Vec::as_slice));
        Some(Self {
            query: query?,
            view: view?,
            derive: derive?,
            formats,
        })
    }

    /// Check the query and presentation contract. The host separately compiles
    /// the script in its restricted runtime before it can run.
    pub fn check(&self) -> Result<Bindings> {
        check_query(self.query).context("query.json")?;
        let bindings = check_view(self.view).context("view.json")?;
        if let Some(formats) = self.formats {
            ensure!(formats.len() <= 16384, "oversize formats.json");
            check_formats(formats, &bindings).context("formats.json")?;
        }
        ensure!(
            self.derive.len() <= 65536 && !std::str::from_utf8(self.derive)?.trim().is_empty(),
            "invalid derive.star"
        );
        Ok(bindings)
    }
}

/// Check a local bundle's descriptors and fixture envelopes without executing code.
pub fn check_directory(dir: &Path) -> Result<Bindings> {
    let formats = dir.join("formats.json");
    let formats = formats
        .try_exists()?
        .then(|| read(&formats, 16384))
        .transpose()?;
    let bindings = PositionView {
        query: &read(&dir.join("query.json"), 16384)?,
        view: &read(&dir.join("view.json"), 65536)?,
        derive: &read(&dir.join("derive.star"), 65536)?,
        formats: formats.as_deref(),
    }
    .check()?;
    let fixtures = dir.join("fixtures");
    ensure!(
        fs::symlink_metadata(&fixtures)?.is_dir(),
        "expected fixtures directory"
    );
    let mut count = 0;
    for entry in fs::read_dir(fixtures)? {
        let path = entry?.path();
        if !path.extension().is_some_and(|e| e == "json") {
            continue;
        }
        count += 1;
        ensure!(count <= 64, "too many fixtures");
        let fixture: Value = serde_json::from_slice(&read(&path, 262144)?)
            .with_context(|| path.display().to_string())?;
        ensure!(
            fixture.as_object().is_some_and(|o| !o.is_empty()),
            "expected nonempty object in {}",
            path.display()
        );
    }
    ensure!(count > 0, "expected fixtures/*.json");
    Ok(bindings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn single(block: Value) -> Result<Bindings> {
        check_view(
            json!({"version":1,"tabs":[{"label":"Health","blocks":[block]}]})
                .to_string()
                .as_bytes(),
        )
    }
    #[test]
    fn require_numeric_gauge_inputs() {
        let refs =
            single(json!({"type":"gauge","label":"LTV","value":"$ltv","limit":"$limit"})).unwrap();
        assert!(refs.check_result(&json!({"ltv":32,"limit":90})).is_ok());
        assert!(refs.check_result(&json!({"ltv":"32","limit":90})).is_err());
        assert!(refs.check_result(&json!({"ltv":32})).is_err());
    }
    #[test]
    fn reject_unsupported_blocks_and_controls() {
        for bad in [
            json!({"type":"html","text":"bad"}),
            json!({"type":"note","text":"hello","onClick":"bad"}),
            json!({"type":"slider","key":"x","label":"X","min":0,"max":1,"initial":0,"unit":"%","step":0}),
            json!({"type":"metric","label":"A","value":"$x+1"}),
            json!({"type":"range","lower":5,"upper":1,"value":3,"points":[1]}),
        ] {
            assert!(single(bad).is_err());
        }
        let tab = json!({"label":"Health","blocks":[{"type":"note","text":"OK"}]});
        assert!(check_view(json!({"version":1,"tabs":[tab,tab]}).to_string().as_bytes()).is_err());
    }
    #[test]
    fn query_order_is_explicit() {
        let a = json!({"id":"a","source":"dex.pool","args":{"owner":"$wallet"}});
        let b = json!({"id":"b","source":"dex.tick","args":{"pool":"$a.id"}});
        let plan = |sources: Value| {
            check_query(
                json!({"version":1,"sources":sources})
                    .to_string()
                    .as_bytes(),
            )
        };
        assert!(plan(json!([a, b])).is_ok());
        assert!(plan(json!([b, a])).is_err());
        assert!(plan(json!([a, a])).is_err());
    }
    #[test]
    fn formats_are_bounded() {
        let bindings = single(json!({"type":"metric","label":"Price","value":"$price"})).unwrap();
        assert!(check_formats(br#"{"price":"$:100:2"}"#, &bindings).is_ok());
        assert!(check_formats(br#"{"price":"$:0:2"}"#, &bindings).is_err());
        assert!(check_formats(br#"{"unknown":"$:1:2"}"#, &bindings).is_err());
    }
    #[test]
    fn fixture_envelope() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::create_dir(dir.join("fixtures")).unwrap();
        fs::write(
            dir.join("query.json"),
            r#"{"version":1,"sources":[{"id":"pool","source":"dex.pool"}]}"#,
        )
        .unwrap();
        fs::write(dir.join("view.json"),r#"{"version":1,"tabs":[{"label":"Range","blocks":[{"type":"note","text":"Example"}]}]}"#).unwrap();
        fs::write(dir.join("derive.star"), "{}").unwrap();
        assert!(check_directory(dir).is_err());
        fs::write(dir.join("fixtures/base.json"), r#"{"price":61}"#).unwrap();
        assert!(check_directory(dir).is_ok());
    }
}
