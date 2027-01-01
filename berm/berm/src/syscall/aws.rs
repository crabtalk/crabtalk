//! AWS Signature Version 4 on an outgoing request.

use crate::syscall::http::Request;
use anyhow::{Context, Result, bail};
use aws_credential_types::Credentials;
use aws_sigv4::{
    http_request::{
        self, PayloadChecksumKind, PercentEncodingMode, SignableBody, SignableRequest,
        SigningSettings, UriPathNormalizationMode,
    },
    sign::v4,
};
use std::time::SystemTime;

/// The service whose paths are signed as they are sent.
const S3: &str = "s3";
/// The token of temporary keys.
const TOKEN: &str = "x-amz-security-token";
/// What signing sets itself, whatever the service sent.
const SET: [&str; 3] = ["authorization", "x-amz-date", "x-amz-content-sha256"];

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
        for (what, value) in [("region", &self.region), ("service", &self.service)] {
            let named =
                |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
            if value.is_empty() || !value.bytes().all(named) {
                bail!("{value:?} is not an AWS {what}");
            }
        }
        let mut token = None;
        request.headers.retain_mut(|(name, value)| {
            if name.eq_ignore_ascii_case(TOKEN) {
                token = Some(std::mem::take(value));
                return false;
            }
            !SET.iter().any(|set| name.eq_ignore_ascii_case(set))
        });
        let identity = Credentials::new(
            self.key_id.trim(),
            self.secret_key.trim(),
            token,
            None,
            "service",
        )
        .into();
        let mut settings = SigningSettings::default();
        settings.payload_checksum_kind = PayloadChecksumKind::XAmzSha256;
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
        let (signed, _) = http_request::sign(signable, &params)
            .context("the request cannot be signed for AWS")?
            .into_parts();
        request.headers.extend(
            signed
                .headers()
                .map(|(name, value)| (name.to_owned(), value.to_owned())),
        );
        Ok(())
    }
}
