use axum::{
    Json, Router,
    extract::Path,
    routing::{get, put},
};
use crabtalk::context::{CONFIG, TOKEN};
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
    sync::{Arc, Mutex},
};
use tokio::{net::TcpListener, task};

fn site() -> Value {
    json!({
        "id": "3603", "owner_id": "o_acme", "name": "acme.com",
        "origins": ["https://acme.com", "http://localhost:5173"],
        "issuers": [{"issuer": "https://accounts.google.com", "audience": "web"}],
        "services": ["acme/analytics", "acme/search"],
        "mcp": true, "created_at": 0
    })
}

/// Run `crab site` with `args` as `ada`, where only the org `acme` has a website:
/// how it ended, and each replacement sent.
async fn run(args: &[&str]) -> (Output, Vec<Value>) {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let router = Router::new()
        .route("/user/apps", get(|| async { Json(json!([])) }))
        .route("/orgs/acme/apps", get(|| async { Json(json!([site()])) }))
        .route(
            "/orgs/acme/apps/{id}",
            put({
                let sent = sent.clone();
                move |Path(id): Path<String>, Json(body): Json<Value>| async move {
                    let mut app = body.clone();
                    app["id"] = json!(id);
                    app["owner_id"] = json!("o_acme");
                    app["created_at"] = json!(0);
                    sent.lock().unwrap().push(body);
                    Json(app)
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
    let mut crab = Command::new(env!("CARGO_BIN_EXE_crab"));
    crab.env(CONFIG, home.path())
        .env_remove(TOKEN)
        .arg("site")
        .args(args);
    let output = task::spawn_blocking(move || crab.output().unwrap())
        .await
        .unwrap();
    server.abort();
    let sent = sent.lock().unwrap().clone();
    (output, sent)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_is_granted_and_revoked_with_the_rest_of_the_website_kept() {
    let with = |services: Value| {
        let mut app = site();
        let fields = app.as_object_mut().unwrap();
        for field in ["id", "owner_id", "created_at"] {
            fields.remove(field);
        }
        fields["services"] = services;
        app
    };
    for (args, sent) in [
        (
            &["grant", "acme.com", "acme/inspector", "--org", "acme"][..],
            vec![with(json!([
                "acme/analytics",
                "acme/search",
                "acme/inspector"
            ]))],
        ),
        (&["--org", "acme", "grant", "3603", "acme/search"], vec![]),
        (
            &[
                "revoke",
                "acme.com",
                "acme/search",
                "--org",
                "acme",
                "--yes",
            ],
            vec![with(json!(["acme/analytics"]))],
        ),
        (
            &[
                "update",
                "acme.com",
                "--org",
                "acme",
                "--origin",
                "https://acme.com",
                "--service",
                "acme/search",
            ],
            vec![json!({
                "name": "acme.com", "origins": ["https://acme.com"], "issuers": [],
                "services": ["acme/search"], "mcp": false
            })],
        ),
    ] {
        let (output, replaced) = run(args).await;
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(replaced, sent, "{args:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_replaced_when_the_website_or_the_service_is_not_there() {
    for args in [
        &["grant", "acme.com", "acme/inspector"][..],
        &["grant", "other", "acme/inspector", "--org", "acme"],
        &[
            "revoke",
            "acme.com",
            "acme/inspector",
            "--org",
            "acme",
            "--yes",
        ],
        &["revoke", "acme.com", "acme/search", "--org", "acme"],
    ] {
        let (output, replaced) = run(args).await;
        assert!(!output.status.success(), "{args:?}");
        assert_eq!(replaced, Vec::<Value>::new(), "{args:?}");
    }
}
