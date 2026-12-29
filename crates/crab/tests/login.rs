use axum::{
    Json, Router,
    http::StatusCode,
    routing::{get, post},
};
use crabtalk::context::{CONFIG, Contexts, TOKEN};
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
    sync::{Arc, Mutex},
};
use tokio::{net::TcpListener, task};

/// Run `crab auth login --key-name grok-bot`, then `then` once for each other of
/// `polls`, where the context `cloud` is kept and its credential
/// answers `status`: how each run ended, what they asked for and the contexts
/// they left. A run's poll is refused with its code, or answered a key at
/// `None`.
async fn login_again(
    then: &'static str,
    status: StatusCode,
    polls: &[Option<&'static str>],
) -> (Vec<Output>, Vec<Value>, Contexts) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let answer = Arc::new(Mutex::new(None));
    let app = Router::new()
        .route(
            "/auth/status",
            get(move || async move {
                let key = json!({"kind":"api_key","key":{
                    "id":"key-1","label":"grok-bot","owner_id":"u_acme","scope":[],
                    "expires_at":null,"budget":0,"spent":0,"services":[]
                }});
                (status, Json(key))
            }),
        )
        .route(
            "/requests/login",
            post({
                let asked = asked.clone();
                move |Json(body): Json<Value>| async move {
                    asked.lock().unwrap().push(body);
                    Json(json!({
                        "device_code":"device","user_code":"WDJB-MJHT",
                        "verification_uri":"https://cloud.example/device",
                        "verification_uri_complete":"https://cloud.example/device/WDJB-MJHT",
                        "expires_in":1800,"interval":0
                    }))
                }
            }),
        )
        .route(
            "/requests/login/token",
            post({
                let answer = answer.clone();
                move || async move {
                    let refused: Option<&str> = *answer.lock().unwrap();
                    match refused {
                        Some(code) => (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error":{"code":code,"message":code}})),
                        ),
                        None => (
                            StatusCode::OK,
                            Json(json!({"token":"ck_new","account":{
                                "id":"u_acme","handle":"acme","name":"Acme","avatar":null,
                                "bio":null,"links":[],"type":"user","created_at":0
                            }})),
                        ),
                    }
                }
            }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let home = tempfile::tempdir().unwrap();
    fs::write(
        home.path().join("contexts.toml"),
        format!(
            "[contexts.cloud]\nhost = \"{host}\"\ntoken = \"ck_old\"\n[contexts.cloud.owner]\nuser = \"acme\"\n"
        ),
    )
    .unwrap();
    let mut outputs = Vec::new();
    for (run, poll) in polls.iter().enumerate() {
        *answer.lock().unwrap() = *poll;
        let mut crab = Command::new(env!("CARGO_BIN_EXE_crab"));
        crab.env(CONFIG, home.path()).env_remove(TOKEN);
        if run == 0 {
            crab.args(["auth", "login", &host, "--key-name", "grok-bot"]);
        } else if then == "login" {
            crab.args(["auth", then, &host]);
        } else {
            crab.args(["auth", then]);
        }
        outputs.push(
            task::spawn_blocking(move || crab.output().unwrap())
                .await
                .unwrap(),
        );
    }
    server.abort();
    let asked = asked.lock().unwrap().clone();
    let kept = fs::read_to_string(home.path().join("contexts.toml")).unwrap();
    (outputs, asked, toml::from_str(&kept).unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_computer_already_signed_in_keeps_its_key_and_uses_it() {
    let (outputs, asked, kept) = login_again("login", StatusCode::OK, &[None]).await;
    assert!(outputs[0].status.success());
    assert!(asked.is_empty());
    assert_eq!(kept.current.as_deref(), Some("cloud"));
    assert_eq!(kept.contexts["cloud"].token.as_deref(), Some("ck_old"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_is_asked_for_once_and_finished_by_a_later_run() {
    let pending = Some("authorization_pending");
    let (outputs, asked, kept) =
        login_again("login", StatusCode::UNAUTHORIZED, &[pending, pending, None]).await;
    for output in &outputs {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(asked, [json!({"client_name":"grok-bot"})]);
    let link = String::from_utf8_lossy(&outputs[0].stdout);
    assert_eq!(link.trim(), "https://cloud.example/device/WDJB-MJHT");
    assert_eq!(outputs[1].stdout, outputs[0].stdout);
    assert_eq!(kept.contexts["cloud"].token.as_deref(), Some("ck_new"));
    assert!(kept.pending.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_sign_in_is_asked_for_again_under_its_name() {
    let (outputs, asked, kept) = login_again(
        "login",
        StatusCode::UNAUTHORIZED,
        &[None, Some("expired_token")],
    )
    .await;
    assert!(outputs[1].status.success());
    assert_eq!(asked, vec![json!({"client_name":"grok-bot"}); 2]);
    assert!(kept.pending.contains_key("cloud"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declined_sign_in_fails_and_is_forgotten() {
    let (outputs, asked, kept) = login_again(
        "login",
        StatusCode::UNAUTHORIZED,
        &[None, Some("access_denied")],
    )
    .await;
    assert!(!outputs[1].status.success());
    assert_eq!(asked.len(), 1);
    assert!(kept.pending.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn status_fails_until_a_sign_in_is_approved_and_then_keeps_its_key() {
    let pending = Some("authorization_pending");
    let (outputs, asked, kept) =
        login_again("status", StatusCode::UNAUTHORIZED, &[None, pending]).await;
    assert!(!outputs[1].status.success());
    assert_eq!(asked.len(), 1);
    assert!(kept.pending.contains_key("cloud"));
    let (_, asked, kept) =
        login_again("status", StatusCode::UNAUTHORIZED, &[None, pending, None]).await;
    assert_eq!(asked.len(), 1);
    assert_eq!(kept.contexts["cloud"].token.as_deref(), Some("ck_new"));
    assert!(kept.pending.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn status_forgets_a_sign_in_that_expired_or_was_declined() {
    for refused in ["expired_token", "access_denied"] {
        let (outputs, _, kept) =
            login_again("status", StatusCode::UNAUTHORIZED, &[None, Some(refused)]).await;
        assert!(!outputs[1].status.success());
        assert!(kept.pending.is_empty());
    }
}
