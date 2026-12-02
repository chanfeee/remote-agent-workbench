use crate::{
    ClientError, Result, application::connections::ConnectionPool, remote::Remote,
    store::LocalStore,
};
use futures_util::{StreamExt, stream};

use serde::Serialize;
use std::{path::PathBuf, time::Duration};

#[derive(Debug, Serialize)]
pub struct ServerStatus {
    pub server: String,
    pub status: String,
    pub error: Option<String>,
    pub checked_at: i64,
}

pub(crate) async fn refresh(
    store: &LocalStore,
    connections: &ConnectionPool,
    selected: Option<&str>,
    ssh_config: Option<PathBuf>,
    use_saved_passwords: bool,
) -> Result<Vec<ServerStatus>> {
    let records = match selected {
        Some(name) => vec![store.find_connection(name).await?],
        None => store.list_connections().await?,
    };
    let checks = stream::iter(records)
        .map(|record| {
            let ssh_config = ssh_config.clone();
            async move {
                let name = record.name.clone();
                let server_id = record.id.clone();
                let operation = async {
                    if let Some(remote) = connections.cached_healthy(&server_id)
                        && remote
                            .ssh
                            .matches_server_transport(store, &server_id)
                            .await?
                    {
                        remote.probe().await?;
                        return Ok::<_, ClientError>(());
                    }
                    let remote = Remote::connect_running(
                        store,
                        record,
                        ssh_config,
                        true,
                        use_saved_passwords,
                    )
                    .await?;
                    remote.close().await?;
                    Ok::<_, ClientError>(())
                };
                let result = tokio::time::timeout(Duration::from_secs(10), operation).await;
                let checked_at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs() as i64;
                let result = match result {
                    Ok(Ok(())) => ServerStatus {
                        server: name,
                        status: "ready".into(),
                        error: None,
                        checked_at,
                    },
                    Ok(Err(error)) => ServerStatus {
                        server: name,
                        status: if matches!(
                            error.code(),
                            "SSH_AUTH_REQUIRED" | "SSH_SAVED_PASSWORD_REJECTED"
                        ) {
                            "auth_required".into()
                        } else {
                            "unavailable".into()
                        },
                        error: Some(error.to_string()),
                        checked_at,
                    },
                    Err(_) => ServerStatus {
                        server: name,
                        status: "timeout".into(),
                        error: Some("server check timed out".into()),
                        checked_at,
                    },
                };
                let _ = store
                    .mark_health(&server_id, &result.status, checked_at)
                    .await;
                result
            }
        })
        .buffer_unordered(4);
    Ok(checks.collect().await)
}
