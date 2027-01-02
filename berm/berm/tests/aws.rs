//! Requests signed as AWS's own Signature Version 4 test suite signs them:
//! https://github.com/smithy-lang/smithy-rs/tree/main/aws/rust-runtime/aws-sigv4/aws-signing-test-suite

use berm::{
    Reach,
    syscall::{aws::Signer, http::Request},
};
use std::time::{Duration, SystemTime};

/// 2015-08-30T12:36:00Z, when the suite signs.
const AT: Duration = Duration::from_secs(1_440_938_160);

fn signer(service: &str) -> Signer {
    Signer {
        key_id: "AKIDEXAMPLE".into(),
        secret_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
        region: "us-east-1".into(),
        service: service.into(),
    }
}

fn request(method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Request {
    Request {
        service: "local/mail".into(),
        chain: 1,
        span: 0,
        rotation: None,
        method: method.into(),
        url: format!("https://example.amazonaws.com{path}"),
        host: "example.amazonaws.com".into(),
        reach: Reach::Named,
        headers: headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        body: body.to_vec(),
        timeout: None,
        limit: None,
    }
}

fn header<'a>(request: &'a Request, name: &str) -> Vec<&'a str> {
    request
        .headers
        .iter()
        .filter(|(held, _)| held.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .collect()
}

#[test]
fn a_post_is_signed_as_the_suite_signs_it() {
    let mut post = request(
        "POST",
        "/",
        &[
            ("Content-Type", "application/x-www-form-urlencoded"),
            ("Content-Length", "13"),
            ("Authorization", "Bearer mine"),
            ("X-Amz-Date", "20200101T000000Z"),
        ],
        b"Param1=value1",
    );
    signer("service")
        .sign(&mut post, SystemTime::UNIX_EPOCH + AT)
        .unwrap();
    assert_eq!(
        header(&post, "authorization"),
        [
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, \
             SignedHeaders=content-length;content-type;host;x-amz-content-sha256;x-amz-date, \
             Signature=d3875051da38690788ef43de4db0d8f280229d82040bfac253562e56c3f20e0b"
        ]
    );
    assert_eq!(header(&post, "x-amz-date"), ["20150830T123600Z"]);
}

#[test]
fn a_temporary_keys_token_is_signed_and_sent_once() {
    let mut get = request("GET", "/", &[("x-amz-security-token", "t0ken")], b"");
    signer("sqs")
        .sign(&mut get, SystemTime::UNIX_EPOCH + AT)
        .unwrap();
    assert_eq!(header(&get, "X-Amz-Security-Token"), ["t0ken"]);
    assert!(header(&get, "authorization")[0].contains("x-amz-security-token"));
}

/// 2013-05-24T00:00:00Z, when S3's own example signs:
/// https://docs.aws.amazon.com/AmazonS3/latest/API/sigv4-query-string-auth.html
const S3_AT: Duration = Duration::from_secs(1_369_353_600);

fn bucket() -> Signer {
    Signer {
        key_id: "AKIAIOSFODNN7EXAMPLE".into(),
        secret_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
        region: "us-east-1".into(),
        service: "s3".into(),
    }
}

#[test]
fn a_url_is_signed_as_s3s_example_signs_it() {
    let signed = bucket()
        .sign_url(
            "GET",
            "https://examplebucket.s3.amazonaws.com/test.txt",
            None,
            Duration::from_secs(86_400),
            SystemTime::UNIX_EPOCH + S3_AT,
        )
        .unwrap();
    assert!(
        signed.ends_with(
            "&X-Amz-Signature=aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404"
        ),
        "{signed}"
    );
}

#[test]
fn an_uploads_size_is_signed_and_its_name_encoded() {
    let signed = bucket()
        .sign_url(
            "PUT",
            "https://examplebucket.s3.amazonaws.com/report (1).pdf",
            Some(1_234),
            Duration::from_secs(300),
            SystemTime::UNIX_EPOCH + S3_AT,
        )
        .unwrap();
    assert!(
        signed.starts_with("https://examplebucket.s3.amazonaws.com/report%20%281%29.pdf?"),
        "{signed}"
    );
    assert!(
        signed.ends_with(
            "&X-Amz-Signature=1b1524f091c14017fdd7b9446efa21164ec7ca556045bb033717560e57e2ab73"
        ),
        "{signed}"
    );
}

#[test]
fn a_url_that_sets_its_own_expiry_is_refused() {
    let refused = bucket().sign_url(
        "GET",
        "https://examplebucket.s3.amazonaws.com/test.txt?x-amz-expires=604800",
        None,
        Duration::from_secs(300),
        SystemTime::UNIX_EPOCH + S3_AT,
    );
    assert!(refused.is_err());
}
