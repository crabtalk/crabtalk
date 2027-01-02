//! Outbound HTTP requests to hosts the service declares under `[http] fetch`.
//!
//! berm checks the request against the asking service's [`crate::Deps`],
//! gives a request to an OAuth credential's host that carries no
//! `Authorization` that credential's access token, and substitutes every
//! `{secret:NAME}` in a header value and in the body.
//! Resolving a secret and sending the request are the host's, and arrive as
//! the two closures below.

use crate::{
    Callsite, Reach, Refused, Syscall, abi,
    syscall::{Abort, aws::Signer},
    wire,
};
use anyhow::{Result, anyhow, bail};
use berm_abi::secrets::Id;
use berm_api::host::Failure;
use futures_util::future;
use std::{
    future::Future,
    str,
    sync::{Arc, atomic::AtomicU64},
    time::{Duration, SystemTime},
};
use url::{Host, Url};

/// What opens a secret's name in a header value.
const SECRET: &str = "{secret:";
/// The most seconds a signed URL works for.
const MAX_EXPIRY: u64 = 3_600;

/// One request, as the host is handed it: allowed by the manifest, and every
/// secret already substituted.
#[derive(Debug, Clone)]
pub struct Request {
    /// What the asking service was deployed as.
    pub service: String,
    /// The sending invocation, as `Callsite::chain` and `Callsite::span`.
    pub chain: u64,
    pub span: u32,
    /// Byte counter present only for a marked request.
    pub rotation: Option<Arc<AtomicU64>>,
    pub method: String,
    pub url: String,
    /// The host `url` names, lowercased, without port or credentials.
    pub host: String,
    /// How the asking service's manifest declares `host`.
    pub reach: Reach,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// How long the asking service waits for an answer, within its call's
    /// deadline; `None` for the deadline alone.
    pub timeout: Option<Duration>,
    /// The most body bytes the asking service takes of its answer. The host
    /// stops reading the body there and answers it cut; `None` for the host's
    /// own bound.
    pub limit: Option<usize>,
}

impl Request {
    /// Its bytes on the wire as metered: the URL, header names and values, and
    /// body.
    pub fn size(&self) -> usize {
        self.url.len() + self.body.len() + headers(&self.headers)
    }
}

/// What the host got back.
#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Serve `berm.http.fetch`.
///
/// `secret` is handed the callsite, a secret's name and the request's host,
/// and answers the value granted for that triple or `None`. `send` performs
/// the request; it is not handed one the manifest does not allow. A guest
/// suspended on `send` cannot notice its deadline, so `send` bounds itself by
/// [`Callsite::deadline`] and does not follow redirects.
pub fn fetch<S, Sent, R, Found>(send: S, secret: R) -> Syscall
where
    S: Fn(Callsite, Request) -> Sent + Send + Sync + 'static,
    Sent: Future<Output = Result<Response>> + Send + 'static,
    R: Fn(Callsite, String, String) -> Found + Send + Sync + 'static,
    Found: Future<Output = Result<Option<String>>> + Send + 'static,
{
    serve_fetch(abi::HTTP_FETCH, false, send, secret)
}

pub fn fetch_rotating<S, Sent, R, Found>(send: S, secret: R) -> Syscall
where
    S: Fn(Callsite, Request) -> Sent + Send + Sync + 'static,
    Sent: Future<Output = Result<Response>> + Send + 'static,
    R: Fn(Callsite, String, String) -> Found + Send + Sync + 'static,
    Found: Future<Output = Result<Option<String>>> + Send + 'static,
{
    serve_fetch(abi::HTTP_FETCH_ROTATING, true, send, secret)
}

fn serve_fetch<S, Sent, R, Found>(name: &str, rotating: bool, send: S, secret: R) -> Syscall
where
    S: Fn(Callsite, Request) -> Sent + Send + Sync + 'static,
    Sent: Future<Output = Result<Response>> + Send + 'static,
    R: Fn(Callsite, String, String) -> Found + Send + Sync + 'static,
    Found: Future<Output = Result<Option<String>>> + Send + 'static,
{
    let (send, secret) = (Arc::new(send), Arc::new(secret));
    Syscall {
        name: name.to_owned(),
        call: Arc::new(move |at: Callsite, request: Vec<u8>| {
            let (send, secret) = (send.clone(), secret.clone());
            Box::pin(async move {
                let response =
                    answer(&at, Kind::Plain, rotating, &request, &*send, &*secret).await?;
                let mut reply = Vec::new();
                write(&mut reply, &response);
                Ok(reply)
            })
        }),
    }
}

/// Serve `berm.http.fetch_all`: a batch of [`fetch`] requests, each to a
/// host the manifest declares under `[http] fetch`, sent through `send` at
/// once and answered in order, a refusal or failure answering its own place.
pub fn fetch_all<S, Sent, R, Found>(send: S, secret: R) -> Syscall
where
    S: Fn(Callsite, Request) -> Sent + Send + Sync + 'static,
    Sent: Future<Output = Result<Response>> + Send + 'static,
    R: Fn(Callsite, String, String) -> Found + Send + Sync + 'static,
    Found: Future<Output = Result<Option<String>>> + Send + 'static,
{
    serve_all(Batch::Plain, send, secret)
}

pub fn fetch_all_literal_body<S, Sent, R, Found>(send: S, secret: R) -> Syscall
where
    S: Fn(Callsite, Request) -> Sent + Send + Sync + 'static,
    Sent: Future<Output = Result<Response>> + Send + 'static,
    R: Fn(Callsite, String, String) -> Found + Send + Sync + 'static,
    Found: Future<Output = Result<Option<String>>> + Send + 'static,
{
    serve_all(Batch::LiteralBody, send, secret)
}

/// Serve `berm.http.fetch_all.aws`: a [`fetch_all_literal_body`] batch, each
/// request signed for AWS once its headers' secrets are substituted.
pub fn fetch_all_aws<S, Sent, R, Found>(send: S, secret: R) -> Syscall
where
    S: Fn(Callsite, Request) -> Sent + Send + Sync + 'static,
    Sent: Future<Output = Result<Response>> + Send + 'static,
    R: Fn(Callsite, String, String) -> Found + Send + Sync + 'static,
    Found: Future<Output = Result<Option<String>>> + Send + 'static,
{
    serve_all(Batch::Aws, send, secret)
}

/// Serve `berm.http.sign_url.aws`: a URL on a host the manifest declares under
/// `[http] fetch`, signed with the key `secret` grants for that host.
pub fn sign_url_aws<R, Found>(secret: R) -> Syscall
where
    R: Fn(Callsite, String, String) -> Found + Send + Sync + 'static,
    Found: Future<Output = Result<Option<String>>> + Send + 'static,
{
    let secret = Arc::new(secret);
    Syscall {
        name: abi::HTTP_SIGN_URL_AWS.to_owned(),
        call: Arc::new(move |at: Callsite, asked: Vec<u8>| {
            let secret = secret.clone();
            Box::pin(async move {
                let fields = abi::wire::fields(&asked)?;
                let key = Key::read(&fields)?;
                let method = wire::text(&fields, 4, "method")?;
                let to = Destination::read(&at, wire::text(&fields, 5, "url")?)?;
                let size = match wire::text(&fields, 6, "size")? {
                    "" => None,
                    bytes => Some(
                        bytes
                            .parse()
                            .map_err(|_| anyhow!("size {bytes:?} is not a count of bytes"))?,
                    ),
                };
                let seconds = wire::text(&fields, 7, "expiry")?;
                let expires = seconds
                    .parse()
                    .ok()
                    .filter(|seconds| (1..=MAX_EXPIRY).contains(seconds))
                    .ok_or_else(|| {
                        Refused(format!(
                            "a signed URL works for 1 to {MAX_EXPIRY} seconds, not {seconds}"
                        ))
                    })?;
                if !at.deps.unmasked(key.id) {
                    return Err(Refused(format!(
                        "a signed URL shows its access key ID, and {} does not declare {:?} with masked = false",
                        at.service, key.id
                    ))
                    .into());
                }
                let signer = key.signer(&at, &*secret, &to.host).await?;
                let url = signer.sign_url(
                    method,
                    &to.url,
                    size,
                    Duration::from_secs(expires),
                    SystemTime::now(),
                )?;
                Ok(url.into_bytes())
            })
        }),
    }
}

/// Which batch call is served.
#[derive(Clone, Copy)]
enum Batch {
    Plain,
    LiteralBody,
    Aws,
}

impl Batch {
    fn name(self) -> &'static str {
        match self {
            Self::Plain => abi::HTTP_FETCH_ALL,
            Self::LiteralBody => abi::HTTP_FETCH_ALL_LITERAL_BODY,
            Self::Aws => abi::HTTP_FETCH_ALL_AWS,
        }
    }
}

/// What a request undergoes past its headers' secrets.
#[derive(Clone, Copy)]
enum Kind<'a> {
    /// Its body's secrets are substituted.
    Plain,
    LiteralBody,
    Aws(Key<'a>),
}

/// An AWS key by its secrets' names, and what it signs for.
#[derive(Clone, Copy)]
struct Key<'a> {
    id: &'a str,
    secret: &'a str,
    region: &'a str,
    service: &'a str,
}

impl<'a> Key<'a> {
    /// A request's first four fields.
    fn read(fields: &[&'a [u8]]) -> Result<Self> {
        Ok(Self {
            id: wire::text(fields, 0, "access key ID")?,
            secret: wire::text(fields, 1, "secret access key")?,
            region: wire::text(fields, 2, "region")?,
            service: wire::text(fields, 3, "AWS service")?,
        })
    }

    /// The key itself, as `secret` grants it for `host`.
    async fn signer<R, Found>(&self, at: &Callsite, secret: &R, host: &str) -> Result<Signer>
    where
        R: Fn(Callsite, String, String) -> Found,
        Found: Future<Output = Result<Option<String>>>,
    {
        let open = async |name: &str| {
            granted(at, secret, host, name)
                .await?
                .ok_or_else(|| ungranted(at, name, host))
        };
        Ok(Signer {
            key_id: open(self.id).await?,
            secret_key: open(self.secret).await?,
            region: self.region.to_owned(),
            service: self.service.to_owned(),
        })
    }
}

fn serve_all<S, Sent, R, Found>(batch: Batch, send: S, secret: R) -> Syscall
where
    S: Fn(Callsite, Request) -> Sent + Send + Sync + 'static,
    Sent: Future<Output = Result<Response>> + Send + 'static,
    R: Fn(Callsite, String, String) -> Found + Send + Sync + 'static,
    Found: Future<Output = Result<Option<String>>> + Send + 'static,
{
    let (send, secret) = (Arc::new(send), Arc::new(secret));
    Syscall {
        name: batch.name().to_owned(),
        call: Arc::new(move |at: Callsite, sent: Vec<u8>| {
            let (send, secret) = (send.clone(), secret.clone());
            Box::pin(async move {
                let fields = abi::wire::fields(&sent)?;
                let (kind, requests) = match batch {
                    Batch::Plain => (Kind::Plain, fields.as_slice()),
                    Batch::LiteralBody => (Kind::LiteralBody, fields.as_slice()),
                    Batch::Aws => (Kind::Aws(Key::read(&fields)?), &fields[4..]),
                };
                let answers = future::join_all(
                    requests
                        .iter()
                        .map(|request| answer(&at, kind, false, request, &*send, &*secret)),
                )
                .await;
                if let Some(abort) = answers
                    .iter()
                    .find_map(|answer| answer.as_ref().err()?.downcast_ref::<Abort>())
                {
                    return Err(Abort(abort.0.clone()).into());
                }
                let mut reply = Vec::new();
                for answered in &answers {
                    abi::wire::nested(&mut reply, |framed| match answered {
                        Ok(response) => {
                            abi::wire::field(framed, b"ok");
                            write(framed, response);
                        }
                        Err(error) if error.is::<Refused>() => {
                            let message = format!("{error:#}");
                            let body = error.downcast_ref::<Failure>().map(|failure| &failure.body);
                            let explanation = body.and_then(|body| body["explain"].as_str());
                            let message = body
                                .and_then(|body| body["error"].as_str())
                                .unwrap_or(&message);
                            framed
                                .extend_from_slice(&abi::wire::http_refusal(message, explanation));
                        }
                        Err(error) => {
                            abi::wire::field(framed, b"failed");
                            abi::wire::field(framed, format!("{error:#}").as_bytes());
                        }
                    });
                }
                Ok(reply)
            })
        }),
    }
}

/// Decode the request and substitute its secrets before dispatch.
async fn answer<S, Sent, R, Found>(
    at: &Callsite,
    kind: Kind<'_>,
    rotating: bool,
    request: &[u8],
    send: &S,
    secret: &R,
) -> Result<Response>
where
    S: Fn(Callsite, Request) -> Sent,
    Sent: Future<Output = Result<Response>>,
    R: Fn(Callsite, String, String) -> Found,
    Found: Future<Output = Result<Option<String>>>,
{
    let mut request = read(at, request, rotating)?;
    if let Some(secret) = at.deps.oauth_secret(&request.host)
        && !request
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("authorization"))
    {
        request
            .headers
            .push(("Authorization".into(), format!("Bearer {SECRET}{secret}}}")));
    }
    let mut headers = Vec::with_capacity(request.headers.len());
    for (name, value) in request.headers {
        match substitute(at, secret, &request.host, value.as_bytes()).await? {
            Substituted::Untouched => headers.push((name, value)),
            Substituted::Done(found) => headers.push((name, String::from_utf8(found)?)),
            Substituted::Unset(_) => {}
        }
    }
    request.headers = headers;
    match kind {
        Kind::Plain => match substitute(at, secret, &request.host, &request.body).await? {
            Substituted::Untouched => {}
            Substituted::Done(found) => request.body = found,
            Substituted::Unset(name) => return Err(ungranted(at, &name, &request.host)),
        },
        Kind::LiteralBody => {}
        Kind::Aws(key) => {
            let signer = key.signer(at, secret, &request.host).await?;
            signer.sign(&mut request, SystemTime::now())?;
        }
    }
    send(at.clone(), request).await
}

/// What [`substitute`] made of a text.
enum Substituted {
    /// It names no secret.
    Untouched,
    /// Every secret it names replaced by its value.
    Done(Vec<u8>),
    /// It names this secret of an optional credential, granted nowhere for
    /// the request's host.
    Unset(String),
}

/// `text` with every `{secret:NAME}` replaced by what `secret` grants the
/// asking service for `host`.
async fn substitute<R, Found>(
    at: &Callsite,
    secret: &R,
    host: &str,
    text: &[u8],
) -> Result<Substituted>
where
    R: Fn(Callsite, String, String) -> Found,
    Found: Future<Output = Result<Option<String>>>,
{
    let opens = |rest: &[u8]| {
        rest.windows(SECRET.len())
            .position(|w| w == SECRET.as_bytes())
    };
    let mut next = opens(text);
    if next.is_none() {
        return Ok(Substituted::Untouched);
    }
    let mut substituted = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = next {
        let after = &rest[start + SECRET.len()..];
        let Some(end) = after.iter().position(|&byte| byte == b'}') else {
            bail!("{SECRET} is opened and never closed");
        };
        let name = str::from_utf8(&after[..end])?;
        let Some(found) = granted(at, secret, host, name).await? else {
            return Ok(Substituted::Unset(name.to_owned()));
        };
        substituted.extend_from_slice(&rest[..start]);
        substituted.extend_from_slice(found.as_bytes());
        rest = &after[end + 1..];
        next = opens(rest);
    }
    substituted.extend_from_slice(rest);
    Ok(Substituted::Done(substituted))
}

/// The value of the secret `name` for `host`, `None` when its credential is
/// optional and unset.
async fn granted<R, Found>(
    at: &Callsite,
    secret: &R,
    host: &str,
    name: &str,
) -> Result<Option<String>>
where
    R: Fn(Callsite, String, String) -> Found,
    Found: Future<Output = Result<Option<String>>>,
{
    let resource = Id::try_from(name).is_ok();
    if resource {
        if !at.deps.secret_resources {
            return Err(
                Refused(format!("{} does not declare secret_resources", at.service)).into(),
            );
        }
    } else {
        if !at.deps.secrets.iter().any(|declared| declared == name) {
            return Err(Refused(format!(
                "{} does not declare the secret {name:?}",
                at.service
            ))
            .into());
        }
        if !at
            .deps
            .secret_hosts(name)
            .iter()
            .any(|allowed| allowed == host)
        {
            return Err(ungranted(at, name, host));
        }
    }
    let found = secret(at.clone(), name.to_owned(), host.to_owned()).await?;
    if found.is_none() && (resource || !at.deps.optional(name)) {
        return Err(ungranted(at, name, host));
    }
    Ok(found)
}

/// The refusal of a request naming `name`, granted nowhere for `host`.
fn ungranted(at: &Callsite, name: &str, host: &str) -> anyhow::Error {
    Refused(format!(
        "no secret {name:?} is granted to {} for {host}",
        at.service
    ))
    .into()
}

/// The bytes of `headers`' names and values.
fn headers(headers: &[(String, String)]) -> usize {
    headers
        .iter()
        .map(|(name, value)| name.len() + value.len())
        .sum()
}

/// A URL on a host the manifest declares under `[http] fetch`.
struct Destination {
    url: String,
    host: String,
    reach: Reach,
}

impl Destination {
    fn read(at: &Callsite, url: &str) -> Result<Self> {
        let parsed = Url::parse(url)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"));
        let Some((url, host)) = parsed.and_then(|parsed| {
            let host = match parsed.host()? {
                Host::Domain(domain) => domain.to_owned(),
                Host::Ipv4(ip) => ip.to_string(),
                Host::Ipv6(ip) => ip.to_string(),
            };
            Some((String::from(parsed), host))
        }) else {
            bail!("{url} is not an http or https URL with a host");
        };
        let reach = at.deps.http.reach(abi::HTTP_FETCH, &host).ok_or_else(|| {
            Refused(format!(
                "{} does not declare {host} in [http] for {}",
                at.service,
                abi::HTTP_FETCH
            ))
        })?;
        Ok(Self { url, host, reach })
    }
}

/// Decode a fetch request and check its destination.
fn read(at: &Callsite, request: &[u8], rotating: bool) -> Result<Request> {
    let fields = abi::wire::fields(request)?;
    let method = wire::text(&fields, 0, "method")?.to_owned();
    let url = wire::text(&fields, 1, "url")?;
    let Some(body) = fields.get(2) else {
        bail!("request has no body");
    };
    let timeout = match wire::text(&fields, 3, "timeout")? {
        "" => None,
        millis => Some(Duration::from_millis(millis.parse().map_err(|_| {
            anyhow!("timeout {millis:?} is not a count of milliseconds")
        })?)),
    };
    let limit = match wire::text(&fields, 4, "limit")? {
        "" => None,
        bytes => Some(
            bytes
                .parse()
                .map_err(|_| anyhow!("limit {bytes:?} is not a count of bytes"))?,
        ),
    };
    let trailing = &fields[5..];
    if trailing.len() % 2 != 0 {
        bail!("a header has a name and no value");
    }
    let mut headers = Vec::with_capacity(trailing.len() / 2);
    for pair in trailing.chunks(2) {
        headers.push((
            str::from_utf8(pair[0])?.to_owned(),
            str::from_utf8(pair[1])?.to_owned(),
        ));
    }
    let Destination { url, host, reach } = Destination::read(at, url)?;
    Ok(Request {
        service: at.service.to_string(),
        chain: at.chain,
        span: at.span,
        rotation: rotating.then(Arc::default),
        method,
        host,
        reach,
        url,
        headers,
        body: body.to_vec(),
        timeout,
        limit,
    })
}

fn write(reply: &mut Vec<u8>, response: &Response) {
    let status = response.status.to_string();
    reply.reserve(
        8 * (1 + response.headers.len())
            + status.len()
            + response.body.len()
            + headers(&response.headers),
    );
    abi::wire::field(reply, status.as_bytes());
    abi::wire::field(reply, &response.body);
    for (name, value) in &response.headers {
        abi::wire::field(reply, name.as_bytes());
        abi::wire::field(reply, value.as_bytes());
    }
}
