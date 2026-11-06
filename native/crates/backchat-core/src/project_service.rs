//! OpenMA environment linking preserves local consent and external runner ownership.
use crate::{
    openma_account::{OpenmaAccount, OpenmaConnection},
    openma_cloud::OpenmaCloud,
    openma_store::OpenmaScope,
    project_environments::{ProjectBinding, ProjectEnvironments},
};
use anyhow::{Context, Result, ensure};
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::Arc;
pub struct ProjectService {
    account: Arc<OpenmaAccount>,
    bindings: Arc<ProjectEnvironments>,
    runner: Arc<dyn Fn() -> Value + Send + Sync>,
}
impl ProjectService {
    pub fn new(
        account: Arc<OpenmaAccount>,
        bindings: Arc<ProjectEnvironments>,
        runner: Arc<dyn Fn() -> Value + Send + Sync>,
    ) -> Self {
        Self {
            account,
            bindings,
            runner,
        }
    }
    fn context(&self, scope: Option<&OpenmaScope>) -> Result<(OpenmaConnection, OpenmaCloud)> {
        let connection = self.account.connection(scope)?;
        let account = self.account.clone();
        let expired = connection.clone();
        let client = OpenmaCloud::new(connection.clone())?
            .on_unauthorized(Arc::new(move || account.invalidate(&expired)));
        Ok((connection, client))
    }
    fn check(&self, connection: &OpenmaConnection, scope: Option<&OpenmaScope>) -> Result<()> {
        self.account.assert_connection(connection)?;
        let current = self.account.connection(scope)?;
        ensure!(
            current.base_url == connection.base_url
                && current.user_id == connection.user_id
                && current.workspace_id == connection.workspace_id,
            "OpenMA workspace changed. Open project settings again."
        );
        Ok(())
    }
    pub async fn catalog(&self, scope: Option<&OpenmaScope>) -> Result<Value> {
        let (connection, client) = self.context(scope)?;
        let state = (self.runner)();
        let catalog = if connection.provider.is_some() {
            crate::direct_runtime::DirectAgentRuntime::new(connection.clone())?
                .catalog()
                .await?
        } else {
            client.catalog(state["machineId"].as_str()).await?
        };
        self.check(&connection, scope)?;
        Ok(catalog)
    }
    pub fn list(&self) -> Result<Vec<ProjectBinding>> {
        let connection = self.account.connection(None)?;
        if connection.provider.is_some() {
            return Ok(vec![]);
        }
        self.bindings.list(&connection.scope(), None)
    }
    pub async fn link(&self, binding: &ProjectBinding) -> Result<()> {
        ensure!(
            self.account.connection(None)?.provider.is_none(),
            "Local project bindings require an OpenMA connection"
        );
        self.bindings.validate(binding)?;
        let (connection, client) = self.context(None)?;
        let path = environment_path(&binding.environment_id);
        let environment = client.request_json(Method::GET, &path, &[], None).await?;
        self.check(&connection, None)?;
        ensure!(
            !truthy(&environment["archived_at"]),
            "Choose an active environment"
        );
        let runner = (self.runner)();
        if let Some(runtime) = &binding.runtime_id {
            ensure!(
                environment["config"]["type"] == "self_hosted",
                "A local project requires a self-hosted environment"
            );
            ensure!(
                runner["runtimeId"] == *runtime,
                "Link local directories on the machine that will run the project"
            );
            ensure!(
                runner["hosting"] == "backchat",
                "Configure this project's directory in the external daemon. Backchat does not manage its execution environment."
            );
            let assigned = &environment["metadata"]["backchat.runtime_id"];
            ensure!(
                !truthy(assigned) || assigned == runtime,
                "This environment belongs to a project on another runner. Choose a separate environment."
            );
            let project = self
                .bindings
                .project(&binding.project_id)
                .context("The project is no longer available")?;
            let mut metadata = environment["metadata"]
                .as_object()
                .cloned()
                .map(Value::Object)
                .unwrap_or_else(|| json!({}));
            metadata["backchat.runtime_id"] = json!(runtime);
            metadata["backchat.project_id"] = json!(binding.project_id);
            metadata["backchat.project_name"] = json!(project.name);
            let body = json!({"metadata":metadata});
            client
                .request_json(Method::POST, &path, &[], Some(&body))
                .await?;
            self.check(&connection, None)?;
        } else {
            ensure!(
                environment["config"]["type"] == "cloud",
                "Choose a cloud environment or connect this machine as a runner"
            );
        }
        self.bindings.link(&connection.scope(), binding)
    }
    pub async fn unlink(&self, binding: &ProjectBinding) -> Result<()> {
        ensure!(
            self.account.connection(None)?.provider.is_none(),
            "Local project bindings require an OpenMA connection"
        );
        let (connection, client) = self.context(None)?;
        if let Some(runtime) = &binding.runtime_id {
            ensure!(
                (self.runner)()["runtimeId"] == *runtime,
                "Unlink local directories on their runner"
            );
        }
        if let Some(saved) = self.list()?.into_iter().find(|row| {
            row.environment_id == binding.environment_id && row.runtime_id == binding.runtime_id
        }) {
            ensure!(
                saved.project_id == binding.project_id,
                "The project environment changed. Refresh before unlinking it."
            );
        }
        self.bindings.unlink(
            &connection.scope(),
            &binding.environment_id,
            binding.runtime_id.as_deref(),
        )?;
        let Some(runtime) = &binding.runtime_id else {
            return Ok(());
        };
        let path = environment_path(&binding.environment_id);
        let environment = client.request_json(Method::GET, &path, &[], None).await?;
        self.check(&connection, None)?;
        if environment["metadata"]["backchat.runtime_id"] == *runtime
            && environment["metadata"]["backchat.project_id"] == binding.project_id
        {
            let mut metadata = environment["metadata"]
                .as_object()
                .cloned()
                .unwrap_or_default();
            for key in [
                "backchat.runtime_id",
                "backchat.project_id",
                "backchat.project_name",
            ] {
                metadata.remove(key);
            }
            client
                .request_json(
                    Method::POST,
                    &path,
                    &[],
                    Some(&json!({"metadata":metadata})),
                )
                .await?;
        }
        Ok(())
    }
}
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::String(v) => !v.is_empty(),
        Value::Number(v) => v.as_f64().is_some_and(|n| n != 0.0),
        _ => true,
    }
}
fn environment_path(id: &str) -> String {
    let encoded: String = url::form_urlencoded::byte_serialize(id.as_bytes()).collect();
    format!("/v1/environments/{encoded}?beta=true")
}
