use axum::{
    Json, Router,
    extract::Path,
    http::StatusCode,
    routing::{get, post},
};
use crabtalk::context::{CONFIG, Context, Contexts, HOST, NODE, TOKEN};
use crabtalk_sdk::client::Owner;
use serde_json::json;
use std::{
    collections::HashMap,
    path::Path as FilePath,
    process::{Command, Output},
};
use tokio::{net::TcpListener, task};

fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: HashMap<String, String> = pairs
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    move |key| map.get(key).cloned()
}

fn named() -> Contexts {
    let mut contexts = Contexts::default();
    contexts.contexts.insert(
        "staging".into(),
        Context {
            host: "https://staging.example".into(),
            token: Some("ck_staging".into()),
            account_id: None,
            owner: Some(Owner::Org("acme".into())),
        },
    );
    contexts.current = Some("staging".into());
    contexts
}

#[test]
fn a_named_context_wins_over_the_environment() {
    let context = named()
        .get_from(Some("staging"), env(&[(TOKEN, "ck_ci")]))
        .unwrap();
    assert_eq!(context.host, "https://staging.example");
    assert_eq!(context.token.as_deref(), Some("ck_staging"));
}

#[test]
fn a_chosen_local_node_wins_over_the_environment() {
    let mut contexts = named();
    contexts.contexts.insert(
        "lab".into(),
        Context {
            host: "http://lab.local:7777".into(),
            token: None,
            account_id: None,
            owner: None,
        },
    );
    for local in [NODE, "lab"] {
        contexts.current = Some(local.into());
        let vars = || env(&[(TOKEN, "ck_ci")]);
        assert_eq!(contexts.chosen_from(None, vars()), Some(local));
        let context = contexts.get_from(None, vars()).unwrap();
        assert!(context.owner.is_none() && context.token.is_none());
    }
}

#[test]
fn with_nothing_chosen_a_token_is_the_context_in_use() {
    let contexts = Contexts::default();
    let vars = || env(&[(TOKEN, "ck_ci")]);
    assert_eq!(contexts.chosen_from(None, vars()), None);
    assert_eq!(contexts.chosen_from(None, env(&[])), Some(NODE));
}

#[test]
fn an_image_owner_is_the_contexts_own_account_or_an_org() {
    let context = Context {
        host: "https://api.crabtalk.ai".into(),
        token: Some("session".into()),
        account_id: Some("u_ada".into()),
        owner: Some(Owner::User("ada".into())),
    };
    assert!(matches!(context.account("ada"), Owner::User(handle) if handle == "ada"));
    assert!(matches!(context.account("u_ada"), Owner::User(handle) if handle == "ada"));
    assert!(matches!(context.account("crabtalk"), Owner::Org(org) if org == "crabtalk"));
}

#[test]
fn with_no_context_in_use_the_local_node_is_and_cloud_explains() {
    let contexts = Contexts::default();
    let node = contexts.get_from(None, env(&[])).unwrap();
    assert!(node.owner.is_none() && node.token.is_none());
    if std::env::var(TOKEN).is_err() {
        assert_eq!(
            contexts.cloud(None).unwrap().base,
            "https://api.crabtalk.ai"
        );
    }
}

#[test]
fn a_renamed_context_stays_in_use() {
    let mut contexts = named();
    contexts.rename("staging", "prod").unwrap();
    assert_eq!(contexts.current.as_deref(), Some("prod"));
    assert_eq!(
        contexts.get_from(None, env(&[])).unwrap().host,
        "https://staging.example"
    );
    assert!(contexts.rename("staging", "other").is_err());
    contexts
        .contexts
        .insert("dev".into(), contexts.contexts["prod"].clone());
    assert!(contexts.rename("prod", "dev").is_err());
}

#[test]
fn the_built_in_context_cannot_be_added_renamed_or_removed() {
    let mut contexts = named();
    let local = contexts.contexts["staging"].clone();
    assert!(contexts.insert(NODE, local).is_err());
    assert!(contexts.rename("staging", NODE).is_err());
    assert!(contexts.rename(NODE, "local").is_err());
    assert!(contexts.remove(NODE).is_err());
}

async fn cloud() -> String {
    let app = Router::new()
        .route(
            "/auth/status",
            get(|| async {
                Json(json!({"kind":"api_key","key":{
                    "id":"key-1","label":"ci","owner_id":"u_ada","scope":[],
                    "expires_at":null,"budget":0,"spent":0,"services":[]
                }}))
            }),
        )
        .route(
            "/users/u_ada",
            get(|| async {
                Json(json!({
                    "id":"u_ada","handle":"ada","name":"Ada","avatar":null,
                    "bio":null,"links":[],"type":"user","created_at":0
                }))
            }),
        )
        .route(
            "/services/{owner}",
            get(|Path(owner): Path<String>| async move {
                match owner.as_str() {
                    "ada" | "acme" => (StatusCode::OK, Json(json!([]))),
                    _ => (
                        StatusCode::NOT_FOUND,
                        Json(json!({"error":"no such account"})),
                    ),
                }
            }),
        )
        .route(
            "/services/{owner}/{name}/stop",
            post(|Path((owner, _)): Path<(String, String)>| async move {
                match owner.as_str() {
                    "acme" => StatusCode::NO_CONTENT,
                    _ => StatusCode::NOT_FOUND,
                }
            }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    host
}

async fn crab(home: &FilePath, dir: &FilePath, args: &[&str], token: Option<&str>) -> Output {
    let mut crab = Command::new(env!("CARGO_BIN_EXE_crab"));
    crab.args(args)
        .current_dir(dir)
        .env(CONFIG, home)
        .env_remove(HOST)
        .env_remove(TOKEN);
    if let Some(host) = token {
        crab.env(HOST, host).env(TOKEN, "ck_ci");
    }
    task::spawn_blocking(move || crab.output().unwrap())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_context_added_with_a_key_acts_for_the_person_whose_key_it_is() {
    let host = cloud().await;
    let home = tempfile::tempdir().unwrap();
    let args = ["context", "add", "cloud", &host, "--token", "ck_secret"];
    let output = crab(home.path(), home.path(), &args, None).await;
    assert!(output.status.success(), "{output:?}");
    let file = home.path().join("contexts.toml");
    let kept: Contexts = toml::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let kept = &kept.contexts["cloud"];
    assert!(matches!(&kept.owner, Some(Owner::User(handle)) if handle == "ada"));
    assert_eq!(kept.account_id.as_deref(), Some("u_ada"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_in_the_environment_needs_nothing_beside_it() {
    let host = cloud().await;
    let home = tempfile::tempdir().unwrap();
    for (args, found) in [
        (vec!["ls"], true),
        (vec!["ls", "acme"], true),
        (vec!["ls", "missing"], false),
    ] {
        let output = crab(home.path(), home.path(), &args, Some(&host)).await;
        assert_eq!(output.status.success(), found, "{args:?}: {output:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_names_the_account_its_service_is_stopped_and_deleted_in() {
    let host = cloud().await;
    let home = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("crab.toml"),
        "[image]\nname = \"acme/notes:1.0.0\"\n",
    )
    .unwrap();
    let output = crab(home.path(), dir.path(), &["stop"], Some(&host)).await;
    assert!(output.status.success(), "{output:?}");
    let refused = crab(home.path(), dir.path(), &["rm", "--yes"], Some(&host)).await;
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("acme/notes"));
}
