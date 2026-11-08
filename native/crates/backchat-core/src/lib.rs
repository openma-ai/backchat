//! Native Backchat business logic. Each module cites its original parity source.
pub mod acp;
pub mod agents;
pub mod interaction;
pub mod projects;
pub mod runtime;
pub mod settings;
pub mod storage;
pub mod tool_outcome;

pub mod cursor_client;
pub mod openma_account;
pub mod openma_cloud;
pub mod openma_store;
pub mod schedules;
pub mod turn;
pub mod thought_timing;

pub mod terminal;

pub mod installer;

pub mod protocol;

pub mod direct_runtime;

pub mod cursor_cloud;

pub mod browser;

pub mod openma_actions;

pub mod openma_tasks;

pub mod project_environments;
pub mod runner_outbox;

pub mod project_service;

pub mod runner;
mod runner_bridge;

pub mod openma_projection;

pub mod openma_files;

pub mod git_environment;
pub mod task_environment;

pub mod browser_extension;

pub mod project_workspace;

pub mod mcp_form;

pub mod project_work;

pub mod custom_agents;

pub mod browser_harness;

pub mod activity;

pub mod mcp_apps;

pub mod mcp_app_bridge;

pub mod mcp_app_browser;

pub mod browser_plugin;

pub mod side_sessions;

pub mod native_agents;

pub mod local_files;

pub mod product_events;

pub mod session_artifacts;

pub mod browser_picker;

pub mod annotations;

pub mod native_provider_events;

#[cfg(unix)]
pub mod control_server;

pub mod workspace_service;

pub mod inline_visualization;

pub mod background_process;

pub mod pair;

pub mod diagnostics;

pub mod telemetry;

pub mod app_update;

pub mod repository_image;

pub mod app_update_installer;

pub mod session_auth;

pub mod browser_metadata;

pub mod browser_downloads;

pub mod agent_updates;

pub mod protocol_inspector;

pub mod sidebar_removal;
