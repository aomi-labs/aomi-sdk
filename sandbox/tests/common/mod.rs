//! The local plain-HTTP upstream and host services the integration tests share.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use aomi_sandbox::{
    Error, ErrorCode, HostServices, ReadReply, SecretOwner, SimRequest, SimResult, View,
};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// What the mock saw: path and lower-case headers per request.
pub type Seen = Arc<Mutex<Vec<(String, HashMap<String, String>)>>>;

/// A local plain-HTTP upstream; `answer` turns a request path into the raw reply.
/// It answers and logs only requests whose `Host` is one of `hosts`: stray local
/// clients may probe the port, and they get a 404.
pub async fn mock<F, Fut>(hosts: &[&'static str], answer: F) -> (SocketAddr, Seen)
where
    F: Fn(String) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Vec<u8>> + Send,
{
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Seen::default();
    let (log, hosts, answer) = (seen.clone(), hosts.to_vec(), Arc::new(answer));
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (log, hosts, answer) = (log.clone(), hosts.clone(), answer.clone());
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut buf = [0u8; 4096];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&head).into_owned();
                let mut lines = text.lines();
                let path = lines
                    .next()
                    .and_then(|l| l.split(' ').nth(1))
                    .unwrap_or("/")
                    .to_owned();
                let headers: HashMap<String, String> = lines
                    .filter_map(|l| l.split_once(':'))
                    .map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_owned()))
                    .collect();
                let listed = headers
                    .get("host")
                    .is_some_and(|host| hosts.contains(&host.as_str()));
                let response = if listed {
                    log.lock().unwrap().push((path.clone(), headers));
                    answer(path).await
                } else {
                    reply("404 Not Found", "", b"")
                };
                let _ = stream.write_all(&response).await;
            });
        }
    });
    (addr, seen)
}

/// A raw JSON reply; `headers` are extra `name: value\r\n` lines.
pub fn reply(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut reply = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{headers}\r\n",
        body.len()
    )
    .into_bytes();
    reply.extend_from_slice(body);
    reply
}

/// Host services that hold one secret, or none, and serve no chain reads.
#[allow(dead_code)]
pub struct Secrets(pub Option<&'static str>);

#[async_trait::async_trait]
impl HostServices for Secrets {
    async fn secret(&self, _: &str, _: &str, _: SecretOwner, _: Option<&str>) -> Option<String> {
        self.0.map(str::to_owned)
    }

    async fn evm_read(&self, _: u64, _: &View, _: &str, _: &Value) -> Result<ReadReply, Error> {
        Err(Error::new(ErrorCode::ChainReadFailed, "unused"))
    }

    async fn svm_read(&self, _: &str, _: &str, _: &Value) -> Result<ReadReply, Error> {
        Err(Error::new(ErrorCode::ChainReadFailed, "unused"))
    }

    async fn simulate(&self, _: &SimRequest) -> Result<SimResult, Error> {
        Err(Error::new(ErrorCode::ChainReadFailed, "unused"))
    }
}
