use std::collections::BTreeMap;

use serde_json::json;

use super::*;

fn fixture(value: Value) -> Fixture {
    Fixture::from_value(value).unwrap()
}

#[test]
fn a_minimal_case_reads_with_defaults_and_round_trips() {
    let case = fixture(json!({
        "tool": "prices",
        "args": { "tokens": ["ETH"] },
        "exchanges": [{
            "request": { "method": "GET", "host": "coins.llama.fi", "path": "/p",
                         "query": { "searchWidth": "4h" } },
            "reply": { "status": 500, "headers": { "content-type": "text/plain" },
                       "body": "Internal Server Error" }
        }],
        "expect": { "error": "upstream_status" }
    }));
    assert_eq!(case.version, 1);
    assert!(case.secrets.is_empty() && case.evm_reads.is_empty());
    assert_eq!(case.exchanges[0].request.body, None);
    assert_eq!(case.expect, Expect::Error("upstream_status".into()));
    let written = serde_json::to_value(&case).unwrap();
    assert!(written.get("version").is_none() && written.get("secrets").is_none());
    assert_eq!(fixture(written), case);
}

#[test]
fn unknown_fields_and_newer_versions_are_refused() {
    let base = json!({ "tool": "t", "args": {}, "expect": { "data": null } });
    let mut extra = base.clone();
    extra["exchange"] = json!([]);
    assert!(
        Fixture::from_value(extra)
            .unwrap_err()
            .contains("unknown field")
    );
    let mut newer = base.clone();
    newer["version"] = json!(2);
    assert!(Fixture::from_value(newer).unwrap_err().contains("format 2"));
    let mut tagged = base;
    tagged["$schema"] = json!("../../schema/fixture-v1.schema.json");
    tagged["version"] = json!(1);
    assert_eq!(
        fixture(tagged).schema.as_deref(),
        Some("../../schema/fixture-v1.schema.json")
    );
}

#[test]
fn the_committed_schema_is_current() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/schema/fixture-v1.schema.json");
    let generated = format!("{}\n", serde_json::to_string_pretty(&schema()).unwrap());
    if std::env::var_os("AOMI_UPDATE_SCHEMA").is_some() {
        std::fs::write(path, &generated).unwrap();
    }
    let committed = std::fs::read_to_string(path).unwrap_or_default();
    assert!(
        committed == generated,
        "{path} is stale; rerun with AOMI_UPDATE_SCHEMA=1"
    );
    let schema = schema();
    assert_eq!(schema["additionalProperties"], json!(false));
    assert_eq!(schema["required"], json!(["tool", "args", "expect"]));
}

#[test]
fn expectations_compare_exactly() {
    let data = Expect::Data(json!({ "a": 1 }));
    assert!(data.check(&Observed::Data(json!({ "a": 1 }))).is_ok());
    let err = data.check(&Observed::Data(json!({ "a": 2 }))).unwrap_err();
    assert_eq!(err, r#"expected {"data":{"a":1}}, got data {"a":2}"#);
    let refusal = Observed::Refused {
        code: "http_host_not_allowed".into(),
        message: "x".into(),
    };
    assert!(
        Expect::Refused("http_host_not_allowed".into())
            .check(&refusal)
            .is_ok()
    );
    assert!(
        Expect::Error("http_host_not_allowed".into())
            .check(&refusal)
            .unwrap_err()
            .contains("got refusal [http_host_not_allowed] x")
    );
}

fn replies() -> Replies {
    let read = |view: Value, params: Value| {
        serde_json::from_value(json!({
            "chain_id": 1, "view": view, "method": "eth_call", "params": params, "result": "0x01"
        }))
        .unwrap()
    };
    Replies::new(
        vec![
            read(json!("latest"), json!([{"to": "0xaa"}, "latest"])),
            read(json!({"staged": [7]}), json!([{"to": "0xaa"}, "latest"])),
        ],
        vec![],
        vec![],
    )
}

#[test]
fn matched_reads_are_consumed_once() {
    let mut replies = replies();
    let params = json!([{"to": "0xaa"}, "latest"]);
    let reply = replies
        .evm_read(1, &View::Latest, "eth_call", &params)
        .unwrap();
    assert_eq!(reply.result, "\"0x01\"");
    assert!(
        replies
            .evm_read(1, &View::Latest, "eth_call", &params)
            .is_err()
    );
    let err = replies.finish().unwrap_err();
    assert!(
        err.contains("unexpected evm read: chain 1 eth_call"),
        "{err}"
    );
    assert!(
        err.contains("not made") && err.contains("Staged([7])"),
        "{err}"
    );
}

#[test]
fn a_staged_view_is_not_latest() {
    let mut replies = replies();
    let params = json!([{"to": "0xaa"}, "latest"]);
    let err = replies
        .evm_read(1, &View::Staged(vec![8]), "eth_call", &params)
        .unwrap_err();
    assert!(
        err.contains("Staged([8])") && err.contains("unused expectations"),
        "{err}"
    );
    assert!(
        replies
            .evm_read(1, &View::Staged(vec![7]), "eth_call", &params)
            .is_ok()
    );
}

#[test]
fn unconsumed_replies_fail_and_chains_are_listed() {
    let replies = replies();
    assert_eq!(replies.chains(), vec![AgentChain::Evm(1)]);
    let err = replies.finish().unwrap_err();
    assert_eq!(
        err.matches("expected chain call not made").count(),
        2,
        "{err}"
    );
}

#[test]
fn a_recorded_failure_answers_with_its_error() {
    let read: SvmRead = serde_json::from_value(json!({
        "cluster": "mainnet-beta", "method": "getBalance", "params": ["k"], "error": "rpc down"
    }))
    .unwrap();
    let mut replies = Replies::new(vec![], vec![read], vec![]);
    assert_eq!(
        replies.svm_read("mainnet-beta", "getBalance", &json!(["k"])),
        Err("rpc down".into())
    );
    assert!(replies.finish().is_ok());
}

#[test]
fn a_simulation_matches_on_its_whole_request_ignoring_case() {
    let sim: Simulation = serde_json::from_value(json!({
        "request": {
            "chain_id": 1, "from": "0xAB", "prefix": [3],
            "calls": [{"to": "0xCD", "data": "0x0A"}],
            "reads": [{"balance": "0xAB"}]
        },
        "result": {
            "block": 9, "block_hash": "0xh",
            "calls": [{"status": "succeeded", "return_data": "0x02", "gas_used": 5}],
            "reads": [{"ok": "0x03"}, {"err": "boom"}]
        }
    }))
    .unwrap();
    let mut replies = Replies::new(vec![], vec![], vec![sim]);
    let request = |prefix: Vec<u32>| SimRequest {
        chain_id: 1,
        from: "0xab".into(),
        prefix,
        calls: vec![SimCall {
            to: "0xcd".into(),
            data: "0x0a".into(),
            value: String::new(),
        }],
        reads: vec![SimRead::Balance("0xab".into())],
    };
    assert!(replies.simulate(&request(vec![])).is_err());
    let result = replies.simulate(&request(vec![3])).unwrap();
    assert_eq!(result.block, 9);
    assert_eq!(result.calls[0].status, SimStatus::Succeeded);
    assert_eq!(result.reads[1], SimReadResult::Err("boom".into()));
    assert!(
        replies
            .finish()
            .unwrap_err()
            .contains("unexpected simulation")
    );
}

fn seen(path: &str, query: &str, body: &[u8]) -> Seen {
    Seen {
        method: "POST".into(),
        host: "api.example.com".into(),
        path: path.into(),
        raw_query: query.into(),
        headers: [("x-api-key".to_owned(), "k".to_owned())].into(),
        body: body.to_vec(),
    }
}

fn request(value: Value) -> Request {
    serde_json::from_value(value).unwrap()
}

#[test]
fn requests_match_on_query_headers_and_body() {
    let secrets = BTreeMap::new();
    let want = request(json!({
        "method": "post", "host": "api.example.com", "path": "/v1",
        "query": { "a": "1", "b": "x%2Cy" },
        "headers": { "x-api-key": "k", "authorization": null },
        "body": { "amount": "5", "deadline": 0 },
        "any": ["/deadline"]
    }));
    let body = br#"{"amount":"5","deadline":1733000000}"#;
    assert!(want.matches(&seen("/v1", "b=x%2Cy&a=1", body), &secrets));
    assert!(!want.matches(&seen("/v1", "a=1&b=x,y", body), &secrets));
    assert!(!want.matches(
        &seen("/v1", "b=x%2Cy&a=1", br#"{"amount":"6","deadline":1}"#),
        &secrets
    ));
    assert!(!want.matches(&seen("/v1", "b=x%2Cy&a=1", br#"{"amount":"5"}"#), &secrets));
    let mut with_auth = seen("/v1", "b=x%2Cy&a=1", body);
    with_auth.headers.insert("authorization".into(), "x".into());
    assert!(!want.matches(&with_auth, &secrets));
    let raw = request(json!({
        "method": "POST", "host": "api.example.com", "path": "/v1", "raw_query": "a=1&b=2"
    }));
    assert!(raw.matches(&seen("/v1", "a=1&b=2", b""), &secrets));
    assert!(!raw.matches(&seen("/v1", "b=2&a=1", b""), &secrets));
}

#[test]
fn signed_requests_are_checked_against_the_slot() {
    let secrets: BTreeMap<_, _> = [
        ("SECRET".to_owned(), "s3cret".to_owned()),
        ("LMTS".to_owned(), "c2VjcmV0".to_owned()),
    ]
    .into();
    let want = request(json!({
        "method": "POST", "host": "api.example.com", "path": "/v1",
        "query": { "symbol": "BTCUSDT" }, "signed_by": "SECRET"
    }));
    let signed = "symbol=BTCUSDT&timestamp=1700000000000";
    let signature = &hex(&http::hmac(b"s3cret", signed.as_bytes()))[2..];
    let query = format!("{signed}&signature={signature}");
    assert!(want.matches(&seen("/v1", &query, b""), &secrets));
    assert!(!want.matches(
        &seen("/v1", &format!("{signed}&signature=00"), b""),
        &secrets
    ));

    let header = request(json!({
        "method": "POST", "host": "api.example.com", "path": "/v1", "header_signed_by": "LMTS",
        "body": { "a": 1 }
    }));
    let timestamp = "2024-01-01T00:00:00.000Z";
    let prehash = format!("{timestamp}\nPOST\n/v1\n{{\"a\":1}}");
    let mut sent = seen("/v1", "", br#"{"a":1}"#);
    sent.headers
        .insert("lmts-timestamp".into(), timestamp.into());
    sent.headers.insert(
        "lmts-signature".into(),
        STANDARD.encode(http::hmac(b"secret", prehash.as_bytes())),
    );
    assert!(header.matches(&sent, &secrets));
    sent.headers.insert("lmts-signature".into(), "AAAA".into());
    assert!(!header.matches(&sent, &secrets));
}

use base64::{Engine, engine::general_purpose::STANDARD};

#[test]
fn exchanges_are_strict_and_the_verdict_runs_in_order() {
    let case = fixture(json!({
        "tool": "t", "args": {},
        "exchanges": [{
            "request": { "method": "POST", "host": "api.example.com", "path": "/v1" },
            "reply": { "status": 200, "body": { "ok": true } }
        }],
        "expect": { "data": { "ok": true } }
    }));
    let replies = case.replies();
    let mut exchanges = case.exchanges();
    let ok = Observed::Data(json!({ "ok": true }));
    let unused = verdict(&case.expect, &ok, None, None, &replies, &exchanges, 0).unwrap_err();
    assert!(
        unused.contains("expected requests not made: POST api.example.com/v1"),
        "{unused}"
    );

    assert!(exchanges.answer(&seen("/v2", "", b"")).is_none());
    let reply = exchanges.answer(&seen("/v1", "", b"")).unwrap();
    assert_eq!(reply.body_bytes(), br#"{"ok":true}"#);
    let unexpected = verdict(&case.expect, &ok, None, None, &replies, &exchanges, 2).unwrap_err();
    assert!(
        unexpected.starts_with("unexpected requests:"),
        "{unexpected}"
    );

    let mut exchanges = case.exchanges();
    exchanges.answer(&seen("/v1", "", b"")).unwrap();
    assert!(verdict(&case.expect, &ok, None, None, &replies, &exchanges, 1).is_ok());
    assert_eq!(
        verdict(&case.expect, &ok, None, None, &replies, &exchanges, 2).unwrap_err(),
        "2 HTTP records for 1 exchanges"
    );
}

#[test]
fn hex_round_trips_and_refuses_partial_bytes() {
    assert_eq!(hex(&[0x0a, 0xff]), "0x0aff");
    assert_eq!(unhex("0x0aFF").unwrap(), vec![0x0a, 0xff]);
    assert_eq!(unhex("0aff").unwrap(), vec![0x0a, 0xff]);
    assert!(unhex("0x0").is_err() && unhex("0xzz").is_err());
}

/// Every fixture case under `AOMI_FIXTURE_DIR` (a packages checkout:
/// `packages/<name>/fixtures/*.json`) reads, and writing it back loses
/// nothing. Files without `tool` and `expect` are other test data.
#[test]
#[ignore = "needs AOMI_FIXTURE_DIR"]
fn every_fixture_file_reads_losslessly() {
    let root =
        std::path::PathBuf::from(std::env::var("AOMI_FIXTURE_DIR").expect("set AOMI_FIXTURE_DIR"));
    let (mut cases, mut other, mut failures) = (0, 0, Vec::new());
    for package in std::fs::read_dir(root.join("packages")).unwrap().flatten() {
        let Ok(files) = std::fs::read_dir(package.path().join("fixtures")) else {
            continue;
        };
        for path in files.flatten().map(|e| e.path()) {
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let value: Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            if value.get("tool").is_none() || value.get("expect").is_none() {
                other += 1;
                continue;
            }
            cases += 1;
            let outcome = Fixture::from_value(value).and_then(|case| {
                let again = Fixture::from_value(serde_json::to_value(&case).unwrap())?;
                if again == case {
                    Ok(())
                } else {
                    Err("changed after writing it back".into())
                }
            });
            if let Err(e) = outcome {
                failures.push(format!("{}: {e}", path.display()));
            }
        }
    }
    eprintln!("{cases} fixture cases read, {other} other JSON files skipped");
    assert!(cases > 0);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
