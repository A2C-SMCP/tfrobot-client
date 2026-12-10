use crate::services::observability::{
    redact_text, ActivityEventDraft, ActivityLevel, ActivityOutcome, ObservabilityRetention,
};
use crate::services::settings::{AppSettings, UiNoticePatch, UiNoticeState, UpdatePreferences};
use crate::AppState;
use serde::Serialize;
use tauri::{Manager, State};

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> Result<AppSettings, String> {
    Ok(state.settings_service.load())
}

#[tauri::command]
pub async fn get_language_preference(state: State<'_, AppState>) -> Result<String, String> {
    state
        .settings_service
        .language_preference()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn set_language_preference(
    state: State<'_, AppState>,
    language: String,
) -> Result<(), String> {
    state
        .settings_service
        .set_language_preference(&language)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn get_system_languages() -> Vec<String> {
    system_languages()
}

#[cfg(target_os = "macos")]
fn system_languages() -> Vec<String> {
    objc2_foundation::NSLocale::preferredLanguages()
        .to_vec()
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[cfg(target_os = "linux")]
fn system_languages() -> Vec<String> {
    glib::language_names()
        .into_iter()
        .map(|locale| {
            locale
                .split(['.', '@'])
                .next()
                .unwrap_or_default()
                .replace('_', "-")
        })
        .collect()
}

#[cfg(target_os = "windows")]
fn system_languages() -> Vec<String> {
    use std::ptr::null_mut;
    use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};

    let mut count = 0;
    let mut length = 0;
    // The first call obtains the required buffer size in UTF-16 code units.
    let sized = unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, null_mut(), &mut length)
    };
    if sized == 0 || length == 0 {
        return Vec::new();
    }

    let mut buffer = vec![0; length as usize];
    // The allocation remains live and matches the length passed to the API.
    let read = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            buffer.as_mut_ptr(),
            &mut length,
        )
    };
    if read == 0 {
        return Vec::new();
    }
    buffer
        .split(|unit| *unit == 0)
        .filter(|tag| !tag.is_empty())
        .filter_map(|tag| String::from_utf16(tag).ok())
        .collect()
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn system_languages() -> Vec<String> {
    Vec::new()
}

const AUTOMATIC_UPDATE_CHECK_INTERVAL_MS: i64 = 24 * 60 * 60 * 1000;

#[tauri::command]
pub async fn claim_automatic_update_check(state: State<'_, AppState>) -> Result<bool, String> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    state
        .settings_service
        .claim_automatic_update_check(now_ms, AUTOMATIC_UPDATE_CHECK_INTERVAL_MS)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn get_update_preferences(
    state: State<'_, AppState>,
) -> Result<UpdatePreferences, String> {
    Ok(state.settings_service.load().updater)
}

#[tauri::command]
pub async fn set_deferred_update_version(
    state: State<'_, AppState>,
    version: Option<String>,
) -> Result<(), String> {
    if version
        .as_ref()
        .is_some_and(|value| value.len() > 128 || value.contains(['\r', '\n']))
    {
        return Err("invalid deferred update version".to_string());
    }
    state
        .settings_service
        .set_deferred_update_version(version)
        .map_err(|error| error.to_string())
}

/// Notice ids come from the frontend's fixed `NoticeId` union. Reject anything else so a typo or a
/// bug cannot grow `settings.json` with junk keys.
fn validate_ui_notice_id(id: &str) -> Result<(), String> {
    let valid = !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-');
    if valid {
        Ok(())
    } else {
        Err("invalid UI notice id".to_string())
    }
}

#[tauri::command]
pub async fn get_ui_notice_state(state: State<'_, AppState>) -> Result<UiNoticeState, String> {
    Ok(state.settings_service.load_ui_notice_state())
}

/// Narrow write path for notice state. It deliberately bypasses `update_settings`: that command
/// replaces the whole document and records an `application_settings` activity entry, which would
/// put a UX interaction into the user-visible audit journal.
///
/// Updates are batched by id because the store accumulates impressions in memory; validating every
/// id before touching settings keeps a rejected batch from applying partially.
#[tauri::command]
pub async fn update_ui_notice_state(
    state: State<'_, AppState>,
    updates: std::collections::BTreeMap<String, UiNoticePatch>,
) -> Result<UiNoticeState, String> {
    for id in updates.keys() {
        validate_ui_notice_id(id)?;
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    state
        .settings_service
        .record_ui_notice_events(&updates, now_ms)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn update_settings(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    mut settings: AppSettings,
) -> Result<(), String> {
    settings.normalize();
    update_settings_core(&state, settings.clone()).await?;
    if let Ok(log_dir) = app.path().app_log_dir() {
        crate::cleanup_old_log_files(&log_dir, settings.diagnostic_retention_days as u64);
    }

    // Apply custom PATH change immediately (no restart needed)
    match &settings.custom_path {
        Some(path) if !path.is_empty() => {
            std::env::set_var("PATH", path);
            log::info!("PATH updated by user setting");
        }
        _ => {
            // Revert to auto-detected PATH
            let detected = crate::services::shell_env::get_detected_path();
            std::env::set_var("PATH", &detected);
            log::info!("PATH reverted to auto-detected");
        }
    }
    Ok(())
}

async fn update_settings_core(state: &AppState, mut settings: AppSettings) -> Result<(), String> {
    let started = std::time::Instant::now();
    let correlation_id = uuid::Uuid::new_v4().to_string();
    settings.normalize();
    let previous = state.settings_service.load();
    let requested_changed_keys = changed_setting_keys(&previous, &settings);
    let mut changed_keys = requested_changed_keys.clone();
    let result = async {
        // Persist first: retention cleanup is destructive and must never run for a setting that
        // could not be committed atomically.
        let persisted_settings = state
            .settings_service
            .save_user_settings(&settings)
            .map_err(|error| error.to_string())?;
        changed_keys = changed_setting_keys(&previous, &persisted_settings);
        state.diagnostics.set_level(settings.diagnostic_log_level);
        let retention = ObservabilityRetention {
            activity_days: settings.activity_retention_days,
            tool_history_days: settings.tool_history_retention_days,
        };
        let observability = state.observability.as_ref().clone();
        tauri::async_runtime::spawn_blocking(move || observability.apply_retention(retention))
            .await
            .map_err(|error| error.to_string())??;
        Ok::<(), String>(())
    }
    .await;

    if !changed_keys.is_empty() || result.is_err() {
        let (level, outcome, message, error) = match &result {
            Ok(()) => (
                ActivityLevel::Info,
                ActivityOutcome::Succeeded,
                "Application settings updated",
                None,
            ),
            Err(error) => (
                ActivityLevel::Warn,
                ActivityOutcome::Failed,
                "Application settings update failed",
                Some(redact_text(error)),
            ),
        };
        let mut activity = ActivityEventDraft::client(
            level,
            "config",
            "application_settings",
            "update",
            outcome,
            message,
        );
        activity.fields = Some(serde_json::json!({
            "app_version": env!("CARGO_PKG_VERSION"),
            "trigger": "user",
            "changed_keys": changed_keys,
            "duration_ms": started.elapsed().as_millis(),
            "error": error,
        }));
        activity.correlation_id = Some(correlation_id);
        if let Err(error) = state.observability.record_activity_async(activity).await {
            log::error!("failed to persist settings activity: {error}");
        }
    }
    result
}

fn changed_setting_keys(previous: &AppSettings, next: &AppSettings) -> Vec<String> {
    let previous = serde_json::to_value(previous).unwrap_or_default();
    let next = serde_json::to_value(next).unwrap_or_default();
    let (Some(previous), Some(next)) = (previous.as_object(), next.as_object()) else {
        return Vec::new();
    };
    let mut keys = previous
        .keys()
        .chain(next.keys())
        .filter(|key| previous.get(*key) != next.get(*key))
        .cloned()
        .collect::<Vec<_>>();
    keys.sort();
    keys.dedup();
    keys
}

#[tauri::command]
pub async fn get_detected_path() -> Result<String, String> {
    Ok(crate::services::shell_env::get_detected_path())
}

#[derive(Debug, Clone, Serialize)]
pub struct RuntimeInfo {
    pub name: String,
    pub path: Option<String>,
    pub version: Option<String>,
    pub available: bool,
}

#[tauri::command]
pub async fn detect_runtimes() -> Result<Vec<RuntimeInfo>, String> {
    Ok(vec![
        detect_one("Node.js", "node", &["--version"]),
        detect_one("Python", "python3", &["--version"]),
        detect_one("uv", "uv", &["--version"]),
        detect_one("pnpm", "pnpm", &["--version"]),
    ])
}

fn detect_one(name: &str, cmd: &str, version_args: &[&str]) -> RuntimeInfo {
    let path = which::which(cmd)
        .ok()
        .map(|p| p.to_string_lossy().to_string());
    let version = if path.is_some() {
        std::process::Command::new(cmd)
            .args(version_args)
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|v| v.trim().to_string())
    } else {
        None
    };

    RuntimeInfo {
        name: name.to_string(),
        available: path.is_some(),
        path,
        version,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AppInfo {
    pub version: String,
    pub smcp_computer_version: String,
}

#[tauri::command]
pub async fn get_app_info() -> Result<AppInfo, String> {
    Ok(AppInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        smcp_computer_version: a2c_smcp::smcp_computer::VERSION.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::config::ConfigService;
    use crate::services::keychain::InMemorySecretStore;
    use crate::services::observability::{
        ActivityQuery, ActivityScopeFilter, ObservabilityService,
    };
    use crate::services::settings::SettingsService;
    use tempfile::tempdir;

    #[test]
    fn language_preference_ipc_preserves_legacy_settings_across_restart() {
        use serde_json::{json, Value};
        use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};

        let dir = tempdir().unwrap();
        let settings_path = dir.path().join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"theme":"dark","language":"zh-CN","custom_runtime_paths":{},"future_field":true}"#,
        )
        .unwrap();

        let open_app = || {
            let state = AppState::new_with_secret_store(
                ConfigService::new(dir.path().to_path_buf()).unwrap(),
                ObservabilityService::new(dir.path()).unwrap(),
                SettingsService::new(dir.path().to_path_buf()),
                InMemorySecretStore::shared(),
            );
            mock_builder()
                .manage(state)
                .invoke_handler(tauri::generate_handler![
                    get_settings,
                    get_language_preference,
                    set_language_preference
                ])
                .build(mock_context(noop_assets()))
                .unwrap()
        };

        let app = open_app();
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let request = |command: &str, body: Value| tauri::webview::InvokeRequest {
            cmd: command.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: if cfg!(windows) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: tauri::ipc::InvokeBody::Json(body),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.to_owned(),
        };

        let initial = get_ipc_response(&window, request("get_settings", json!({})))
            .unwrap()
            .deserialize::<AppSettings>()
            .unwrap();
        assert_eq!(initial.language, "zh-CN");
        get_ipc_response(
            &window,
            request("set_language_preference", json!({"language":"fr"})),
        )
        .unwrap();
        assert!(get_ipc_response(
            &window,
            request("set_language_preference", json!({"language":"invalid"})),
        )
        .is_err());
        let persisted: Value =
            serde_json::from_slice(&std::fs::read(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["future_field"], true);
        assert_eq!(persisted["theme"], "dark");

        drop(window);
        drop(app);
        let reopened = open_app();
        let window = tauri::WebviewWindowBuilder::new(&reopened, "main", Default::default())
            .build()
            .unwrap();
        let read = || {
            get_ipc_response(&window, request("get_language_preference", json!({})))
                .unwrap()
                .deserialize::<String>()
                .unwrap()
        };
        assert_eq!(read(), "fr");
        reopened
            .state::<AppState>()
            .settings_service
            .save_user_settings(&initial)
            .unwrap();
        assert_eq!(read(), "fr");
        get_ipc_response(
            &window,
            request("set_language_preference", json!({"language":"system"})),
        )
        .unwrap();
        assert_eq!(read(), "system");

        std::fs::write(&settings_path, br#"{"language":"fr","theme":true}"#).unwrap();
        assert_eq!(read(), "fr");
        get_ipc_response(
            &window,
            request("set_language_preference", json!({"language":"zh"})),
        )
        .unwrap();
        assert_eq!(read(), "zh");

        let original = std::fs::read(&settings_path).unwrap();
        std::fs::write(&settings_path, b"unreadable settings").unwrap();
        assert!(get_ipc_response(
            &window,
            request("set_language_preference", json!({"language":"en"}))
        )
        .is_err());
        assert_eq!(
            std::fs::read(&settings_path).unwrap(),
            b"unreadable settings"
        );
        std::fs::write(&settings_path, original).unwrap();
        assert_eq!(read(), "zh");
    }

    #[test]
    fn changed_setting_keys_reports_names_without_values() {
        let previous = AppSettings::default();
        let mut next = previous.clone();
        next.activity_retention_days = 7;
        next.custom_path = Some("/sensitive/custom/path".to_string());

        assert_eq!(
            changed_setting_keys(&previous, &next),
            vec!["activity_retention_days", "custom_path"]
        );
    }

    #[test]
    fn changed_setting_keys_ignores_unchanged_settings() {
        let settings = AppSettings::default();
        assert!(changed_setting_keys(&settings, &settings).is_empty());
    }

    #[tokio::test]
    async fn stale_ui_notice_snapshot_does_not_produce_settings_activity() {
        let dir = tempdir().unwrap();
        let state = AppState::new_with_secret_store(
            ConfigService::new(dir.path().to_path_buf()).unwrap(),
            ObservabilityService::new(dir.path()).unwrap(),
            SettingsService::new(dir.path().to_path_buf()),
            InMemorySecretStore::shared(),
        );
        state
            .settings_service
            .record_ui_notice_event(
                "mcp-runtime",
                UiNoticePatch {
                    dismissed: true,
                    ..UiNoticePatch::default()
                },
                1_000,
            )
            .unwrap();

        // A Settings page rendered before the dismissal still holds a snapshot without it.
        let mut stale = state.settings_service.load();
        stale.ui_notices = UiNoticeState::default();
        update_settings_core(&state, stale).await.unwrap();

        let activity = state
            .observability
            .query_activity(&ActivityQuery {
                scope: ActivityScopeFilter::ClientOnly,
                ..ActivityQuery::default()
            })
            .unwrap();
        assert_eq!(activity.total, 0);
        assert!(state
            .settings_service
            .load_ui_notice_state()
            .entries
            .contains_key("mcp-runtime"));
    }

    #[tokio::test]
    async fn settings_update_persists_changed_keys_and_retention_activity() {
        let dir = tempdir().unwrap();
        let state = AppState::new_with_secret_store(
            ConfigService::new(dir.path().to_path_buf()).unwrap(),
            ObservabilityService::new(dir.path()).unwrap(),
            SettingsService::new(dir.path().to_path_buf()),
            InMemorySecretStore::shared(),
        );
        let settings = AppSettings {
            activity_retention_days: 7,
            ..AppSettings::default()
        };

        update_settings_core(&state, settings).await.unwrap();

        let activity = state
            .observability
            .query_activity(&ActivityQuery {
                scope: ActivityScopeFilter::ClientOnly,
                ..ActivityQuery::default()
            })
            .unwrap();
        assert_eq!(activity.total, 1);
        assert_eq!(activity.items[0].event_type, "application_settings");
        assert_eq!(activity.items[0].outcome, ActivityOutcome::Succeeded);
        assert_eq!(
            activity.items[0]
                .fields
                .as_ref()
                .and_then(|fields| fields["changed_keys"].as_array())
                .and_then(|keys| keys.first())
                .and_then(serde_json::Value::as_str),
            Some("activity_retention_days")
        );
    }
}
