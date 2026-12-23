use dns_lookup::{LookupErrorKind, getaddrinfo};
use eyre::{Result, bail};
use reqwest::StatusCode;

use super::{SpecHit, detect_format, fetch_text, http_client};

/// Standard paths a lot of modern APIs publish their OpenAPI spec at.
/// We append each to a small set of host guesses derived from the package name.
const PATHS: &[&str] = &[
    "/openapi.json",
    "/openapi.yaml",
    "/api/openapi.json",
    "/api/openapi.yaml",
    "/swagger.json",
    "/swagger.yaml",
    "/v1/openapi.json",
    "/v2/openapi.json",
    "/api-docs",
];

/// Probes the well-known paths of each host guessed from the package name.
/// `Ok(None)` means every host either does not exist or serves no spec there;
/// a host that could not answer is an error, since it may have one.
pub fn find(name: &str) -> Result<Option<SpecHit>> {
    let origins: Vec<String> = host_guesses(name)
        .iter()
        .map(|host| format!("https://{host}"))
        .collect();
    probe(&origins)
}

/// Loads the spec the caller named; anything but a spec is an error.
pub fn fetch(url: &str) -> Result<SpecHit> {
    let body = fetch_text(url)?;
    if !looks_like_spec(&body) {
        bail!("{url} is not an OpenAPI document");
    }
    Ok(hit(url, body))
}

fn probe(origins: &[String]) -> Result<Option<SpecHit>> {
    let client = http_client()?;
    let mut unanswered = Vec::new();
    for origin in origins {
        for path in PATHS {
            let url = format!("{origin}{path}");
            let reply = client.get(&url).send().and_then(|resp| {
                let status = resp.status();
                Ok((status, resp.text()?))
            });
            match reply {
                Ok((status, body)) if status.is_success() => {
                    if looks_like_spec(&body) {
                        return Ok(Some(hit(&url, body)));
                    }
                }
                Ok((StatusCode::NOT_FOUND | StatusCode::GONE, _)) => {}
                Ok((status, _)) => unanswered.push(format!("{url} returned {status}")),
                // A host that fails to answer once is not asked for its other paths.
                Err(e) => {
                    if !(e.is_connect() && is_unregistered(origin)) {
                        unanswered.push(format!("{:#}", eyre::Report::new(e)));
                    }
                    break;
                }
            }
        }
    }
    if !unanswered.is_empty() {
        bail!("{}", unanswered.join("; "));
    }
    Ok(None)
}

/// Whether DNS answers that the host has no address. A resolver that fails to
/// answer (`EAI_AGAIN`) does not count.
fn is_unregistered(origin: &str) -> bool {
    let url = reqwest::Url::parse(origin).ok();
    let Some(host) = url.as_ref().and_then(|url| url.host_str()) else {
        return false;
    };
    matches!(
        getaddrinfo(Some(host), None, None).map_err(|e| e.kind()),
        Err(LookupErrorKind::NoName | LookupErrorKind::NoData)
    )
}

fn hit(url: &str, body: String) -> SpecHit {
    SpecHit {
        format: detect_format(&body),
        body,
        source_url: url.to_string(),
        source_kind: "well-known",
        version: None,
    }
}

fn host_guesses(name: &str) -> Vec<String> {
    let p = name.to_lowercase();
    vec![
        format!("api.{p}.com"),
        format!("{p}.com"),
        format!("api.{p}.xyz"),
        format!("{p}.xyz"),
        format!("api.{p}.io"),
        format!("{p}.io"),
    ]
}

fn looks_like_spec(body: &str) -> bool {
    // Some specs put the `openapi` key after big `components`/`paths` blocks,
    // so scan the whole body rather than just the first window.
    let lower = body.to_lowercase();
    lower.contains("\"openapi\"")
        || lower.contains("openapi:")
        || lower.contains("\"swagger\"")
        || lower.contains("swagger:")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// A local origin that gives every request the same reply.
    fn origin(reply: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let _ = stream.read(&mut [0; 4096]);
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        origin
    }

    const MISSING: &str = "HTTP/1.1 404 Not Found\r\nconnection: close\r\n\r\n";
    const PAGE: &str = "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n<html>welcome</html>";
    const SPEC: &str = "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\nopenapi: 3.0.3";
    const DENIED: &str = "HTTP/1.1 403 Forbidden\r\nconnection: close\r\n\r\n";
    const DOWN: &str = "HTTP/1.1 503 Service Unavailable\r\nconnection: close\r\n\r\n";
    const TRUNCATED: &str = "HTTP/1.1 200 OK\r\ncontent-length: 99\r\n\r\nopenapi";

    #[test]
    fn hosts_that_answer_without_a_spec_are_no_match() {
        assert!(probe(&[origin(MISSING), origin(PAGE)]).unwrap().is_none());
    }

    #[test]
    fn a_host_that_cannot_answer_is_an_error() {
        for reply in [DENIED, DOWN, TRUNCATED] {
            assert!(probe(&[origin(reply), origin(MISSING)]).is_err(), "{reply}");
        }
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
        assert!(probe(&[format!("http://{}", closed.unwrap())]).is_err());
    }

    #[test]
    fn a_later_host_with_a_spec_wins_over_an_earlier_failure() {
        let hit = probe(&[origin(DOWN), origin(SPEC)]).unwrap().unwrap();
        assert_eq!(hit.body, "openapi: 3.0.3");
    }
}
