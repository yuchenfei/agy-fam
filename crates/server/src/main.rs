use std::{env, path::PathBuf};

use server::{router_with_pricing, BootstrapAdmin, Database, PricingCatalog};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let data_dir = env::var_os("DATA_DIR").map(PathBuf::from);
    let path = env::var_os("DATABASE_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            data_dir
                .clone()
                .unwrap_or_else(|| PathBuf::from("data"))
                .join("agy-fam.db")
        });
    let parent = path.parent();
    let binaries_dir = env::var_os("BINARIES_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            data_dir
                .as_deref()
                .or(parent)
                .unwrap_or_else(|| std::path::Path::new("data"))
                .join("binaries")
        });
    if let Some(parent) = parent.filter(|parent| !parent.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let addr = env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let public_url = env::var("PUBLIC_URL").unwrap_or_else(|_| "http://localhost:8080".into());
    let (db, generated) = Database::open(
        path,
        BootstrapAdmin {
            name: env::var("ADMIN_NAME").unwrap_or_else(|_| "Admin".into()),
            web_token: env::var("ADMIN_WEB_TOKEN").ok(),
            ingest_token: env::var("ADMIN_INGEST_TOKEN").ok(),
        },
    )?;
    if let Some(token) = generated.web_token {
        eprintln!("ADMIN_WEB_TOKEN={token}");
    }
    if let Some(token) = generated.ingest_token {
        eprintln!("ADMIN_INGEST_TOKEN={token}");
    }
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    eprintln!("Listening on {}", listener.local_addr()?);
    let pricing = std::sync::Arc::new(tokio::sync::RwLock::new(PricingCatalog::default()));
    tokio::spawn(PricingCatalog::refresh_daily(pricing.clone()));
    axum::serve(
        listener,
        router_with_pricing(db, &public_url, binaries_dir, pricing)
            .into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}
