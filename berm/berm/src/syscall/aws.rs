//! AWS Signature Version 4, on an outgoing request or in a URL handed out.

use crate::{Refused, syscall::http::Request};
use anyhow::{Context, Result, bail};
use aws_credential_types::Credentials;
use aws_sigv4::{
    http_request::{
        self, PayloadChecksumKind, PercentEncodingMode, SignableBody, SignableRequest,
        SignatureLocation, SigningInstructions, SigningSettings, UriPathNormalizationMode,
    },
    sign::v4,
};
use std::{
    fmt::Write,
    time::{Duration, SystemTime},
};
use url::Url;

/// The service whose paths are signed as they are sent.
const S3: &str = "s3";
/// The token of temporary keys.
const TOKEN: &str = "x-amz-security-token";
/// What signing sets itself, whatever the service sent.
const SET: [&str; 3] = ["authorization", "x-amz-date", "x-amz-content-sha256"];
/// What signing adds to a URL's query.
const QUERY: [&str; 8] = [
    "x-amz-algorithm",
    "x-amz-content-sha256",
    "x-amz-credential",
    "x-amz-date",
    "x-amz-expires",
    "x-amz-security-token",
    "x-amz-signature",
    "x-amz-signedheaders",
];

/// An access key, and the region and AWS service it signs for.
pub struct Signer {
    pub key_id: String,
    pub secret_key: String,
    pub region: String,
    /// Its signing name, as `ses` for `email.us-east-1.amazonaws.com`.
    pub service: String,
}

impl Signer {
    /// Sign `request` as sent at `at`, its `Authorization` and `X-Amz-Date`
    /// replaced. Nothing it holds may change afterwards.
    pub fn sign(&self, request: &mut Request, at: SystemTime) -> Result<()> {
        let mut token = None;
        request.headers.retain_mut(|(name, value)| {
            if name.eq_ignore_ascii_case(TOKEN) {
                token = Some(std::mem::take(value));
                return false;
            }
            !SET.iter().any(|set| name.eq_ignore_ascii_case(set))
        });
        request.url = self.address(&request.url)?.into();
        let mut settings = SigningSettings::default();
        settings.payload_checksum_kind = PayloadChecksumKind::XAmzSha256;
        let signable = SignableRequest::new(
            &request.method,
            &request.url,
            request
                .headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
            SignableBody::Bytes(&request.body),
        )
        .context("the request cannot be signed for AWS")?;
        let signed = self.signature(signable, token, settings, at)?;
        request.headers.extend(
            signed
                .headers()
                .map(|(name, value)| (name.to_owned(), value.to_owned())),
        );
        Ok(())
    }

    /// `url` signed for a `method` request made within `expires` of `at`, its
    /// body exactly `size` bytes when given.
    pub fn sign_url(
        &self,
        method: &str,
        url: &str,
        size: Option<u64>,
        expires: Duration,
        at: SystemTime,
    ) -> Result<String> {
        let mut url = self.address(url)?;
        if let Some((name, _)) = url
            .query_pairs()
            .find(|(name, _)| QUERY.iter().any(|set| name.eq_ignore_ascii_case(set)))
        {
            return Err(Refused(format!("{name} is set by signing, and the URL has one")).into());
        }
        let mut settings = SigningSettings::default();
        settings.signature_location = SignatureLocation::QueryParams;
        settings.expires_in = Some(expires);
        let size = size.map(|size| size.to_string());
        let body = match self.service == S3 {
            true => SignableBody::UnsignedPayload,
            false => SignableBody::Bytes(&[]),
        };
        let signable = SignableRequest::new(
            method,
            url.as_str(),
            size.iter().map(|size| ("content-length", size.as_str())),
            body,
        )
        .context("the URL cannot be signed for AWS")?;
        let signed = self.signature(signable, None, settings, at)?;
        url.query_pairs_mut().extend_pairs(signed.params());
        Ok(url.into())
    }

    fn signature(
        &self,
        signable: SignableRequest<'_>,
        token: Option<String>,
        mut settings: SigningSettings,
        at: SystemTime,
    ) -> Result<SigningInstructions> {
        for (what, value) in [("region", &self.region), ("service", &self.service)] {
            let named =
                |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
            if value.is_empty() || !value.bytes().all(named) {
                bail!("{value:?} is not an AWS {what}");
            }
        }
        let identity = Credentials::new(
            self.key_id.trim(),
            self.secret_key.trim(),
            token,
            None,
            "service",
        )
        .into();
        if self.service == S3 {
            settings.percent_encoding_mode = PercentEncodingMode::Single;
            settings.uri_path_normalization_mode = UriPathNormalizationMode::Disabled;
        }
        let params = v4::SigningParams::builder()
            .identity(&identity)
            .region(&self.region)
            .name(&self.service)
            .time(at)
            .settings(settings)
            .build()?
            .into();
        let (signed, _) = http_request::sign(signable, &params)
            .context("AWS's signature cannot be made")?
            .into_parts();
        Ok(signed)
    }

    /// `url` as it is signed and sent. S3 checks a path with every byte outside
    /// RFC 3986's unreserved set encoded, `(` and `+` included.
    fn address(&self, url: &str) -> Result<Url> {
        let mut url = Url::parse(url)?;
        if self.service != S3 {
            return Ok(url);
        }
        let mut path = String::with_capacity(url.path().len());
        let mut rest = url.path().as_bytes();
        while let [byte, after @ ..] = rest {
            rest = after;
            match (byte, after) {
                (b'%', [high, low, after @ ..])
                    if high.is_ascii_hexdigit() && low.is_ascii_hexdigit() =>
                {
                    path.push('%');
                    path.push(high.to_ascii_uppercase().into());
                    path.push(low.to_ascii_uppercase().into());
                    rest = after;
                }
                (b'/' | b'-' | b'_' | b'.' | b'~', _) => path.push((*byte).into()),
                _ if byte.is_ascii_alphanumeric() => path.push((*byte).into()),
                _ => write!(path, "%{byte:02X}")?,
            }
        }
        url.set_path(&path);
        Ok(url)
    }
}
