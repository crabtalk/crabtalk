use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::IntoResponse,
};
use crabtalk::cmd::export;
use crabtalk_sdk::client::{Client, Error, Owner};
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn export_streams_cloud_and_local_paths_without_overwriting_files() {
    let paths = Arc::new(Mutex::new(Vec::new()));
    let captured = paths.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let bucket = format!("{base}/bucket/notes.sqlite");
    let app = Router::new().fallback(move |method: Method, uri: Uri, headers: HeaderMap| {
        captured.lock().unwrap().push(format!(
            "{method} {} {}",
            uri.path(),
            headers.contains_key(header::AUTHORIZATION)
        ));
        let bucket = bucket.clone();
        async move {
            if uri.path().contains("missing") {
                return (
                    StatusCode::NOT_FOUND,
                    axum::Json(serde_json::json!({"error":"data unavailable","explain":"E0079"})),
                )
                    .into_response();
            }
            if method == Method::POST {
                return axum::Json(serde_json::json!({"id":"e1","state":"working"}))
                    .into_response();
            }
            if uri.path().ends_with("/exports/e1") {
                return axum::Json(serde_json::json!({"id":"e1","state":"done","url":bucket}))
                    .into_response();
            }
            Body::from_stream(futures_util::stream::iter([
                Ok::<_, std::io::Error>(b"SQLite ".to_vec()),
                Ok(b"format 3\0".to_vec()),
            ]))
            .into_response()
        }
    });
    let client = Client::new(base);
    let server = tokio::spawn(async { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("backup.sqlite");
    let target = path.clone();
    let local = client.clone();
    tokio::task::spawn_blocking(move || export::run(&local, "notes", None, Some(&target)))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"SQLite format 3\0");
    let mut cloud = client.clone().owner(Owner::User("alice".into()));
    cloud.token = Some("key".into());
    let target = path.clone();
    let failed = tokio::task::spawn_blocking(move || {
        export::run(&cloud, "alice/notes", None, Some(&target))
    })
    .await
    .unwrap();
    assert!(failed.is_err());
    drop(failed);
    assert_eq!(std::fs::read(&path).unwrap(), b"SQLite format 3\0");
    assert_eq!(
        *paths.lock().unwrap(),
        [
            "GET /services/local/notes/export false",
            "POST /services/alice/notes/exports true",
            "GET /services/alice/notes/exports/e1 true",
            "GET /bucket/notes.sqlite false"
        ]
    );
    let error = client.export("missing", None).await.err().unwrap();
    assert!(matches!(error, Error::Api{status:404,explain:Some(code),..} if code=="E0079"));
    let target = dir.path().join("missing.sqlite");
    let output = target.clone();
    assert!(
        tokio::task::spawn_blocking(move || export::run(&client, "missing", None, Some(&output)))
            .await
            .unwrap()
            .is_err()
    );
    assert!(!target.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    server.abort();
}
