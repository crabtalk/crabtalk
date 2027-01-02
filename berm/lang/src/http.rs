//! One HTTP request, to a host this service's manifest allows under
//! `[http] fetch`.
//!
//! A header value or the body may carry `{secret:NAME}` for a secret the
//! manifest declares, or `{secret:ID}` for a host-granted resource when the
//! manifest enables `secret_resources`. The host substitutes values on dispatch.

use crate::{
    Error, RawValue, Result,
    abi::wire,
    host::{self, CallError},
    sys,
};
use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::time::Duration;
use serde::de::DeserializeOwned;

/// An upstream API's headers and error context. Secret placeholders remain host-managed.
pub struct Client<'a> {
    pub name: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
}

impl Client<'_> {
    /// Make one request. Non-2xx replies fail with their body and retry metadata.
    pub fn request(&self, method: &str, url: &str, body: &[u8]) -> Result<Response> {
        let response = fetch(method, url, self.headers, body)?;
        if response.is_success() {
            Ok(response)
        } else {
            Err(response.failure(self.name))
        }
    }

    pub fn json<T: DeserializeOwned>(&self, method: &str, url: &str, body: &[u8]) -> Result<T> {
        self.request(method, url, body)?.read(self.name)
    }
}

/// What the far end answered.
#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    /// Whether the status is 2xx.
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// The value of the header `name`, ASCII case ignored.
    pub fn header(&self, name: &str) -> Option<&str> {
        header(&self.headers, name)
    }

    /// The [`media_type`] of its `Content-Type`.
    pub fn media_type(&self) -> Option<&str> {
        self.header("content-type").map(media_type)
    }

    /// Numeric Retry-After delay in seconds; HTTP-date values return `None`.
    pub fn retry_after(&self) -> Option<u64> {
        self.header("retry-after")?.trim().parse().ok()
    }

    /// Format an upstream refusal, including failures carried in a 2xx body.
    pub fn failure(&self, provider: &str) -> Error {
        let detail = String::from_utf8_lossy(&self.body);
        let mut message = format!("{provider} {}: {detail}", self.status);
        for (header, label) in [
            ("retry-after", "retry-after"),
            ("x-request-id", "x-request-id"),
            ("x-ratelimit-reset", "rate-limit-reset"),
        ] {
            if let Some(value) = self.header(header) {
                message.push_str(&format!("; {label}={value}"));
            }
        }
        message.into()
    }

    pub fn read<T: DeserializeOwned>(&self, provider: &str) -> Result<T> {
        self.json()
            .map_err(|error| format!("{provider} returned an unreadable response: {error}").into())
    }

    /// Consume the body as validated JSON without building a value tree.
    pub fn read_raw(self, provider: &str) -> Result<Box<RawValue>> {
        let unreadable = |error| {
            Error::from(format!(
                "{provider} returned an unreadable response: {error}"
            ))
        };
        let body = String::from_utf8(self.body).map_err(|error| {
            Error::from(format!(
                "{provider} returned an unreadable response: {error}"
            ))
        })?;
        RawValue::from_string(if body.is_empty() {
            String::from("null")
        } else {
            body
        })
        .map_err(unreadable)
    }

    /// The body read as JSON.
    pub fn json<T: DeserializeOwned>(&self) -> serde_json::Result<T> {
        serde_json::from_slice(&self.body)
    }
}

/// Make one request and wait for its answer.
///
/// ```ignore
/// let page = berm_lang::http::fetch(
///     "GET",
///     "https://api.example.com/items",
///     &[("Authorization", "Bearer {secret:example}")],
///     b"",
/// )?;
/// ```
///
/// [`CallError::Refused`] reports host policy. Upstream statuses, including
/// 4xx and 5xx, are returned in a [`Response`].
pub fn fetch(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Result<Response, CallError> {
    send(sys::HTTP_FETCH, &Request::new(method, url, headers, body))
}

/// A request for [`fetch_all`] or a single rotating fetch.
pub struct Request<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: &'a [u8],
    /// Milliseconds to wait for an answer; `None` for the call's deadline.
    pub timeout: Option<u64>,
    /// The most bytes of the answer's body this service takes; the host cuts
    /// the rest before it reaches it. `None` for all of it.
    pub limit: Option<usize>,
}

impl<'a> Request<'a> {
    pub fn new(
        method: &'a str,
        url: &'a str,
        headers: &'a [(&'a str, &'a str)],
        body: &'a [u8],
    ) -> Self {
        Self {
            method,
            url,
            headers,
            body,
            timeout: None,
            limit: None,
        }
    }

    /// Ask the host to send this request through its rotating egress pool.
    /// Its destination still needs `[http] fetch` permission.
    pub fn rotating(self) -> RotatingRequest<'a> {
        RotatingRequest(self)
    }
}

pub struct RotatingRequest<'a>(Request<'a>);

impl RotatingRequest<'_> {
    pub fn send(self) -> Result<Response, CallError> {
        send(sys::HTTP_FETCH_ROTATING, &self.0)
    }
}

/// Send `requests` at once, each to a host the manifest declares under
/// `berm.http.fetch` and given up at its own timeout or the call's deadline,
/// and answer each in its place: a [`Response`], or why nothing was.
pub fn fetch_all(requests: &[Request<'_>]) -> Result<Vec<Result<Response, CallError>>, CallError> {
    send_all(sys::HTTP_FETCH_ALL, requests)
}

/// Send literal body bytes; secret placeholders are substituted only in headers.
pub fn fetch_all_literal_body(
    requests: &[Request<'_>],
) -> Result<Vec<Result<Response, CallError>>, CallError> {
    send_all(sys::HTTP_FETCH_ALL_LITERAL_BODY, requests)
}

/// An AWS key the host signs requests with, in AWS Signature Version 4.
///
/// ```ignore
/// const SES: http::Aws = http::Aws {
///     key_id: "AWS_ACCESS_KEY_ID",
///     secret_key: "AWS_SECRET_ACCESS_KEY",
///     region: "us-east-1",
///     service: "ses",
/// };
/// let sent = SES.fetch("POST", url, &[("Content-Type", "application/json")], &body)?;
/// ```
pub struct Aws<'a> {
    /// The name or resource ID of the secret holding the access key ID.
    pub key_id: &'a str,
    /// The name or resource ID of the secret holding the secret access key.
    pub secret_key: &'a str,
    pub region: &'a str,
    /// The service's signing name, which can differ from its host's: `ses` for
    /// `email.us-east-1.amazonaws.com`.
    pub service: &'a str,
}

impl Aws<'_> {
    /// Sign and make one request. The host sets `Authorization`, `X-Amz-Date`
    /// and `X-Amz-Content-Sha256`. Body bytes are sent literally; temporary
    /// keys add their token as `X-Amz-Security-Token: {secret:NAME}`.
    pub fn fetch(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<Response, CallError> {
        self.fetch_all(&[Request::new(method, url, headers, body)])?
            .pop()
            .ok_or_else(unreadable)?
    }

    /// [`fetch_all`], each request signed as [`Aws::fetch`] signs it.
    pub fn fetch_all(
        &self,
        requests: &[Request<'_>],
    ) -> Result<Vec<Result<Response, CallError>>, CallError> {
        let key = [self.key_id, self.secret_key, self.region, self.service];
        send_batch(sys::HTTP_FETCH_ALL_AWS, &key, requests)
    }

    /// Sign `url` so a browser or an app makes this request itself, without the
    /// key. Nothing is sent. Whoever holds the URL can use it until `expires`
    /// runs out, at most an hour, and it cannot be cancelled.
    ///
    /// A PUT with `size` takes a body of exactly that many bytes. The URL holds
    /// the access key ID, whose secret is declared with `masked = false`.
    ///
    /// ```ignore
    /// let link = BUCKET.sign_url("GET", &file, None, Duration::from_secs(300))?;
    /// ```
    pub fn sign_url(
        &self,
        method: &str,
        url: &str,
        size: Option<u64>,
        expires: Duration,
    ) -> Result<String, CallError> {
        let size = size.map(|size| size.to_string()).unwrap_or_default();
        let expires = expires.as_secs().to_string();
        let fields = [
            self.key_id,
            self.secret_key,
            self.region,
            self.service,
            method,
            url,
            &size,
            &expires,
        ]
        .map(str::as_bytes);
        let signed = host::call(sys::HTTP_SIGN_URL_AWS, &wire::request(&fields))?;
        String::from_utf8(signed).map_err(|_| unreadable())
    }
}

fn send_all(
    import: fn(usize, usize) -> u64,
    requests: &[Request<'_>],
) -> Result<Vec<Result<Response, CallError>>, CallError> {
    send_batch(import, &[], requests)
}

/// Send `requests` framed after the fields `before`.
fn send_batch(
    import: fn(usize, usize) -> u64,
    before: &[&str],
    requests: &[Request<'_>],
) -> Result<Vec<Result<Response, CallError>>, CallError> {
    let framed: Vec<Vec<u8>> = requests.iter().map(frame).collect();
    let fields: Vec<&[u8]> = before
        .iter()
        .map(|field| field.as_bytes())
        .chain(framed.iter().map(Vec::as_slice))
        .collect();
    let reply = host::call(import, &wire::request(&fields))?;
    let answers = wire::fields(&reply).map_err(|_| unreadable())?;
    if answers.len() != requests.len() {
        return Err(unreadable());
    }
    answers
        .into_iter()
        .map(|answer| {
            let fields = wire::fields(answer).map_err(|_| unreadable())?;
            let (kind, rest) = fields.split_first().ok_or_else(unreadable)?;
            let why =
                || String::from_utf8_lossy(rest.first().copied().unwrap_or_default()).into_owned();
            Ok(match *kind {
                b"ok" => response(rest),
                b"refused" => {
                    let explanation = rest
                        .get(1)
                        .map(|code| core::str::from_utf8(code))
                        .transpose()
                        .map_err(|_| unreadable())?;
                    Err(CallError::Refused(host::Refusal::from_wire(
                        why(),
                        explanation,
                    )))
                }
                b"failed" => Err(CallError::Failed(why())),
                _ => return Err(unreadable()),
            })
        })
        .collect()
}

fn send(import: fn(usize, usize) -> u64, request: &Request<'_>) -> Result<Response, CallError> {
    let request = frame(request);
    let reply = host::call(import, &request)?;
    response(&wire::fields(&reply).map_err(|_| unreadable())?)
}

/// `request` as [`abi::HTTP_FETCH`] frames it.
fn frame(request: &Request<'_>) -> Vec<u8> {
    let (mut timeout, mut limit) = (itoa::Buffer::new(), itoa::Buffer::new());
    let timeout = match request.timeout {
        Some(value) => timeout.format(value),
        None => "",
    };
    let limit = match request.limit {
        Some(value) => limit.format(value),
        None => "",
    };
    let mut framed = wire::request(&[
        request.method.as_bytes(),
        request.url.as_bytes(),
        request.body,
        timeout.as_bytes(),
        limit.as_bytes(),
    ]);
    for (name, value) in request.headers {
        wire::field(&mut framed, name.as_bytes());
        wire::field(&mut framed, value.as_bytes());
    }
    framed
}

/// The [`Response`] a reply's `fields` hold.
fn response(fields: &[&[u8]]) -> Result<Response, CallError> {
    let [status, body, rest @ ..] = fields else {
        return Err(unreadable());
    };
    if rest.len() % 2 != 0 {
        return Err(unreadable());
    }
    let status = core::str::from_utf8(status)
        .ok()
        .and_then(|status| status.parse().ok())
        .ok_or_else(unreadable)?;
    let headers = rest
        .chunks(2)
        .map(|pair| {
            (
                String::from_utf8_lossy(pair[0]).into_owned(),
                String::from_utf8_lossy(pair[1]).into_owned(),
            )
        })
        .collect();
    Ok(Response {
        status,
        headers,
        body: body.to_vec(),
    })
}

/// The value of the header `name` in `headers`, ASCII case ignored.
pub(crate) fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// What a reply this guest cannot read fails with.
fn unreadable() -> CallError {
    CallError::Failed(String::from("host framed a reply this guest cannot read"))
}

/// The access token an OAuth 2.0 token endpoint at `url` grants for `form`,
/// an `application/x-www-form-urlencoded` body. A refusal fails with the
/// endpoint's `error_description`, else its `error`, else its status.
pub fn token(provider: &str, url: &str, form: &str) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Granted {
        access_token: Option<String>,
        error: Option<String>,
        error_description: Option<String>,
    }
    let response = fetch(
        "POST",
        url,
        &[
            ("Accept", "application/json"),
            ("Content-Type", "application/x-www-form-urlencoded"),
        ],
        form.as_bytes(),
    )?;
    let granted: Granted = response.json().map_err(|_| {
        format!(
            "{provider} answered {} with what this service cannot read",
            response.status
        )
    })?;
    match granted.access_token {
        Some(access) if response.is_success() => Ok(access),
        _ => Err(format!(
            "{provider} refused the grant: {}",
            granted
                .error_description
                .or(granted.error)
                .unwrap_or_else(|| format!("{}", response.status))
        )
        .into()),
    }
}

/// The media type of a `Content-Type` value: without its parameters, as
/// written.
pub fn media_type(value: &str) -> &str {
    value.split(';').next().unwrap_or_default().trim()
}

/// `fields` as `application/x-www-form-urlencoded`.
pub fn form(fields: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (name, value) in fields {
        if !out.is_empty() {
            out.push('&');
        }
        out.push_str(&encode(name));
        out.push('=');
        out.push_str(&encode(value));
    }
    out
}

/// `text` percent-encoded, leaving only unreserved characters.
pub fn encode(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => {
                out.push('%');
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 15) as usize] as char);
            }
        }
    }
    out
}
