//! The exit codes callers of the `aomi-openapi` binary branch on.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;

fn gen_specs(args: &[&str]) -> i32 {
    let root = tempfile::tempdir().unwrap();
    Command::new(env!("CARGO_BIN_EXE_aomi-openapi"))
        .args(["--root", root.path().to_str().unwrap(), "gen-specs"])
        .args(args)
        .env_remove("GITHUB_TOKEN")
        .status()
        .unwrap()
        .code()
        .unwrap()
}

/// The exit code for a `--from-url` whose server gives `reply`.
fn from_url(reply: &'static str) -> i32 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/spec", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.read(&mut [0; 4096]);
        let _ = stream.write_all(reply.as_bytes());
    });
    gen_specs(&["demo", "--from-url", &url])
}

#[test]
fn a_named_spec_is_found_or_an_error() {
    let ok = "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\nopenapi: 3.0.3\npaths: {}\n";
    assert_eq!(from_url(ok), 0);
    for reply in [
        "HTTP/1.1 404 Not Found\r\nconnection: close\r\n\r\n",
        "HTTP/1.1 401 Unauthorized\r\nconnection: close\r\n\r\n",
        "HTTP/1.1 503 Service Unavailable\r\nconnection: close\r\n\r\n",
        "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n<html>docs</html>",
        "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n{\"message\":\"openapi\"}",
        "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\nsee the openapi: page",
        "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\nopenapi: [3.0.3",
        "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n{\"openapi\":null}",
        "",
    ] {
        assert_eq!(from_url(reply), 1, "{reply}");
    }
}

#[test]
fn hosts_that_do_not_exist_are_not_found() {
    // A DNS label has at most 63 characters, so no guessed host can exist.
    let name = "a".repeat(64);
    assert_eq!(gen_specs(&[&name, "--source", "well-known"]), 3);
}

#[test]
fn a_search_that_cannot_run_is_an_error() {
    assert_eq!(gen_specs(&["demo", "--source", "github"]), 1);
}
