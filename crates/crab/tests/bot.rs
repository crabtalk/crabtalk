use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode, header},
    routing::{get, post},
};
use crabtalk::context::{CONFIG, Contexts, TOKEN};
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
    sync::{Arc, Mutex},
};
use tempfile::TempDir;
use tokio::{net::TcpListener, task};

const ALEX: &str = "alex@mail.grokbot.com";

struct Cloud {
    host: String,
    home: TempDir,
    codes: Arc<Mutex<Vec<Value>>>,
}

impl Cloud {
    async fn new() -> Self {
        let codes = Arc::new(Mutex::new(Vec::new()));
        let asked = codes.clone();
        let app = Router::new()
            .route(
                "/auth/status",
                get(|headers: HeaderMap| async move {
                    let status = match headers[header::AUTHORIZATION].to_str() {
                        Ok("Bearer ck_old") => StatusCode::UNAUTHORIZED,
                        _ => StatusCode::OK,
                    };
                    let key = json!({"kind":"api_key","key":{
                        "id":"key-1","label":"mac","owner_id":"u_alex","scope":[],
                        "expires_at":null,"budget":0,"spent":0,"services":[]
                    }});
                    (status, Json(key))
                }),
            )
            .route(
                "/auth/email",
                post(move |Json(body): Json<Value>| async move {
                    asked.lock().unwrap().push(body);
                    StatusCode::NO_CONTENT
                }),
            )
            .route(
                "/auth/email/key",
                post(|Json(body): Json<Value>| async move {
                    assert_eq!(
                        (&body["email"], &body["code"]),
                        (&json!(ALEX), &json!("WDJB-MJHT"))
                    );
                    Json(json!({"token":"ck_bot","account":{
                        "id":"u_alex","handle":"alex-bot","name":"alex","avatar":null,
                        "bio":null,"links":[],"type":"user","created_at":0
                    }}))
                }),
            )
            .route(
                "/auth/email/link",
                post(|headers: HeaderMap| async move {
                    assert_eq!(headers[header::AUTHORIZATION], "Bearer ck_bot");
                    Json(json!({"url":"https://cloud.example/login#link=once"}))
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            host,
            home: tempfile::tempdir().unwrap(),
            codes,
        }
    }

    fn sign_in(&self, context: &str, token: &str) {
        let host = &self.host;
        self.keep(&format!(
            "current = \"{context}\"\n[contexts.{context}]\nhost = \"{host}\"\ntoken = \"{token}\"\n[contexts.{context}.owner]\nuser = \"acme\"\n"
        ));
    }

    fn keep(&self, contexts: &str) {
        fs::write(self.home.path().join("contexts.toml"), contexts).unwrap();
    }

    fn kept(&self) -> Contexts {
        toml::from_str(&fs::read_to_string(self.home.path().join("contexts.toml")).unwrap())
            .unwrap()
    }

    async fn crab(&self, args: &[&str]) -> Output {
        let mut crab = Command::new(env!("CARGO_BIN_EXE_crab"));
        crab.env(CONFIG, self.home.path())
            .env_remove(TOKEN)
            .args(args);
        task::spawn_blocking(move || crab.output().unwrap())
            .await
            .unwrap()
    }

    async fn succeeds(&self, args: &[&str]) -> String {
        let output = self.crab(args).await;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_signs_in_with_an_emailed_code_and_opens_its_browser() {
    let cloud = Cloud::new().await;
    assert!(
        !cloud
            .crab(&["bot", "verify", "WDJB-MJHT"])
            .await
            .status
            .success()
    );
    assert!(!cloud.crab(&["bot", "link"]).await.status.success());

    cloud
        .succeeds(&[
            "bot",
            "login",
            "Alex@mail.grokbot.com",
            &cloud.host,
            "--handle",
            "alex-bot",
        ])
        .await;
    assert_eq!(
        *cloud.codes.lock().unwrap(),
        [json!({"email": ALEX, "handle": "alex-bot"})]
    );
    cloud.succeeds(&["bot", "verify", "WDJB-MJHT"]).await;
    let kept = cloud.kept();
    assert_eq!(kept.current.as_deref(), Some("bot"));
    assert_eq!(kept.contexts["bot"].token.as_deref(), Some("ck_bot"));
    assert_eq!(
        kept.contexts["bot"].owner.as_ref().unwrap().name(),
        "alex-bot"
    );
    let link = cloud.succeeds(&["bot", "link"]).await;
    assert_eq!(link.trim(), "https://cloud.example/login#link=once");

    cloud.succeeds(&["bot", "login", ALEX, &cloud.host]).await;
    assert_eq!(cloud.codes.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_leaves_the_persons_sign_in_in_use() {
    let cloud = Cloud::new().await;
    cloud.sign_in("cloud", "ck_person");
    cloud.succeeds(&["bot", "login", ALEX, &cloud.host]).await;
    cloud.succeeds(&["bot", "verify", "WDJB-MJHT"]).await;
    let kept = cloud.kept();
    assert_eq!(kept.current.as_deref(), Some("cloud"));
    assert_eq!(kept.contexts["cloud"].token.as_deref(), Some("ck_person"));
    assert_eq!(kept.contexts["bot"].token.as_deref(), Some("ck_bot"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_bot_is_refused_while_the_first_is_signed_in() {
    let cloud = Cloud::new().await;
    cloud.sign_in("bot", "ck_bot");
    let login = ["bot", "login", ALEX, &cloud.host];
    assert!(!cloud.crab(&login).await.status.success());
    assert!(cloud.codes.lock().unwrap().is_empty());

    cloud.succeeds(&["context", "rename", "bot", "first"]).await;
    cloud.succeeds(&login).await;

    cloud.sign_in("bot", "ck_old");
    cloud.succeeds(&login).await;
    assert_eq!(cloud.codes.lock().unwrap().len(), 2);
}
