use axum::{
    Json, Router,
    body::Bytes,
    http::{Method, StatusCode, Uri},
};
use clap::Parser;
use crabtalk::{
    cmd::{deploy::Deploy, remix::Remix},
    context::Context,
};
use crabtalk_sdk::{
    client::{Client, Owner},
    services::service::Overrides,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
#[derive(Parser)]
struct DeployCommand {
    #[command(flatten)]
    deploy: Deploy,
}
#[derive(Parser)]
struct RemixCommand {
    #[command(flatten)]
    remix: Remix,
}

#[test]
fn source_verbs_refuse_retired_flags() {
    assert!(
        DeployCommand::try_parse_from(["deploy", ".", "--registry", "localhost:5001"]).is_err()
    );
}

#[test]
fn overrides_preserve_omitted_settings_and_reject_internal_prices() {
    let mut previous = Overrides {
        public: Some(false),
        prices: BTreeMap::from([("echo".into(), 1000)]),
        text: None,
        schedules: None,
        vars: None,
    };
    previous.extend(&Overrides {
        public: None,
        prices: BTreeMap::from([("echo".into(), 0)]),
        text: None,
        schedules: None,
        vars: None,
    });
    let mut manifest:berm_api::Manifest=serde_json::from_value(json!({"abi_version":1,"public":true,"tools":[{"name":"echo","description":"Echo","public":true,"price":2000,"parameters":{}},{"name":"hidden","description":"Hidden","public":false,"parameters":{}}]})).unwrap();
    previous.apply(&mut manifest).unwrap();
    assert!(!manifest.public);
    assert_eq!(manifest.tools[0].price, None);
    previous.prices.insert("hidden".into(), 100);
    assert!(
        previous
            .apply(&mut manifest)
            .unwrap_err()
            .contains("outside callers")
    );
}

#[test]
fn a_remix_text_replaces_the_one_before_and_names_only_the_image_tools() {
    let text =
        |value: Value| -> Overrides { serde_json::from_value(json!({ "text": value })).unwrap() };
    let mut layer = text(
        json!({"readme":"# Acme docs","tools":{"echo":{"prompts":["How do I rotate a key?"]}}}),
    );
    layer.extend(&text(json!({"tools":{"echo":{"title":"Echo Acme"}}})));
    let manifest = || -> berm_api::Manifest {
        serde_json::from_value(json!({"abi_version":1,"public":true,"readme":"# Publisher","tools":[{"name":"echo","title":"Echo","description":"Echo","public":true,"prompts":["say hi"],"parameters":{}}]})).unwrap()
    };
    let mut remixed = manifest();
    layer.apply(&mut remixed).unwrap();
    assert_eq!(remixed.readme, "# Publisher");
    assert_eq!(remixed.tools[0].title.as_deref(), Some("Echo Acme"));
    assert_eq!(remixed.tools[0].prompts, ["say hi"]);
    for refused in [
        json!({"tools":{"missing":{"title":"Missing"}}}),
        json!({"tools":{"echo":{"prompts":["one","two","three","four"]}}}),
        json!({"tools":{"echo":{"title":"Ends in a period."}}}),
    ] {
        assert!(text(refused).apply(&mut manifest()).is_err());
    }
}

#[test]
fn a_batch_deploy_skips_a_service_that_sets_deploy_false() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("Cargo.toml"),
        "[workspace]\nmembers = [\"relay\"]\nresolver = \"3\"\n",
    )
    .unwrap();
    let dir = root.path().join("relay");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"relay\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[lib]\npath = \"lib.rs\"\ncrate-type = [\"cdylib\"]\n",
    )
    .unwrap();
    std::fs::write(dir.join("lib.rs"), "").unwrap();
    std::fs::write(
        dir.join("crab.toml"),
        "deploy = false\n[image]\nname = \"alice/relay\"\n",
    )
    .unwrap();
    let context = Context {
        host: "http://127.0.0.1:9".into(),
        token: None,
        account_id: None,
        owner: Some(Owner::User("alice".into())),
    };
    let error = DeployCommand::try_parse_from(["deploy", &root.path().display().to_string()])
        .unwrap()
        .deploy
        .run(context, true)
        .unwrap_err()
        .to_string();
    assert!(error.contains("no service at or below"), "{error}");
}

#[tokio::test]
async fn a_remix_folder_deploys_only_what_it_changes() {
    let requests = Arc::new(Mutex::new(Vec::<(Method, String, Value)>::new()));
    let captured = requests.clone();
    let refusal = Arc::new(Mutex::new(None::<&str>));
    let refused = refusal.clone();
    let manifest = json!({"abi_version":1,"version":"1.2.3","remix":true,"readme":"# Weather",
        "crons":{"refresh":"0 0 * * *"},
        "deps":{"vars":{"city":"","units":"metric"}},
        "tools":[{"name":"forecast","title":"Forecast","description":"Tomorrow's weather","public":true,"prompts":["will it rain"],"parameters":{}}]});
    let app=Router::new().fallback(move|method:Method,uri:Uri,bytes:Bytes|{let captured=captured.clone();let manifest=manifest.clone();let refused=*refused.lock().unwrap();async move{
        let body=serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
        captured.lock().unwrap().push((method.clone(),uri.path().to_owned(),body));
        let path=uri.path();
        let value=if path=="/images/alice/weather" {json!({"owner":"alice","name":"weather","digest":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","manifest":manifest,"deployments":[]})}
        else if path.ends_with("/runtime"){json!({"tools":[],"deps":{},"events":[]})}
        else if path.ends_with("/terms"){json!({"tools":{},"deadline":1000})}
        else if path.ends_with("/secrets") || path.ends_with("/vars"){json!([])}
        else if path=="/requests"{json!({"code":"WDJB-MJHT","url":"https://cloud.example/deploy/WDJB-MJHT","kind":"deploy","status":"pending","account":null,"context":"","created_at":0,"expires_at":900,"purchase":null,"plan":null,"price_micros":null,"service":null})}
        else if let Some(explain)=refused.filter(|_|method==Method::PUT){return(StatusCode::FORBIDDEN,Json(json!({"error":"refused","explain":explain})))}
        else if method==Method::PUT{json!({"service":{"name":"weather","tools":[],"digest":"aaa"}})}
        else{return(StatusCode::NOT_FOUND,Json(json!({"error":"unexpected path"})));};
        (StatusCode::OK,Json(value))
    }});
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let context = Context {
        host: format!("http://{}", listener.local_addr().unwrap()),
        token: None,
        account_id: None,
        owner: Some(Owner::User("bob".into())),
    };
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("weather");
    let remix = |args: Vec<String>, yes: bool| {
        let context = context.clone();
        let command = RemixCommand::parse_from(args).remix;
        tokio::task::spawn_blocking(move || {
            let cloud = Client::from(context.clone());
            command.run(context, &cloud, yes)
        })
    };
    let write = || {
        vec![
            "remix".to_owned(),
            "alice/weather".to_owned(),
            folder.display().to_string(),
        ]
    };
    remix(write(), false).await.unwrap().unwrap();
    let file = std::fs::read_to_string(folder.join("crab.remix.toml")).unwrap();
    assert!(file.contains("name = \"bob/weather\""), "{file}");
    assert!(file.contains("city = \"\""), "{file}");
    assert!(file.contains("# units = \"metric\""), "{file}");
    assert!(file.contains("# [tools.forecast]"), "{file}");
    assert_eq!(
        std::fs::read_to_string(folder.join("README.md")).unwrap(),
        "# Weather"
    );
    assert!(remix(write(), false).await.unwrap().is_err());

    std::env::set_current_dir(&folder).unwrap();
    let unset = remix(vec!["remix".to_owned()], true)
        .await
        .unwrap()
        .unwrap_err();
    assert!(unset.to_string().contains("set city"), "{unset}");
    let file = file.replace("city = \"\"", "city = \"Paris\"")
        + "\n[schedules]\nrefresh = \"0 6 * * *\"\n\n[tools.forecast]\ntitle = \"Forecast\"\nprompts = [\"Will it rain in Paris?\"]\n";
    std::fs::write("crab.remix.toml", file).unwrap();
    std::fs::write("README.md", "# Paris weather").unwrap();
    std::fs::create_dir_all("skills/paris").unwrap();
    std::fs::write(
        "skills/paris/SKILL.md",
        "---\nname: paris\ndescription: Paris forecasts\n---\nAsk for Paris.\n",
    )
    .unwrap();
    remix(vec!["remix".to_owned()], true)
        .await
        .unwrap()
        .unwrap();
    let asked = || {
        let requests = requests.lock().unwrap();
        requests
            .iter()
            .filter(|(method, path, _)| *method == Method::POST && path == "/requests")
            .count()
    };
    assert_eq!(asked(), 0);
    for (explain, links) in [("E0022", 1), ("E0026", 2), ("E0021", 2)] {
        *refusal.lock().unwrap() = Some(explain);
        let ended = remix(vec!["remix".to_owned()], true).await.unwrap();
        assert_eq!(ended.is_ok(), explain != "E0021", "{explain}");
        assert_eq!(asked(), links, "{explain}");
    }
    remix(vec!["remix".to_owned()], false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(asked(), 3);
    let file = std::fs::read_to_string("crab.remix.toml").unwrap();
    std::fs::write(
        "crab.remix.toml",
        file.replace("bob/weather", "acme/weather"),
    )
    .unwrap();
    remix(vec!["remix".to_owned()], false)
        .await
        .unwrap()
        .unwrap();
    let last = requests.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last.1, "/requests");
    assert_eq!(last.2["account"], "acme");
    let requests = requests.lock().unwrap();
    let (_, _, body) = requests
        .iter()
        .find(|(method, path, _)| *method == Method::PUT && path == "/services/bob/weather")
        .unwrap();
    assert_eq!(body["reference"], "alice/weather:1.2.3");
    assert_eq!(body["vars"], json!({"city":"Paris"}));
    assert_eq!(body["public"], false);
    assert_eq!(body["schedules"], json!({"refresh":"0 6 * * *"}));
    assert_eq!(
        body["text"],
        json!({"readme":"# Paris weather","tools":{"forecast":{"prompts":["Will it rain in Paris?"]}},"skills":{"paris":{"SKILL.md":"---\nname: paris\ndescription: Paris forecasts\n---\nAsk for Paris.\n"}}})
    );
    task.abort();
}
