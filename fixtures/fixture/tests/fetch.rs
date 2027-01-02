//! `{secret:NAME}` in a fetch's headers and body, substituted by the host.

use anyhow::Result;
use berm_api::Output;
use berm_build::fixture;
use berm_host::test::TestHost;

const URL: &str = "http://127.0.0.1/token";

async fn deployed() -> Result<TestHost> {
    let host = TestHost::open(0).await?;
    host.deploy("fixture", &fixture::image("berm-fixture")?)
        .await?;
    host.arrange("POST", URL, 200, "ok");
    Ok(host)
}

#[tokio::test]
async fn a_secret_in_the_body_is_substituted() -> Result<()> {
    let host = deployed().await?;
    host.grant("fixture", "fixture", "127.0.0.1", "s3cret");
    let ran = host
        .call(
            "fixture",
            "fetch",
            format!(r#"{{"url":"{URL}","header":"Authorization: Bearer {{secret:fixture}}","body":"a=1&secret={{secret:fixture}}&b=2"}}"#)
                .as_bytes(),
        )
        .await?;
    assert!(matches!(ran.result, Output::Done(_)), "{:?}", ran.result);
    let sent = host.fetched();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].body, b"a=1&secret=s3cret&b=2");
    assert_eq!(
        sent[0].headers,
        vec![("Authorization".to_owned(), "Bearer s3cret".to_owned())]
    );
    Ok(())
}

#[tokio::test]
async fn a_body_secret_nobody_granted_sends_nothing() -> Result<()> {
    let host = deployed().await?;
    let ran = host
        .call(
            "fixture",
            "fetch",
            format!(r#"{{"url":"{URL}","body":"secret={{secret:fixture}}"}}"#).as_bytes(),
        )
        .await?;
    let Output::Failed(failure) = ran.result else {
        panic!("an ungranted secret is refused");
    };
    assert!(failure.contains("no secret"), "{failure}");
    assert!(host.fetched().is_empty());
    Ok(())
}

#[tokio::test]
async fn a_body_secret_the_manifest_does_not_declare_sends_nothing() -> Result<()> {
    let host = deployed().await?;
    host.grant("fixture", "other", "127.0.0.1", "s3cret");
    let ran = host
        .call(
            "fixture",
            "fetch",
            format!(r#"{{"url":"{URL}","body":"secret={{secret:other}}"}}"#).as_bytes(),
        )
        .await?;
    let Output::Failed(failure) = ran.result else {
        panic!("an undeclared secret is refused");
    };
    assert!(failure.contains("does not declare"), "{failure}");
    assert!(host.fetched().is_empty());
    Ok(())
}

#[tokio::test]
async fn a_host_is_the_one_the_url_reaches() -> Result<()> {
    let host = deployed().await?;
    let ran = host
        .call(
            "fixture",
            "fetch",
            br#"{"url":"http://evil.test\\@127.0.0.1/token"}"#,
        )
        .await?;
    let Output::Failed(failure) = ran.result else {
        panic!("a backslash ends the authority, so the host is evil.test");
    };
    assert!(failure.contains("does not declare evil.test"), "{failure}");
    assert!(host.fetched().is_empty());
    Ok(())
}

#[tokio::test]
async fn an_address_is_read_in_its_canonical_form() -> Result<()> {
    let host = deployed().await?;
    host.arrange("GET", URL, 200, "ok");
    let ran = host
        .call("fixture", "fetch", br#"{"url":"http://2130706433/token"}"#)
        .await?;
    assert!(matches!(ran.result, Output::Done(_)), "{:?}", ran.result);
    let sent = host.fetched();
    assert_eq!(
        (sent[0].host.as_str(), sent[0].url.as_str()),
        ("127.0.0.1", URL)
    );
    Ok(())
}

#[tokio::test]
async fn an_optional_secret_once_granted_is_substituted() -> Result<()> {
    let host = deployed().await?;
    host.grant("fixture", "spare", "127.0.0.1", "t0ken");
    host.arrange("GET", URL, 200, "ok");
    let ran = host
        .call(
            "fixture",
            "fetch",
            format!(r#"{{"url":"{URL}","header":"Authorization: Bearer {{secret:spare}}"}}"#)
                .as_bytes(),
        )
        .await?;
    assert!(matches!(ran.result, Output::Done(_)), "{:?}", ran.result);
    assert_eq!(
        host.fetched()[0].headers,
        vec![("Authorization".to_owned(), "Bearer t0ken".to_owned())]
    );
    Ok(())
}

#[tokio::test]
async fn a_header_naming_an_unset_optional_secret_is_left_off() -> Result<()> {
    let host = deployed().await?;
    host.arrange("GET", URL, 200, "ok");
    let ran = host
        .call(
            "fixture",
            "fetch",
            format!(r#"{{"url":"{URL}","header":"Authorization: Bearer {{secret:spare}}"}}"#)
                .as_bytes(),
        )
        .await?;
    assert!(matches!(ran.result, Output::Done(_)), "{:?}", ran.result);
    let sent = host.fetched();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].headers.is_empty(), "{:?}", sent[0].headers);
    Ok(())
}

#[tokio::test]
async fn a_body_naming_an_unset_optional_secret_sends_nothing() -> Result<()> {
    let host = deployed().await?;
    let ran = host
        .call(
            "fixture",
            "fetch",
            format!(r#"{{"url":"{URL}","body":"token={{secret:spare}}"}}"#).as_bytes(),
        )
        .await?;
    let Output::Failed(failure) = ran.result else {
        panic!("an unset optional secret in a body is refused");
    };
    assert!(failure.contains("no secret"), "{failure}");
    assert!(host.fetched().is_empty());
    Ok(())
}

#[tokio::test]
async fn a_stored_grant_cannot_bypass_manifest_destinations() -> Result<()> {
    let host = deployed().await?;
    host.grant("fixture", "hostless", "127.0.0.1", "s3cret");
    let ran = host
        .call(
            "fixture",
            "fetch",
            format!(r#"{{"url":"{URL}","body":"token={{secret:hostless}}"}}"#).as_bytes(),
        )
        .await?;
    assert!(matches!(ran.result, Output::Failed(_)), "{:?}", ran.result);
    assert!(host.fetched().is_empty());
    Ok(())
}

const SIGNED: &str = r#"{"urls":["http://127.0.0.1/token"],"body":"{secret:fixture}","header":"X-Key: {secret:fixture}","aws":true}"#;

#[tokio::test]
async fn a_request_signed_for_aws_carries_its_signature_and_never_the_key() -> Result<()> {
    let host = deployed().await?;
    host.grant("fixture", "fixture", "127.0.0.1", "AKIDEXAMPLE");
    host.grant("fixture", "spare", "127.0.0.1", "s3cret");
    let ran = host
        .call("fixture", "http_batch_probe", SIGNED.as_bytes())
        .await?;
    assert!(matches!(ran.result, Output::Done(_)), "{:?}", ran.result);
    let sent = host.fetched();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].body, b"{secret:fixture}");
    let signature = sent[0]
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .map(|(_, value)| value.as_str())
        .unwrap();
    assert!(
        signature.starts_with("AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/"),
        "{signature}"
    );
    assert!(
        signature.contains("/us-east-1/ses/aws4_request"),
        "{signature}"
    );
    assert!(
        signature.contains("x-key"),
        "the service's own headers are signed: {signature}"
    );
    assert!(!format!("{:?}", sent[0]).contains("s3cret"));
    Ok(())
}

#[tokio::test]
async fn a_request_for_aws_without_its_key_sends_nothing() -> Result<()> {
    let host = deployed().await?;
    host.grant("fixture", "fixture", "127.0.0.1", "AKIDEXAMPLE");
    let ran = host
        .call("fixture", "http_batch_probe", SIGNED.as_bytes())
        .await?;
    assert!(
        matches!(&ran.result, Output::Done(statuses) if statuses == "[0]"),
        "{:?}",
        ran.result
    );
    assert!(host.fetched().is_empty());
    Ok(())
}

/// A deployment whose bucket key is granted, and what `sign_url_probe` answers.
async fn signed(url: &str, key_id: &str, seconds: u64) -> Result<Output> {
    let host = deployed().await?;
    host.grant("fixture", "bucket_id", "127.0.0.1", "AKIDEXAMPLE");
    host.grant("fixture", "bucket_key", "127.0.0.1", "s3cret");
    let args = format!(r#"{{"url":"{url}","key_id":"{key_id}","seconds":{seconds}}}"#);
    let ran = host
        .call("fixture", "sign_url_probe", args.as_bytes())
        .await?;
    assert!(host.fetched().is_empty(), "signing sends nothing");
    Ok(ran.result)
}

#[tokio::test]
async fn a_signed_url_carries_its_signature_and_never_the_key() -> Result<()> {
    let Output::Done(url) = signed(URL, "bucket_id", 300).await? else {
        panic!("the URL is signed");
    };
    assert!(url.contains("X-Amz-Credential=AKIDEXAMPLE%2F"), "{url}");
    assert!(url.contains("X-Amz-Expires=300&"), "{url}");
    assert!(
        url.contains("X-Amz-SignedHeaders=content-length%3Bhost"),
        "{url}"
    );
    assert!(!url.contains("s3cret"), "{url}");
    Ok(())
}

#[tokio::test]
async fn a_masked_secret_is_never_shown_in_a_signed_url() -> Result<()> {
    let Output::Failed(failure) = signed(URL, "bucket_key", 300).await? else {
        panic!("a masked key ID is refused");
    };
    assert!(!failure.contains("s3cret"), "{failure}");
    Ok(())
}

#[tokio::test]
async fn a_url_is_signed_for_an_hour_at_most_and_a_declared_host_alone() -> Result<()> {
    for (url, seconds) in [(URL, 0), (URL, 3_601), ("http://evil.test/token", 300)] {
        let ran = signed(url, "bucket_id", seconds).await?;
        assert!(matches!(ran, Output::Failed(_)), "{ran:?}");
    }
    Ok(())
}
