// After building web/dist, run cargo test -p server --test charts_browser -- --ignored --nocapture
#[tokio::test]
#[ignore = "requires a local Chrome installation and web/node_modules"]
async fn dashboard_in_chrome() {
    let dir = tempfile::tempdir().unwrap();
    let (db, _) = server::Database::open(
        dir.path().join("synthetic.db"),
        server::BootstrapAdmin {
            name: "测试甲".into(),
            web_token: Some("synthetic-web".into()),
            ingest_token: Some("synthetic-ingest".into()),
        },
    )
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = server::router(db, &url);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let status = tokio::process::Command::new("node")
        .current_dir("../../web")
        .args(["browser/charts.mjs", &url])
        .status()
        .await
        .unwrap();
    assert!(status.success());
}
