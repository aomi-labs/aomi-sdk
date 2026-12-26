//! `wasi:http` egress (CONTRACT.md §6 and amendment A1): exact-host allowlist on
//! HTTPS 443, public addresses only, pacing, a record of every reply taken before
//! secret injection, redirect refusal and the `aomi-record` response header.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use bytes::{Bytes, BytesMut};
use http::header::{ACCEPT, CONTENT_TYPE, HOST, HeaderName, HeaderValue, RETRY_AFTER};
use http::uri::{PathAndQuery, Scheme};
use http::{Request, Response, StatusCode, Uri};
use http_body_util::BodyExt;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use wasmtime_wasi_http::io::TokioIo;
use wasmtime_wasi_http::{Error as HttpError, RequestOptions, WasiBody, WasiHttpHooks};

use crate::config::Pace;
use crate::grant::{Asked, BODY_CAP, HttpGrant};
use crate::sandbox::Call;
use crate::{Error, ErrorCode};

const RECORD_HEADER: &str = "aomi-record";
/// Bodies up to this size are kept in the record; larger ones keep their hash.
const RECORD_BODY_CAP: usize = 1024 * 1024;

/// One reply as the host saw it. `path` is taken before secret injection.
#[derive(Clone, Debug)]
pub struct HttpRecord {
    pub seq: u32,
    pub host: String,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub body_sha256: [u8; 32],
    /// `None` when the body was above 1 MiB.
    pub body: Option<Bytes>,
    /// When the whole reply had arrived, on the host's clock.
    pub received_at: SystemTime,
    /// When the venue says it computed the reply, in Unix milliseconds, where
    /// the reader's grant says to look.
    pub venue_time_ms: Option<u64>,
}

/// Every HTTP record of one call, numbered from 0.
#[derive(Debug, Default)]
pub(crate) struct HttpLedger {
    pub records: Vec<HttpRecord>,
    /// Body bytes of every reply, charged chunk by chunk as they arrive.
    pub reply_bytes: usize,
    /// A listed host that could not be reached, or broke off its reply.
    pub unanswered: bool,
}

impl HttpLedger {
    fn push(
        &mut self,
        host: &str,
        method: String,
        path: String,
        status: u16,
        body: &Bytes,
        venue_time_ms: Option<u64>,
    ) -> u32 {
        let seq = self.records.len() as u32;
        self.records.push(HttpRecord {
            seq,
            host: host.to_owned(),
            method,
            path,
            status,
            body_sha256: Sha256::digest(body).into(),
            body: (body.len() <= RECORD_BODY_CAP).then(|| body.clone()),
            received_at: SystemTime::now(),
            venue_time_ms,
        });
        seq
    }
}

/// The longest 429 pause a publisher's `Retry-After` can set.
const MAX_PAUSE: Duration = Duration::from_secs(3600);

/// Token buckets per (package, host), shared by every call of a [`crate::Sandbox`].
#[derive(Default)]
pub(crate) struct Pacer {
    buckets: Mutex<HashMap<(String, String), Bucket>>,
}

/// `tokens` are what the bucket holds at instant `at`; `at` is in the future while
/// a 429 pause lasts. Tokens go negative while requests wait for them.
struct Bucket {
    tokens: f64,
    at: Instant,
}

impl Pacer {
    /// Takes `cost` tokens and returns how long to wait for them; `Err` carries
    /// the wait when it is longer than `max_wait` (nothing is taken then).
    fn reserve(&self, package: &str, pace: &Pace, cost: f64) -> Result<Duration, Duration> {
        let now = Instant::now();
        let mut buckets = self.buckets.lock().unwrap();
        let bucket = buckets
            .entry((package.to_owned(), pace.host.clone()))
            .or_insert(Bucket {
                tokens: pace.burst(),
                at: now,
            });
        if bucket.at < now {
            let refill = pace.per_second() * (now - bucket.at).as_secs_f64();
            bucket.tokens = (bucket.tokens + refill).min(pace.burst());
            bucket.at = now;
        }
        // A rate slow enough to overflow a `Duration` is simply too long a wait.
        let refill =
            Duration::try_from_secs_f64((cost - bucket.tokens).max(0.0) / pace.per_second())
                .unwrap_or(Duration::MAX);
        let wait = bucket
            .at
            .saturating_duration_since(now)
            .saturating_add(refill);
        if wait > pace.max_wait() {
            return Err(wait);
        }
        bucket.tokens -= cost;
        Ok(wait)
    }

    /// Reserves `cost` tokens and sleeps until they are due. A 429 that pauses the
    /// bucket meanwhile holds this request too; `Err` carries the wait when the
    /// total passes `max_wait`.
    async fn take(&self, package: &str, pace: &Pace, cost: f64) -> Result<(), Duration> {
        let mut sleep = self.reserve(package, pace, cost)?;
        let mut waited = sleep;
        while !sleep.is_zero() {
            tokio::time::sleep(sleep).await;
            sleep = self.paused(package, &pace.host);
            waited += sleep;
            if waited > pace.max_wait() {
                return Err(sleep);
            }
        }
        Ok(())
    }

    /// What is left of the bucket's 429 pause.
    fn paused(&self, package: &str, host: &str) -> Duration {
        self.buckets
            .lock()
            .unwrap()
            .get(&(package.to_owned(), host.to_owned()))
            .map_or(Duration::ZERO, |b| {
                b.at.saturating_duration_since(Instant::now())
            })
    }

    /// A 429: empty the bucket and pause it, for at most [`MAX_PAUSE`].
    fn pause(&self, package: &str, host: &str, pause: Duration) {
        let at = Instant::now() + pause.min(MAX_PAUSE);
        self.buckets.lock().unwrap().insert(
            (package.to_owned(), host.to_owned()),
            Bucket { tokens: 0.0, at },
        );
    }
}

/// Host-side address overrides and the fixture runner's egress policy.
#[derive(Clone, Default)]
pub(crate) struct Resolver {
    pub hosts: HashMap<String, SocketAddr>,
    pub local_only: bool,
}

/// The call's `wasi:http` hooks.
pub(crate) struct Egress {
    call: Arc<Call>,
    requests: u32,
}

enum Target {
    Tls(SocketAddr),
    /// Test-only resolve switch: plain HTTP to a local address.
    Plain(SocketAddr),
}

type Sent = Result<
    (
        Response<WasiBody>,
        Box<dyn Future<Output = Result<(), HttpError>> + Send>,
    ),
    HttpError,
>;

impl Egress {
    pub fn new(call: Arc<Call>) -> Self {
        Self { call, requests: 0 }
    }

    /// The checks that need no I/O: request count, HTTPS, port 443, listed host.
    fn admit(&mut self, request: &Request<WasiBody>) -> Result<String, Error> {
        self.requests += 1;
        let limit = self.call.limits.http_requests;
        if self.requests > limit {
            return Err(Error::new(
                ErrorCode::HttpLimit,
                format!("more than {limit} HTTP requests"),
            ));
        }
        let uri = request.uri();
        let host = uri.host().unwrap_or_default();
        if uri.scheme() != Some(&Scheme::HTTPS)
            || uri.port_u16().is_some_and(|port| port != 443)
            || !self.call.config.allows(host)
        {
            return Err(Error::new(
                ErrorCode::HttpHostNotAllowed,
                format!(
                    "{} is not an allowed HTTPS host",
                    uri.authority().map_or("", |a| a.as_str())
                ),
            ));
        }
        Ok(host.to_owned())
    }
}

impl WasiHttpHooks for Egress {
    fn send_request(
        &mut self,
        request: Request<WasiBody>,
        _options: Option<RequestOptions>,
        _fut: Box<dyn Future<Output = Result<(), HttpError>> + Send>,
    ) -> Box<dyn Future<Output = Sent> + Send> {
        let admitted = self.admit(&request);
        let call = self.call.clone();
        Box::new(async move {
            let host = admitted.map_err(|error| call.refuse_http(error))?;
            let response = call.fetch(host, request).await?;
            Ok((
                response,
                Box::new(async { Ok(()) }) as Box<dyn Future<Output = _> + Send>,
            ))
        })
    }
}

impl Call {
    /// Notes a host that did not answer. A refusal of ours is not one.
    fn answered<T>(&self, result: Result<T, HttpError>) -> Result<T, HttpError> {
        let ours = matches!(&result, Err(HttpError::InternalError(_)));
        self.ledger.lock().unwrap().unanswered |= result.is_err() && !ours;
        result
    }

    fn refuse_http(&self, error: Error) -> HttpError {
        HttpError::InternalError(Some(self.refuse(error).to_string()))
    }

    async fn fetch(
        &self,
        host: String,
        mut request: Request<WasiBody>,
    ) -> Result<Response<WasiBody>, HttpError> {
        let method = request.method().as_str().to_owned();
        let path = request
            .uri()
            .path_and_query()
            .map_or("/", PathAndQuery::as_str)
            .to_owned();
        let grant = self.granted(&host, &mut request).await?;
        self.pace(&host, &path)
            .await
            .map_err(|error| self.refuse_http(error))?;
        let target = self.answered(self.target(&host).await)?;
        request.headers_mut().remove(RECORD_HEADER);
        self.inject(&host, &mut request).await?;
        let (mut parts, body) = self.answered(self.exchange(target, &host, request).await)?;
        let venue_time = grant.and_then(|grant| grant.venue_time(&body));
        let seq = self.ledger.lock().unwrap().push(
            &host,
            method,
            path,
            parts.status.as_u16(),
            &body,
            venue_time,
        );
        if parts.status.is_redirection() {
            return Err(self.refuse_http(Error::new(
                ErrorCode::HttpRedirectRefused,
                format!(
                    "{host} answered {}; redirects are not followed",
                    parts.status
                ),
            )));
        }
        if parts.status == StatusCode::TOO_MANY_REQUESTS && self.config.pace(&host).is_some() {
            let pause = parts
                .headers
                .get(RETRY_AFTER)
                .and_then(|v| v.to_str().ok()?.trim().parse().ok())
                .map_or(Duration::from_secs(2), Duration::from_secs);
            self.pacer.pause(&self.pace_key, &host, pause);
        }
        parts.headers.insert(RECORD_HEADER, HeaderValue::from(seq));
        let body = http_body_util::Full::new(body)
            .map_err(|never| match never {})
            .boxed_unsync();
        Ok(Response::from_parts(parts, body))
    }

    /// Holds a reader's request to its grants and returns the one that covers
    /// it. The request is rebuilt from what was checked, with none of the
    /// package's own headers.
    async fn granted(
        &self,
        host: &str,
        request: &mut Request<WasiBody>,
    ) -> Result<Option<HttpGrant>, HttpError> {
        let Some(scope) = &self.reader else {
            return Ok(None);
        };
        let empty = http_body_util::Empty::new()
            .map_err(|never| match never {})
            .boxed_unsync();
        let mut sent = std::mem::replace(request.body_mut(), empty);
        let mut body = BytesMut::new();
        while let Some(frame) = sent.frame().await {
            if let Ok(data) = frame?.into_data() {
                body.extend_from_slice(&data);
                if body.len() > BODY_CAP {
                    return Err(self.refuse_http(Error::new(
                        ErrorCode::HttpLimit,
                        format!("a reader's request body is above {BODY_CAP} bytes"),
                    )));
                }
            }
        }
        let body = body.freeze();
        let asked = Asked {
            host,
            method: request.method().as_str(),
            path: request.uri().path(),
            query: request.uri().query(),
            body: &body,
        };
        let holder = scope.holder.as_ref();
        let Some(grant) = scope.grants.iter().find(|g| g.covers(&asked, holder)) else {
            return Err(self.refuse_http(Error::new(
                ErrorCode::HttpNotGranted,
                format!(
                    "reader {} may not send this {} {host}{}",
                    scope.name, asked.method, asked.path
                ),
            )));
        };
        let grant = grant.clone();
        let json = HeaderValue::from_static("application/json");
        let authority =
            HeaderValue::from_str(host).map_err(|_| HttpError::HttpRequestUriInvalid)?;
        let headers = request.headers_mut();
        headers.clear();
        headers.insert(HOST, authority);
        headers.insert(ACCEPT, json.clone());
        if !body.is_empty() {
            headers.insert(CONTENT_TYPE, json);
        }
        *request.body_mut() = http_body_util::Full::new(body)
            .map_err(|never| match never {})
            .boxed_unsync();
        Ok(Some(grant))
    }

    async fn pace(&self, host: &str, path: &str) -> Result<(), Error> {
        let Some(pace) = self.config.pace(host) else {
            return Ok(());
        };
        if let Some(slot) = &pace.skip_with
            && self.secret(slot).await.is_some()
        {
            return Ok(());
        }
        self.pacer
            .take(&self.pace_key, pace, pace.cost(path))
            .await
            .map_err(|wait| {
                Error::new(
                    ErrorCode::HttpPaced,
                    format!("{host} is paced; retry after {} ms", wait.as_millis()),
                )
            })
    }

    /// Resolves the host and refuses non-public addresses before connecting.
    async fn target(&self, host: &str) -> Result<Target, HttpError> {
        if let Some(addr) = self.resolve.hosts.get(host)
            && (!self.resolve.local_only || addr.ip().is_loopback())
        {
            return Ok(Target::Plain(*addr));
        }
        if self.resolve.local_only {
            return Err(self.refuse_http(Error::new(
                ErrorCode::HttpHostNotAllowed,
                format!("{host} has no loopback fixture endpoint"),
            )));
        }
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, 443))
            .await
            .map_err(|_| HttpError::DnsError {
                rcode: None,
                info_code: None,
            })?
            .collect();
        if let Some(addr) = addrs.iter().find(|addr| !public(addr.ip())) {
            return Err(self.refuse_http(Error::new(
                ErrorCode::HttpHostNotAllowed,
                format!("{host} resolves to the non-public address {}", addr.ip()),
            )));
        }
        addrs
            .first()
            .map(|addr| Target::Tls(*addr))
            .ok_or(HttpError::DestinationNotFound)
    }

    /// Injects every slot that lists this host and has a value.
    async fn inject(&self, host: &str, request: &mut Request<WasiBody>) -> Result<(), HttpError> {
        for slot in self
            .config
            .secrets
            .iter()
            .filter(|s| s.hosts.iter().any(|h| h == host))
        {
            let Some(value) = self.secret(&slot.name).await else {
                continue;
            };
            let invalid = || {
                HttpError::InternalError(Some(format!("secret {} cannot be injected", slot.name)))
            };
            if let Some(header) = &slot.header {
                let text = slot
                    .format
                    .as_deref()
                    .map_or(value.clone(), |f| f.replace("{}", &value));
                let name = HeaderName::try_from(header.as_str()).map_err(|_| invalid())?;
                let mut value = HeaderValue::try_from(text).map_err(|_| invalid())?;
                value.set_sensitive(true);
                request.headers_mut().insert(name, value);
            } else if let Some(key) = &slot.query {
                let pair = form_urlencoded::Serializer::new(String::new())
                    .append_pair(key, &value)
                    .finish();
                let mut parts = request.uri().clone().into_parts();
                let joined = match &parts.path_and_query {
                    Some(pq) if pq.query().is_some() => format!("{pq}&{pair}"),
                    Some(pq) => format!("{pq}?{pair}"),
                    None => format!("/?{pair}"),
                };
                parts.path_and_query = Some(joined.parse().map_err(|_| invalid())?);
                *request.uri_mut() = Uri::from_parts(parts).map_err(|_| invalid())?;
            }
        }
        Ok(())
    }

    /// Sends the request and buffers the reply.
    async fn exchange(
        &self,
        target: Target,
        host: &str,
        mut request: Request<WasiBody>,
    ) -> Result<(http::response::Parts, Bytes), HttpError> {
        let origin = request
            .uri()
            .path_and_query()
            .cloned()
            .unwrap_or_else(|| PathAndQuery::from_static("/"));
        *request.uri_mut() = Uri::from(origin);
        match target {
            Target::Plain(addr) => {
                let tcp = TcpStream::connect(addr).await.map_err(HttpError::Connect)?;
                self.over(tcp, request).await
            }
            Target::Tls(addr) => {
                let tcp = TcpStream::connect(addr).await.map_err(HttpError::Connect)?;
                let name = rustls::pki_types::ServerName::try_from(host.to_owned())
                    .map_err(|_| HttpError::HttpRequestUriInvalid)?;
                let tls = tokio_rustls::TlsConnector::from(TLS.clone())
                    .connect(name, tcp)
                    .await
                    .map_err(HttpError::Tls)?;
                self.over(tls, request).await
            }
        }
    }

    /// Charges each body chunk to the call's reply bytes as it arrives, so
    /// concurrent requests share one budget.
    async fn over<S>(
        &self,
        stream: S,
        request: Request<WasiBody>,
    ) -> Result<(http::response::Parts, Bytes), HttpError>
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        let (mut sender, conn) =
            hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
        // Aborted when this future ends or is dropped with the call.
        let _conn = wasmtime_wasi::runtime::spawn(conn);
        let (parts, mut body) = sender.send_request(request).await?.into_parts();
        let mut bytes = BytesMut::new();
        while let Some(frame) = body.frame().await {
            if let Ok(data) = frame?.into_data() {
                let total = {
                    let mut ledger = self.ledger.lock().unwrap();
                    ledger.reply_bytes += data.len();
                    ledger.reply_bytes
                };
                if total > self.limits.http_reply_bytes {
                    return Err(self.refuse_http(Error::new(
                        ErrorCode::HttpLimit,
                        format!("HTTP replies passed {} bytes", self.limits.http_reply_bytes),
                    )));
                }
                bytes.extend_from_slice(&data);
            }
        }
        Ok((parts, bytes.freeze()))
    }
}

static TLS: LazyLock<Arc<rustls::ClientConfig>> = LazyLock::new(|| {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.into(),
    };
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("ring supports the default TLS versions")
    .with_root_certificates(roots)
    .with_no_client_auth();
    Arc::new(config)
});

/// Not loopback, private, link-local, shared, documentation, multicast or unspecified.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_multicast()
                || a == 0
                || (a == 100 && b & 0xc0 == 64))
        }
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => public(v4.into()),
            None => {
                !(v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || v6.is_unique_local()
                    || v6.is_unicast_link_local())
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_non_public_addresses() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:127.0.0.1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "2606:4700:4700::1111"] {
            assert!(public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn paces_and_pauses() {
        let pace: Pace = toml::from_str("host = \"h\"\nrate = \"2/1s\"").unwrap();
        let pacer = Pacer::default();
        assert_eq!(pacer.reserve("p", &pace, 1.0), Ok(Duration::ZERO));
        assert_eq!(pacer.reserve("p", &pace, 1.0), Ok(Duration::ZERO));
        let wait = pacer.reserve("p", &pace, 1.0).unwrap();
        assert!(
            wait > Duration::from_millis(400) && wait <= Duration::from_millis(500),
            "{wait:?}"
        );
        assert_eq!(pacer.reserve("other", &pace, 1.0), Ok(Duration::ZERO));
        pacer.pause("p", "h", Duration::from_secs(30));
        assert!(pacer.reserve("p", &pace, 1.0).is_err());
    }

    /// A hostile `Retry-After` cannot panic under the bucket lock, which would
    /// poison it for every later paced call; the pause is capped.
    #[test]
    fn a_huge_retry_after_is_capped() {
        let pace: Pace = toml::from_str("host = \"h\"\nrate = \"1/1s\"").unwrap();
        let pacer = Pacer::default();
        pacer.pause("p", "h", Duration::from_secs(u64::MAX));
        assert!(pacer.paused("p", "h") <= MAX_PAUSE);
        assert!(pacer.reserve("p", &pace, 1.0).is_err());
        assert_eq!(pacer.reserve("q", &pace, 1.0), Ok(Duration::ZERO));
    }

    /// A rate too slow for a `Duration` refuses the call instead of panicking.
    #[test]
    fn an_extreme_rate_refuses_without_panicking() {
        let pace: Pace = toml::from_str("host = \"h\"\nrate = \"1/1s\"").unwrap();
        let slow: Pace =
            toml::from_str("host = \"h\"\nrate = \"1/18446744073709551615s\"\nburst = 0").unwrap();
        let pacer = Pacer::default();
        assert_eq!(pacer.reserve("r", &slow, 4e9), Err(Duration::MAX));
        assert_eq!(pacer.reserve("q", &pace, 1.0), Ok(Duration::ZERO));
    }

    #[tokio::test]
    async fn a_pause_holds_a_waiting_request() {
        let pace: Pace = toml::from_str("host = \"h\"\nrate = \"10/1s\"\nburst = 1").unwrap();
        let pacer = Pacer::default();
        assert_eq!(pacer.reserve("p", &pace, 1.0), Ok(Duration::ZERO));
        // B waits about 100 ms for its token; a 429 pauses the bucket meanwhile.
        let (waited, ()) = tokio::join!(pacer.take("p", &pace, 1.0), async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            pacer.pause("p", "h", Duration::from_secs(10));
        });
        assert!(
            waited.is_err_and(|wait| wait > Duration::from_secs(9)),
            "{waited:?}"
        );
    }
}
