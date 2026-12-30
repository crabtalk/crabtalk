use axum::{Json, Router, routing::post};
use crabtalk::context::{CONFIG, TOKEN};
use serde_json::{Value, json};
use std::{
    fs,
    process::Command,
    sync::{Arc, Mutex},
};
use tokio::{net::TcpListener, task};

#[tokio::test(flavor = "multi_thread")]
async fn a_key_asks_for_a_permission_with_and_without_a_reason() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let router = Router::new().route(
        "/requests",
        post({
            let asked = asked.clone();
            move |Json(body): Json<Value>| async move {
                asked.lock().unwrap().push(body["context"].clone());
                Json(json!({
                    "code": "WDJB-MJHT", "url": "https://acme.test/grant/WDJB-MJHT",
                    "kind": "grant", "status": "pending", "account": null,
                    "context": body["context"], "created_at": 0, "expires_at": 1800
                }))
            }
        }),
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
    for reason in [&["--for", "read the logs"][..], &[]] {
        let mut crab = Command::new(env!("CARGO_BIN_EXE_crab"));
        crab.env(CONFIG, home.path())
            .env_remove(TOKEN)
            .args(["key", "ask", "--scope", "logs:read"])
            .args(reason);
        let output = task::spawn_blocking(move || crab.output().unwrap())
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{reason:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    server.abort();
    assert_eq!(*asked.lock().unwrap(), [json!("read the logs"), json!("")]);
}
