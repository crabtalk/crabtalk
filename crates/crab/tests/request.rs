use axum::{Json, Router, routing::get};
use crabtalk::context::{CONFIG, TOKEN};
use serde_json::{Value, json};
use std::{fs, process::Command};
use tokio::{net::TcpListener, task};

#[tokio::test(flavor = "multi_thread")]
async fn a_deploy_that_did_not_go_live_ends_its_request_in_an_error() {
    let request = json!({
        "code": "WDJB-MJHT", "url": "https://acme.test/deploy/WDJB-MJHT",
        "kind": "deploy", "status": "failed", "account": null, "context": "",
        "created_at": 0, "expires_at": 1800,
        "results": {"notes": {
            "failure": "it breaks a caller", "explain": null,
            "breaks": [{
                "broken": "tool open: gone",
                "by": [{"source": "app", "caller": "Shop", "last": "2027-01-01"}]
            }]
        }}
    });
    let answer = request.clone();
    let router = Router::new().route(
        "/requests/{code}",
        get(move || async move { Json(answer.clone()) }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let home = tempfile::tempdir().unwrap();
    fs::write(
        home.path().join("contexts.toml"),
        format!(
            "current = \"cloud\"\n[contexts.cloud]\nhost = \"{host}\"\ntoken = \"ck\"\n[contexts.cloud.owner]\nuser = \"ada\"\n"
        ),
    )
    .unwrap();
    let mut crab = Command::new(env!("CARGO_BIN_EXE_crab"));
    crab.env(CONFIG, home.path())
        .env_remove(TOKEN)
        .args(["request", "WDJB-MJHT", "--wait"]);
    let output = task::spawn_blocking(move || crab.output().unwrap())
        .await
        .unwrap();
    assert!(!output.status.success());
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("it breaks a caller"), "{said}");
    let printed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(printed["status"], "failed");
    assert_eq!(printed["results"], request["results"]);
    server.abort();
}
