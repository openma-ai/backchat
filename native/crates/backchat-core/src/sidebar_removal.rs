//! Original GUI ProjectDelete/WorkspaceDelete ordering. CLI project.remove is
//! deliberately separate because that command also deletes managed worktrees.
use crate::{
    project_work::ProjectWork,
    runtime::RuntimeSender,
    storage::{PersistedSession, SessionStore},
    workspace_service::WorkspaceService,
};
use anyhow::{Context, Result};
use std::{path::Path, sync::Arc, time::Duration};

async fn stop_sessions(
    root: &Path,
    runtime: &RuntimeSender,
    rows: Vec<PersistedSession>,
) -> Result<()> {
    for row in rows {
        let response = runtime.stop_for_removal(&row.id)?;
        tokio::task::spawn_blocking(move || {
            response
                .recv()
                .context("Session removal stopped before disposal")
        })
        .await??;
        let sender = runtime.clone();
        tokio::task::spawn_blocking(move || sender.flush_persistence(Duration::from_secs(10)))
            .await??;
        // dispose() preserves history and soft-deletes the conversation.
        SessionStore::open(root.join("sessions.db"))?.archive_session(&row.id)?;
    }
    Ok(())
}
pub async fn remove_project(
    root: &Path,
    runtime: RuntimeSender,
    projects: Arc<ProjectWork>,
    id: &str,
) -> Result<()> {
    let workspaces = WorkspaceService::new(root.to_path_buf()).list(Some(id))?;
    let ids = workspaces
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| w["id"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    let rows = SessionStore::open(root.join("sessions.db"))?
        .list_sessions_for_project_removal(id, &ids)?;
    stop_sessions(root, &runtime, rows).await?;
    projects.remove(id).await?;
    SessionStore::open(root.join("sessions.db"))?.delete_project(id)?;
    Ok(())
}
pub async fn remove_workspace(root: &Path, runtime: RuntimeSender, id: &str) -> Result<()> {
    let workspaces = WorkspaceService::new(root.to_path_buf());
    // A dirty refusal occurs before cancellation or archive, exactly as source.
    workspaces.assert_removable(id, false)?;
    let rows = SessionStore::open(root.join("sessions.db"))?.list_sessions_by_workspace(id)?;
    stop_sessions(root, &runtime, rows).await?;
    workspaces.delete(id, false)?;
    Ok(())
}
