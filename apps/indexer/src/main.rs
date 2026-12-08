use anyhow::{bail, Context, Result};
use chainproof_indexer::{
    api::{self, ApiState},
    auth::{self, AuthState},
    config::LiveConfig,
    domain::Window,
    ingest::Collector,
    replay::{Fixture, DEMO_FIXTURE},
    solana::RpcClient,
    store::Store,
};
use sqlx::postgres::PgPoolOptions;
use std::{
    collections::{btree_map::Entry, BTreeMap, BTreeSet},
    net::SocketAddr,
    path::Path,
};

fn read_live_configs(
    single: Option<&Path>,
    multiple: &str,
) -> Result<BTreeMap<String, LiveConfig>> {
    let paths: BTreeSet<_> = single
        .into_iter()
        .chain(multiple.lines().map(str::trim).map(Path::new))
        .filter(|path| !path.as_os_str().is_empty())
        .collect();
    let mut projects = BTreeMap::new();
    for path in paths {
        let config = LiveConfig::read(path)
            .with_context(|| format!("load live project configuration from {}", path.display()))?;
        if config.project.sources.is_empty() {
            bail!(
                "live project {} must configure source addresses and their finalized seed signatures",
                config.project.project_id
            );
        }
        match projects.entry(config.project.project_id.clone()) {
            Entry::Vacant(entry) => {
                entry.insert(config);
            }
            Entry::Occupied(entry) if entry.get() != &config => {
                bail!(
                    "conflicting live configurations for project {}",
                    entry.key()
                );
            }
            Entry::Occupied(_) => {}
        }
    }
    let clusters: BTreeSet<_> = projects
        .values()
        .map(|config| &config.project.cluster)
        .collect();
    if clusters.len() > 1 {
        bail!("live projects must use the same cluster with a shared SOLANA_RPC_URL");
    }
    Ok(projects)
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["openapi"] => {
            println!("{}", serde_json::to_string_pretty(&api::openapi_document())?);
            return Ok(());
        }
        ["replay-check"] | ["replay-check", _] => {
            let source = arguments.get(1).map(std::fs::read_to_string).transpose()?.unwrap_or_else(|| DEMO_FIXTURE.to_owned());
            let fixture: Fixture = serde_json::from_str(&source)?;
            fixture.validate()?;
            let snapshots = (0..fixture.steps.len()).map(|step| {
                fixture.view(Some(step), None, Window::default()).map(|view| view.snapshot)
            }).collect::<Result<Vec<_>>>()?;
            println!("{}", serde_json::to_string_pretty(&snapshots)?);
            return Ok(());
        }
        [] | ["migrate"] | ["import-replay", _] | ["export-replay", _, _] | ["register-invoices", _] => {}
        _ => bail!("usage: chainproof-indexer [openapi | migrate | replay-check [PATH] | import-replay PATH | export-replay PROJECT SCENARIO | register-invoices PATH]"),
    }
    let url = std::env::var("DATABASE_URL").context("DATABASE_URL is required")?;
    let migration_url = std::env::var("DATABASE_MIGRATION_URL")
        .ok()
        .filter(|value| !value.is_empty());
    if let Some(migration_url) = &migration_url {
        let migration_pool = PgPoolOptions::new()
            .max_connections(1)
            .connect(migration_url)
            .await
            .context("open PostgreSQL migration connection")?;
        sqlx::migrate!().run(&migration_pool).await?;
        migration_pool.close().await;
    }
    let pool = PgPoolOptions::new()
        .max_connections(12)
        .connect(&url)
        .await
        .context("open PostgreSQL connection")?;
    if migration_url.is_none() {
        sqlx::migrate!().run(&pool).await?;
    }
    let store = Store(pool.clone());
    match arguments.first().map(String::as_str) {
        Some("migrate") => return Ok(()),
        Some("import-replay") => {
            let fixture: Fixture = serde_json::from_slice(&std::fs::read(&arguments[1])?)?;
            return store.import_fixture(&fixture).await;
        }
        Some("export-replay") => {
            let fixture = store
                .fixture(&arguments[1], Some(&arguments[2]), false)
                .await?
                .context("replay scenario does not exist")?;
            println!("{}", serde_json::to_string_pretty(&fixture)?);
            return Ok(());
        }
        Some("register-invoices") => {
            let config = LiveConfig::read(Path::new(&arguments[1]))?;
            return store
                .register_invoices(&config.project.project_id, &config.invoices)
                .await;
        }
        _ => {}
    }

    let rpc = std::env::var("SOLANA_RPC_URL")
        .ok()
        .filter(|value| !value.is_empty())
        .map(|url| RpcClient::new(&url))
        .transpose()?;
    let single_live_path = std::env::var_os("CHAINPROOF_LIVE_CONFIG");
    let multiple_live_paths = match std::env::var("CHAINPROOF_LIVE_CONFIGS") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => String::new(),
        Err(error) => return Err(error).context("read CHAINPROOF_LIVE_CONFIGS"),
    };
    let live = read_live_configs(
        single_live_path.as_deref().map(Path::new),
        &multiple_live_paths,
    )?;
    let fallback = std::env::var("CHAINPROOF_DEVNET_FALLBACK_RPC")
        .ok()
        .filter(|value| !value.is_empty())
        .map(|url| RpcClient::new(&url))
        .transpose()?;
    let replay_path = std::env::var("CHAINPROOF_REPLAY_FIXTURE")
        .ok()
        .filter(|path| !path.is_empty());
    let replay = replay_path
        .map(|path| -> Result<Fixture> { Ok(serde_json::from_slice(&std::fs::read(path)?)?) })
        .transpose()?;
    let live_project_ids = live.keys().cloned().collect();
    let mut collectors = Vec::with_capacity(live.len());
    for LiveConfig { project, invoices } in live.into_values() {
        let fallback = (project.cluster == "devnet")
            .then(|| fallback.clone())
            .flatten();
        let rpc = rpc
            .clone()
            .context("SOLANA_RPC_URL is required for live collection")?;
        store.register_project(&project).await?;
        store
            .register_invoices(&project.project_id, &invoices)
            .await?;
        collectors.push(Collector {
            project,
            store: store.clone(),
            rpc,
            fallback,
        });
    }
    if let Some(fixture) = replay {
        store.import_fixture(&fixture).await?;
        if let Some(judge) = fixture.with_devnet_judge_steps()? {
            store.import_fixture(&judge).await?;
        }
    } else if collectors.is_empty() {
        store
            .import_fixture(&serde_json::from_str(DEMO_FIXTURE)?)
            .await?;
    }
    let auth = AuthState::from_env(pool)?;
    let address = std::env::var("INDEXER_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse::<SocketAddr>()?;
    let listener = tokio::net::TcpListener::bind(address).await?;
    tokio::spawn(auth.clone().run_role_expiries());
    let router = api::router(ApiState {
        store,
        auth: auth.clone(),
        rpc,
        live_project_ids,
    })
    .merge(auth::router(auth));
    for collector in collectors {
        tokio::spawn(collector.run());
    }
    tracing::info!(%address, "indexer is listening");
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
