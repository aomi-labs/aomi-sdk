use eyre::{Context, Result, bail, eyre};
use inquire::Select;
use serde::Deserialize;

use super::{SpecHit, fetch_text, http_client};

const SEARCH_URL: &str = "https://api.github.com/search/code";

#[derive(Debug, Deserialize)]
struct SearchResp {
    /// GitHub ran out of time, so `items` may miss matches.
    incomplete_results: bool,
    items: Vec<Item>,
}

#[derive(Debug, Deserialize)]
struct Item {
    path: String,
    html_url: String,
    repository: Repo,
}

#[derive(Debug, Deserialize)]
struct Repo {
    full_name: String,
    description: Option<String>,
}

pub fn find(name: &str) -> Result<Option<SpecHit>> {
    let token = std::env::var("GITHUB_TOKEN").context("code search needs GITHUB_TOKEN")?;

    let query = format!(
        "{name} filename:openapi extension:yaml OR filename:openapi extension:json \
         OR filename:swagger extension:yaml OR filename:swagger extension:json"
    );

    let client = http_client()?;
    let resp = client
        .get(SEARCH_URL)
        .query(&[("q", query.as_str()), ("per_page", "10")])
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .context("github code search failed")?;

    let status = resp.status();
    let text = resp.text()?;
    if !status.is_success() {
        bail!("github search returned {status}: {text}");
    }
    let parsed: SearchResp =
        serde_json::from_str(&text).context("github search response not JSON")?;

    let Some(item) = choose(parsed, |labels| {
        // Esc is an error here too, so it reads as "not decided".
        let pick = Select::new("github match — pick a candidate (esc to skip):", labels)
            .raw_prompt()
            .context("no github match was picked")?;
        Ok(pick.index)
    })?
    else {
        return Ok(None);
    };

    // html_url is e.g. https://github.com/<org>/<repo>/blob/<sha>/path/to/openapi.yaml
    // Convert to raw.githubusercontent.com.
    let raw = item
        .html_url
        .replacen("github.com", "raw.githubusercontent.com", 1)
        .replacen("/blob/", "/", 1);

    let body = fetch_text(&raw).context("github raw fetch failed")?;
    let hit = SpecHit::parse(body, &raw, "github", None)?
        .ok_or_else(|| eyre!("{raw} is not an OpenAPI document"))?;
    Ok(Some(hit))
}

/// The match `pick` selects by index. `None` only when a complete search has no
/// matches: one that was cut short, or that ends without a pick, does not show
/// that there is no spec.
fn choose(
    found: SearchResp,
    pick: impl FnOnce(Vec<String>) -> Result<usize>,
) -> Result<Option<Item>> {
    if found.items.is_empty() {
        if found.incomplete_results {
            bail!("github search was incomplete");
        }
        return Ok(None);
    }
    let labels = found
        .items
        .iter()
        .map(|i| {
            let desc = i.repository.description.as_deref().unwrap_or("");
            format!(
                "{} — {} ({})",
                i.repository.full_name,
                i.path,
                truncate(desc, 60)
            )
        })
        .collect();
    let index = pick(labels)?;
    Ok(found.items.into_iter().nth(index))
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}…", &s[..max])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(incomplete: bool, matches: usize) -> SearchResp {
        let item = r#"{"path":"openapi.yaml","html_url":"https://github.com/a/b/blob/c/openapi.yaml",
            "repository":{"full_name":"a/b","description":null}}"#;
        let items = vec![item; matches].join(",");
        serde_json::from_str(&format!(
            r#"{{"total_count":{matches},"incomplete_results":{incomplete},"items":[{items}]}}"#
        ))
        .unwrap()
    }

    #[test]
    fn only_a_complete_search_without_matches_is_no_match() {
        assert!(choose(found(false, 0), |_| panic!()).unwrap().is_none());
        assert!(choose(found(true, 0), |_| panic!()).is_err());
        for incomplete in [false, true] {
            assert!(choose(found(incomplete, 2), |_| bail!("esc")).is_err());
            assert!(choose(found(incomplete, 2), |_| Ok(1)).unwrap().is_some());
        }
    }
}
