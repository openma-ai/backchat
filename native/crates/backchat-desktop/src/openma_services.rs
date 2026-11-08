//! Process-owned OpenMA services, matching the original main-process managers.
//! Windows own subscriptions and observer IDs, never the service executors.
use backchat_core::{
    agents::discover_agents,
    openma_account::OpenmaAccount,
    openma_tasks::{OpenmaTasks, TaskOptions},
    project_environments::ProjectEnvironments,
    project_service::ProjectService,
    runner::{Runner, RunnerOptions},
    runtime::RuntimeSender,
    storage::ProjectInfo,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

pub(crate) struct OpenmaServices {
    pub account: Option<Arc<OpenmaAccount>>,
    pub tasks: Option<Arc<OpenmaTasks>>,
    pub runner: Option<Arc<Runner>>,
    pub projects: Option<Arc<ProjectService>>,
    pub executor: Option<Arc<tokio::runtime::Runtime>>,
    pub project_cache: Arc<Mutex<Vec<ProjectInfo>>>,
    pub config_cache: Arc<Mutex<Value>>,
    pub error: Option<String>,
    restore_claimed: AtomicBool,
    stopped: AtomicBool,
}
fn registry() -> &'static Mutex<HashMap<PathBuf, Arc<OpenmaServices>>> {
    static SERVICES: OnceLock<Mutex<HashMap<PathBuf, Arc<OpenmaServices>>>> = OnceLock::new();
    SERVICES.get_or_init(Default::default)
}
fn key(root: &Path) -> PathBuf {
    root.canonicalize().unwrap_or_else(|_| root.to_path_buf())
}
impl OpenmaServices {
    pub fn shared(
        root: &Path,
        runtime: Option<RuntimeSender>,
        projects: &[ProjectInfo],
        config: &Value,
    ) -> Arc<Self> {
        let mut services = registry().lock().unwrap();
        services
            .entry(key(root))
            .or_insert_with(|| Arc::new(Self::new(&root.to_path_buf(), runtime, projects, config)))
            .clone()
    }
    pub fn claim_restore(&self) -> bool {
        !self.restore_claimed.swap(true, Ordering::SeqCst)
    }
    fn new(
        root: &PathBuf,
        runtime: Option<RuntimeSender>,
        projects: &[ProjectInfo],
        config: &Value,
    ) -> Self {
        let project_cache = Arc::new(Mutex::new(projects.to_vec()));
        let config_cache = Arc::new(Mutex::new(config.clone()));
        let directory = root.join("backchat/openma");
        let mut error = None;
        let executor = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("backchat-openma")
            .build()
            .map(Arc::new)
            .map_err(|e| error = Some(format!("Could not start OpenMA worker: {e}")))
            .ok();
        let account = OpenmaAccount::open(&directory)
            .map(Arc::new)
            .map_err(|e| error = Some(e.to_string()))
            .ok();
        let mut runner = None;
        let mut project_service = None;
        let mut tasks = None;
        if let (Some(account), Some(executor)) = (&account, &executor) {
            let cache = project_cache.clone();
            let bindings = ProjectEnvironments::open(
                &directory.join("projects.db"),
                Arc::new(move |id| cache.lock().unwrap().iter().find(|p| p.id == id).cloned()),
            )
            .map(Arc::new);
            match bindings {
                Err(e) => error = Some(e.to_string()),
                Ok(bindings) => {
                    if let Some(runtime) = runtime {
                        let root_for_agents = root.clone();
                        let config_for_agents = config_cache.clone();
                        let profile = std::env::var("OMA_PROFILE")
                            .unwrap_or_default()
                            .trim()
                            .to_owned();
                        let valid = profile.is_empty()
                            || (profile.len() <= 32
                                && profile.bytes().all(|b| {
                                    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
                                })
                                && !profile.starts_with('-')
                                && !profile.ends_with('-'));
                        if valid {
                            let options = RunnerOptions {
                                directory: directory.clone(),
                                bridge_directory: root.join(if profile.is_empty() {
                                    "bridge".into()
                                } else {
                                    format!("bridge-{profile}")
                                }),
                                session_store_path: root.join("sessions.db"),
                                account: account.clone(),
                                bindings: bindings.clone(),
                                runtime,
                                detect_agents: Arc::new(move || {
                                    discover_agents(
                                        &root_for_agents,
                                        &config_for_agents.lock().unwrap(),
                                    )
                                }),
                                version: format!("backchat/{}", env!("CARGO_PKG_VERSION")),
                            };
                            match Runner::new(options) {
                                Ok(value) => runner = Some(Arc::new(value)),
                                Err(e) => error = Some(e.to_string()),
                            }
                        } else {
                            error = Some("Invalid OMA_PROFILE".into());
                        }
                    }
                    let state_runner = runner.clone();
                    let service = Arc::new(ProjectService::new(
                        account.clone(),
                        bindings.clone(),
                        Arc::new(move || {
                            state_runner.as_ref().map(|r|r.state()).unwrap_or(json!({"enabled":false,"hosting":null,"status":"disabled","runtimeId":null,"machineId":null}))
                        }),
                    ));
                    project_service = Some(service.clone());
                    let catalog = service.clone();
                    let options = TaskOptions {
                        catalog: Some(Arc::new(move |scope| {
                            let service = catalog.clone();
                            Box::pin(async move { service.catalog(Some(&scope)).await })
                        })),
                        runner_paths: Some(Arc::new(move |task| bindings.paths_for_task(task))),
                        ..Default::default()
                    };
                    match OpenmaTasks::open_with_options(
                        &directory,
                        account.clone(),
                        executor.handle().clone(),
                        options,
                    ) {
                        Ok(service) => tasks = Some(service),
                        Err(e) => error = Some(e.to_string()),
                    }
                }
            }
        }
        Self {
            account,
            tasks,
            runner,
            projects: project_service,
            executor,
            project_cache,
            config_cache,
            error,
            restore_claimed: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
        }
    }
    fn stop(&self) {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(account) = &self.account {
            account.cancel_login();
        }
        if let Some(tasks) = &self.tasks {
            tasks.close();
        }
        if let Some(runner) = &self.runner {
            runner.stop();
        }
    }
}
pub(crate) fn hosted_runner_active(root: &Path) -> bool {
    registry()
        .lock()
        .unwrap()
        .get(&key(root))
        .and_then(|s| s.runner.as_ref())
        .is_some_and(|runner| runner.state()["hosting"] == "backchat")
}
pub(crate) fn stop_process_services(root: &Path) {
    let service = registry().lock().unwrap().get(&key(root)).cloned();
    if let Some(service) = service {
        service.stop();
    }
    // The process registry deliberately keeps the Tokio runtime alive until exit.
    // Dropping it inside GPUI's async shutdown callback would panic and skip flushes.
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_share_services_and_executor_survives_client_drop() {
        let root =
            std::env::temp_dir().join(format!("backchat-openma-lifetime-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let first = OpenmaServices::shared(&root, None, &[], &json!({}));
        assert!(first.error.is_none(), "{:?}", first.error);
        let second = OpenmaServices::shared(&root, None, &[], &json!({}));
        assert!(Arc::ptr_eq(&first, &second));
        assert!(Arc::ptr_eq(
            first.account.as_ref().unwrap(),
            second.account.as_ref().unwrap()
        ));
        assert!(Arc::ptr_eq(
            first.tasks.as_ref().unwrap(),
            second.tasks.as_ref().unwrap()
        ));
        assert!(first.claim_restore());
        assert!(!second.claim_restore());
        let weak = Arc::downgrade(&first);
        drop(first);
        drop(second);
        let reopened = OpenmaServices::shared(&root, None, &[], &json!({}));
        assert!(Arc::ptr_eq(&weak.upgrade().unwrap(), &reopened));
        let (tx, rx) = std::sync::mpsc::channel();
        reopened.executor.as_ref().unwrap().spawn(async move {
            tx.send(42).unwrap();
        });
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap(),
            42
        );
        assert!(!reopened.stopped.load(Ordering::SeqCst));
        stop_process_services(&root);
        stop_process_services(&root);
        assert!(reopened.stopped.load(Ordering::SeqCst));
        assert!(!hosted_runner_active(&root));
        registry().lock().unwrap().remove(&key(&root));
        drop(reopened);
        let _ = std::fs::remove_dir_all(root);
    }
}
