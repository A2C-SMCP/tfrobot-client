use crate::services::client_computers::{ClientComputersPaths, GlobalConfigFile};
use crate::services::manager_context::ManagerContextKey;
use crate::services::manager_environment::ManagerEnvironment;
use crate::services::storage::{write_json_atomically, AtomicJsonWriteError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

fn default_diagnostic_retention_days() -> u32 {
    7
}

fn default_activity_retention_days() -> u32 {
    30
}

fn default_tool_history_retention_days() -> u32 {
    90
}

pub const MANAGER_SESSION_SCHEMA_VERSION: u32 = 3;
const CHAT_PREFERENCES_SCHEMA_VERSION: u32 = 3;
const UI_NOTICE_SCHEMA_VERSION: u32 = 1;
const MANAGER_ENVIRONMENT_FIELD: &str = "manager_environment";
/// Upper bound for persisted notice entries. The frontend only ever uses a fixed, small set of
/// ids; the cap keeps a buggy caller from growing the user's settings file without bound.
const MAX_UI_NOTICE_ENTRIES: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct ChatPreferences {
    schema_version: u32,
    #[serde(default)]
    entries: Vec<ChatPreferenceEntry>,
}

impl Default for ChatPreferences {
    fn default() -> Self {
        Self {
            schema_version: CHAT_PREFERENCES_SCHEMA_VERSION,
            entries: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChatPreferenceEntry {
    environment: ManagerEnvironment,
    account_id: String,
    organization_id: String,
    employee_id: u64,
    #[serde(default)]
    conversations: std::collections::BTreeMap<u64, String>,
    #[serde(default)]
    platforms: std::collections::BTreeMap<u64, u64>,
    #[serde(default)]
    platform_conversations:
        std::collections::BTreeMap<u64, std::collections::BTreeMap<u64, String>>,
}

impl ChatPreferenceEntry {
    fn matches(&self, context: &ManagerContextKey) -> bool {
        self.environment == context.environment
            && self.account_id == context.account_id
            && self.organization_id == context.organization_id
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub theme: ThemeMode,
    #[serde(default = "system_language", deserialize_with = "deserialize_language")]
    pub language: String,
    #[serde(default)]
    pub diagnostic_log_level: crate::services::observability::DiagnosticLevel,
    #[serde(default = "default_diagnostic_retention_days")]
    pub diagnostic_retention_days: u32,
    #[serde(default = "default_activity_retention_days")]
    pub activity_retention_days: u32,
    #[serde(default = "default_tool_history_retention_days")]
    pub tool_history_retention_days: u32,
    pub custom_runtime_paths: CustomRuntimePaths,
    #[serde(default, deserialize_with = "deserialize_manager_environment")]
    pub manager_environment: ManagerEnvironment,
    #[serde(default, skip_serializing)]
    pub manager_session: Option<ManagerSessionSettings>,
    /// User-configured PATH override. When set, takes priority over auto-detected PATH.
    #[serde(default)]
    pub custom_path: Option<String>,
    /// Preferences that control background application update checks.
    #[serde(default)]
    pub updater: UpdatePreferences,
    /// Machine-level UI notice dismissals and local usage counters.
    #[serde(default, deserialize_with = "deserialize_ui_notices_lenient")]
    pub ui_notices: UiNoticeState,
}

fn system_language() -> String {
    "system".into()
}

fn deserialize_language<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value.as_str().map_or_else(system_language, str::to_owned))
}

fn deserialize_manager_environment<'de, D>(deserializer: D) -> Result<ManagerEnvironment, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(parse_manager_environment(&value).unwrap_or_default())
}

fn parse_manager_environment(value: &serde_json::Value) -> serde_json::Result<ManagerEnvironment> {
    let environment = ManagerEnvironment::deserialize(value)
        .map(ManagerEnvironment::preserve_legacy_test_identity);
    if value.get("custom").is_some() || value.as_str() == Some("custom") {
        return environment;
    }
    Ok(environment.unwrap_or_default())
}

fn manager_environment_from_settings(
    document: &serde_json::Value,
) -> serde_json::Result<ManagerEnvironment> {
    document
        .get(MANAGER_ENVIRONMENT_FIELD)
        .map_or(Ok(ManagerEnvironment::default()), parse_manager_environment)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePreferences {
    /// Unix epoch milliseconds of the last automatic check attempt.
    #[serde(default)]
    pub last_automatic_check_at: Option<i64>,
    /// The version the user explicitly chose to install later.
    #[serde(default)]
    pub deferred_version: Option<String>,
}

/// Local usage record for a single UI notice: when it was first shown, whether the user dismissed
/// it permanently, and how often it was seen or opened from.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UiNoticeEntry {
    #[serde(default)]
    pub first_seen_at: Option<i64>,
    #[serde(default)]
    pub dismissed_at: Option<i64>,
    #[serde(default)]
    pub impressions: u32,
    #[serde(default)]
    pub help_clicks: u32,
}

/// Machine-level UI notice state stored inside `settings.json` next to `theme` and `language`.
/// It is deliberately not account scoped: dismissing a system-permission notice applies to this
/// installation, not to a Manager identity.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UiNoticeState {
    #[serde(default = "default_ui_notice_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub entries: std::collections::BTreeMap<String, UiNoticeEntry>,
}

fn default_ui_notice_schema_version() -> u32 {
    UI_NOTICE_SCHEMA_VERSION
}

impl Default for UiNoticeState {
    fn default() -> Self {
        Self {
            schema_version: UI_NOTICE_SCHEMA_VERSION,
            entries: std::collections::BTreeMap::new(),
        }
    }
}

/// Incremental update applied by the frontend. Counters are deltas because the store batches
/// impressions in memory instead of writing settings on every render.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiNoticePatch {
    /// Only ever sets the dismissal; there is no un-dismiss path.
    #[serde(default)]
    pub dismissed: bool,
    #[serde(default)]
    pub impressions_delta: u32,
    #[serde(default)]
    pub help_clicks_delta: u32,
}

/// `settings.json` is the user's primary configuration file and `load()` falls back to
/// `AppSettings::default()` when any field fails to deserialize. A malformed notice payload must
/// therefore never fail the document: salvage the well-formed entries and drop the rest.
fn deserialize_ui_notices_lenient<'de, D>(deserializer: D) -> Result<UiNoticeState, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let Ok(value) = serde_json::Value::deserialize(deserializer) else {
        return Ok(UiNoticeState::default());
    };
    let Some(object) = value.as_object() else {
        return Ok(UiNoticeState::default());
    };
    let schema_version = object
        .get("schemaVersion")
        .and_then(serde_json::Value::as_u64)
        .and_then(|version| u32::try_from(version).ok())
        .unwrap_or(UI_NOTICE_SCHEMA_VERSION);
    let mut entries = std::collections::BTreeMap::new();
    if let Some(map) = object.get("entries").and_then(serde_json::Value::as_object) {
        for (id, raw_entry) in map {
            if entries.len() >= MAX_UI_NOTICE_ENTRIES {
                break;
            }
            if let Ok(entry) = serde_json::from_value::<UiNoticeEntry>(raw_entry.clone()) {
                entries.insert(id.clone(), entry);
            }
        }
    }
    Ok(UiNoticeState {
        schema_version,
        entries,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Light,
    Dark,
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CustomRuntimePaths {
    pub node: Option<String>,
    pub python: Option<String>,
    pub uv: Option<String>,
    pub pnpm: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManagerSessionSettings {
    pub base_url: String,
    pub user_id: u64,
    pub account_id: u64,
    pub account_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ManagerSessionConfig {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<PersistedManagerSession>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersistedManagerSession {
    pub environment: ManagerEnvironment,
    #[serde(deserialize_with = "super::serde_compat::deserialize_opaque_id")]
    pub user_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_nickname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_phone: Option<String>,
    pub account_id: String,
    pub account_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_nickname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_avatar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub employee_no: Option<String>,
    /// Schema v2 did not persist the complete redacted identity. It is accepted only as a restore
    /// hint; `/auth/me` must fill every optional field before schema v3 is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Vec<String>>,
}

impl PersistedManagerSession {
    pub fn has_complete_identity(&self) -> bool {
        !self.user_id.trim().is_empty()
            && self.user_nickname.is_some()
            && self.user_email.is_some()
            && self.user_phone.is_some()
            && !self.account_id.trim().is_empty()
            && !self.account_name.trim().is_empty()
            && self.account_nickname.is_some()
            && self.account_avatar.is_some()
            && self.employee_no.is_some()
            && self
                .organization_id
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
            && self
                .organization_name
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
            && self
                .organization_type
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
            && self.permissions.is_some()
    }
}

impl Default for ManagerSessionConfig {
    fn default() -> Self {
        Self {
            schema_version: MANAGER_SESSION_SCHEMA_VERSION,
            session: None,
        }
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            language: system_language(),
            diagnostic_log_level: crate::services::observability::DiagnosticLevel::Info,
            diagnostic_retention_days: default_diagnostic_retention_days(),
            activity_retention_days: default_activity_retention_days(),
            tool_history_retention_days: default_tool_history_retention_days(),
            custom_runtime_paths: CustomRuntimePaths::default(),
            manager_environment: ManagerEnvironment::default(),
            manager_session: None,
            custom_path: None,
            updater: UpdatePreferences::default(),
            ui_notices: UiNoticeState::default(),
        }
    }
}

impl AppSettings {
    pub fn normalize(&mut self) {
        self.diagnostic_retention_days = self.diagnostic_retention_days.max(1);
        self.activity_retention_days = self.activity_retention_days.max(1);
        self.tool_history_retention_days = self.tool_history_retention_days.max(1);
    }
}

#[derive(Debug)]
pub struct SettingsService {
    settings_file: PathBuf,
    client_computers_paths: ClientComputersPaths,
    chat_preferences_lock: Mutex<()>,
    settings_lock: Mutex<()>,
}

impl SettingsService {
    pub fn new(app_data_dir: PathBuf) -> Self {
        let client_computers_paths = ClientComputersPaths::from_app_data_dir(&app_data_dir);
        Self::new_with_client_computers_paths(app_data_dir, client_computers_paths)
    }

    pub fn new_with_client_computers_paths(
        app_data_dir: PathBuf,
        client_computers_paths: ClientComputersPaths,
    ) -> Self {
        Self {
            settings_file: app_data_dir.join("settings.json"),
            client_computers_paths,
            chat_preferences_lock: Mutex::new(()),
            settings_lock: Mutex::new(()),
        }
    }

    pub fn load(&self) -> AppSettings {
        let Ok(Some(document)) = self.read_settings_document() else {
            return AppSettings::default();
        };
        Self::decode_settings(&document).unwrap_or_else(|_| AppSettings {
            manager_environment: manager_environment_from_settings(&document).unwrap_or_default(),
            ..AppSettings::default()
        })
    }

    fn read_settings(&self) -> std::io::Result<AppSettings> {
        match self.read_settings_document()? {
            Some(document) => {
                // A full-document update must keep a malformed custom selection available for repair.
                manager_environment_from_settings(&document)?;
                Self::decode_settings(&document).map_err(std::io::Error::other)
            }
            None => Ok(AppSettings::default()),
        }
    }

    fn decode_settings(document: &serde_json::Value) -> serde_json::Result<AppSettings> {
        let mut settings = AppSettings::deserialize(document)?;
        if document.get("activity_retention_days").is_none() {
            if let Some(days) = document
                .get("log_retention_days")
                .and_then(serde_json::Value::as_u64)
                .and_then(|days| u32::try_from(days).ok())
            {
                settings.activity_retention_days = days;
            }
        }
        settings.normalize();
        // Legacy Manager metadata is migration-only and is never an active settings source.
        settings.manager_session = None;
        Ok(settings)
    }

    fn read_settings_document(&self) -> std::io::Result<Option<serde_json::Value>> {
        let content = match fs::read_to_string(&self.settings_file) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // A dangling symlink is an existing setting whose contents are unavailable.
                return match fs::symlink_metadata(&self.settings_file) {
                    Err(metadata) if metadata.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(metadata) => Err(metadata),
                    Ok(_) => Err(error),
                };
            }
            Err(error) => return Err(error),
        };
        let document: serde_json::Value = serde_json::from_str(&content)?;
        if !document.is_object() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "settings.json must contain a JSON object",
            ));
        }
        Ok(Some(document))
    }

    pub(crate) fn manager_environment(&self) -> std::io::Result<ManagerEnvironment> {
        let document = self.read_settings_document()?;
        document
            .as_ref()
            .map_or(
                Ok(ManagerEnvironment::default()),
                manager_environment_from_settings,
            )
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))
    }

    pub fn load_legacy_for_migration(&self) -> Result<AppSettings, ManagerSessionConfigError> {
        if !self.settings_file.exists() {
            return Ok(AppSettings::default());
        }
        let content = fs::read_to_string(&self.settings_file)?;
        if content.trim().is_empty() {
            return Err(ManagerSessionConfigError::EmptyFile(
                self.settings_file.clone(),
            ));
        }
        Ok(serde_json::from_str(&content)?)
    }

    pub(crate) fn clear_legacy_manager_session(&self) -> std::io::Result<()> {
        let _guard = self
            .settings_lock
            .lock()
            .map_err(|_| std::io::Error::other("settings lock is poisoned"))?;
        let Some(serde_json::Value::Object(mut document)) = self.read_settings_document()? else {
            return Ok(());
        };
        if document.remove("manager_session").is_some() {
            write_json_atomically(&self.settings_file, &document).map_err(std::io::Error::other)?;
        }
        Ok(())
    }

    pub fn save(&self, settings: &AppSettings) -> Result<(), std::io::Error> {
        let _guard = self
            .settings_lock
            .lock()
            .map_err(|_| std::io::Error::other("settings lock is poisoned"))?;
        self.save_unlocked(settings)
    }

    /// Save user-editable settings while preserving fields owned by dedicated commands.
    pub fn save_user_settings(
        &self,
        requested: &AppSettings,
    ) -> Result<AppSettings, std::io::Error> {
        let _guard = self
            .settings_lock
            .lock()
            .map_err(|_| std::io::Error::other("settings lock is poisoned"))?;
        let current = self.read_settings()?;
        let mut persisted = requested.clone();
        persisted.language = current.language;
        persisted.manager_environment = current.manager_environment;
        persisted.updater = current.updater;
        persisted.ui_notices = current.ui_notices;
        self.save_unlocked(&persisted)?;
        Ok(persisted)
    }

    pub(crate) fn language_preference(&self) -> std::io::Result<String> {
        Ok(self
            .read_settings_document()?
            .as_ref()
            .and_then(|document| document.get("language"))
            .and_then(serde_json::Value::as_str)
            .map_or_else(system_language, str::to_owned))
    }

    pub(crate) fn set_language_preference(&self, language: &str) -> std::io::Result<()> {
        if !matches!(language, "system" | "zh" | "en" | "fr") {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "unsupported language preference",
            ));
        }
        let _guard = self
            .settings_lock
            .lock()
            .map_err(|_| std::io::Error::other("settings lock is poisoned"))?;
        let mut document = match self.read_settings_document()? {
            Some(document) => document,
            None => serde_json::to_value(AppSettings::default())?,
        };
        document["language"] = serde_json::json!(language);
        match write_json_atomically(&self.settings_file, &document) {
            Err(AtomicJsonWriteError::DirectorySync(error)) => {
                log::warn!("Language preference was replaced, but directory sync failed: {error}");
                Ok(())
            }
            result => result.map_err(std::io::Error::other),
        }
    }

    pub(crate) fn set_manager_environment(
        &self,
        environment: ManagerEnvironment,
    ) -> Result<(), std::io::Error> {
        let _guard = self
            .settings_lock
            .lock()
            .map_err(|_| std::io::Error::other("settings lock is poisoned"))?;
        let mut document = match self.read_settings_document()? {
            Some(document) => document,
            None => serde_json::to_value(AppSettings::default())?,
        };
        document[MANAGER_ENVIRONMENT_FIELD] = serde_json::to_value(environment)?;
        write_json_atomically(&self.settings_file, &document).map_err(std::io::Error::other)
    }

    /// Atomically claim the next automatic update check for this installation.
    ///
    /// The timestamp is persisted before the network request starts so repeated launches during
    /// an outage cannot turn startup into an implicit polling loop.
    pub fn claim_automatic_update_check(
        &self,
        now_ms: i64,
        interval_ms: i64,
    ) -> Result<bool, std::io::Error> {
        let _guard = self
            .settings_lock
            .lock()
            .map_err(|_| std::io::Error::other("settings lock is poisoned"))?;
        let mut settings = self.read_settings()?;
        if settings
            .updater
            .last_automatic_check_at
            .is_some_and(|last| now_ms.saturating_sub(last) < interval_ms)
        {
            return Ok(false);
        }
        settings.updater.last_automatic_check_at = Some(now_ms);
        self.save_unlocked(&settings)?;
        Ok(true)
    }

    pub fn set_deferred_update_version(
        &self,
        version: Option<String>,
    ) -> Result<(), std::io::Error> {
        let _guard = self
            .settings_lock
            .lock()
            .map_err(|_| std::io::Error::other("settings lock is poisoned"))?;
        let mut settings = self.read_settings()?;
        settings.updater.deferred_version = version;
        self.save_unlocked(&settings)
    }

    pub fn load_ui_notice_state(&self) -> UiNoticeState {
        self.load().ui_notices
    }

    /// Test-only convenience over [`Self::record_ui_notice_events`] for single-notice cases.
    #[cfg(test)]
    pub fn record_ui_notice_event(
        &self,
        id: &str,
        patch: UiNoticePatch,
        now_ms: i64,
    ) -> Result<UiNoticeState, std::io::Error> {
        self.record_ui_notice_events(
            &std::collections::BTreeMap::from([(id.to_string(), patch)]),
            now_ms,
        )
    }

    /// Merge notice patches under the settings lock so concurrent callers cannot overwrite each
    /// other, and so notice writes never go through the full-document `update_settings` path.
    ///
    /// The frontend batches impressions in memory; taking the lock once for the whole batch keeps
    /// that from turning into one `settings.json` rewrite per notice.
    pub fn record_ui_notice_events(
        &self,
        updates: &std::collections::BTreeMap<String, UiNoticePatch>,
        now_ms: i64,
    ) -> Result<UiNoticeState, std::io::Error> {
        let _guard = self
            .settings_lock
            .lock()
            .map_err(|_| std::io::Error::other("settings lock is poisoned"))?;
        let mut settings = self.read_settings()?;
        let additions = updates
            .keys()
            .filter(|id| !settings.ui_notices.entries.contains_key(*id))
            .count();
        if settings.ui_notices.entries.len() + additions > MAX_UI_NOTICE_ENTRIES {
            return Err(std::io::Error::other("too many UI notice entries"));
        }
        for (id, patch) in updates {
            let entry = settings.ui_notices.entries.entry(id.clone()).or_default();
            if entry.first_seen_at.is_none() {
                entry.first_seen_at = Some(now_ms);
            }
            if patch.dismissed {
                entry.dismissed_at.get_or_insert(now_ms);
            }
            entry.impressions = entry.impressions.saturating_add(patch.impressions_delta);
            entry.help_clicks = entry.help_clicks.saturating_add(patch.help_clicks_delta);
        }
        let state = settings.ui_notices.clone();
        self.save_unlocked(&settings)?;
        Ok(state)
    }

    fn save_unlocked(&self, settings: &AppSettings) -> Result<(), std::io::Error> {
        write_json_atomically(&self.settings_file, settings).map_err(std::io::Error::other)
    }

    pub fn load_global_manager_session(
        &self,
    ) -> Result<ManagerSessionConfig, ManagerSessionConfigError> {
        let path = self.global_manager_session_path();
        if !path.exists() {
            return Ok(ManagerSessionConfig::default());
        }
        let content = fs::read_to_string(&path)?;
        if content.trim().is_empty() {
            return Err(ManagerSessionConfigError::EmptyFile(path));
        }
        let value: serde_json::Value = serde_json::from_str(&content)?;
        let stored_version = value
            .get("schema_version")
            .and_then(serde_json::Value::as_u64);
        if stored_version == Some(1) {
            // Schema v1 stored an arbitrary base URL and numeric database account ID. Both are
            // incompatible with the environment-scoped, opaque-ID auth contract, so fail closed
            // and require one fresh login instead of reviving ambiguous credentials.
            return Ok(ManagerSessionConfig::default());
        }
        // Historical Beta was a separate credential scope. Discard its restore hint before
        // deserialization: the new beta -> prod request alias must not revive those credentials.
        if matches!(stored_version, Some(2 | 3))
            && value
                .pointer("/session/environment")
                .and_then(serde_json::Value::as_str)
                == Some("beta")
        {
            return Ok(ManagerSessionConfig::default());
        }
        let mut config: ManagerSessionConfig = serde_json::from_value(value)?;
        if stored_version == Some(2) {
            // Schema v2 is not authenticated context: it has no organization identity. Preserve
            // it only long enough for restore to validate the JWT against live `/auth/me`.
            return Ok(config);
        }
        validate_manager_session_schema(&config)?;
        if config
            .session
            .as_ref()
            .is_some_and(|session| !session.has_complete_identity())
        {
            // Some pre-release schema-v3 clients persisted only the scoped identity fields. Treat
            // that metadata exactly like a v2 restore hint: it grants no authority by itself and
            // must be replaced from a successful live `/auth/me` response before use.
            config.schema_version = 2;
            return Ok(config);
        }
        validate_complete_manager_session(&config)?;
        Ok(config)
    }

    pub fn save_global_manager_session(
        &self,
        config: &ManagerSessionConfig,
    ) -> Result<(), ManagerSessionConfigError> {
        validate_manager_session_schema(config)?;
        validate_complete_manager_session(config)?;
        write_json_atomically(&self.global_manager_session_path(), config)?;
        Ok(())
    }

    pub fn global_manager_session_path(&self) -> PathBuf {
        self.client_computers_paths
            .global_config(GlobalConfigFile::ManagerSession)
    }

    pub fn load_recent_chat_employee(
        &self,
        context: &ManagerContextKey,
    ) -> Result<Option<u64>, ChatPreferencesError> {
        let _guard = self
            .chat_preferences_lock
            .lock()
            .map_err(|_| ChatPreferencesError::LockPoisoned)?;
        Ok(self
            .load_chat_preferences_unlocked()?
            .entries
            .into_iter()
            .find(|entry| entry.matches(context))
            .map(|entry| entry.employee_id))
    }

    pub fn save_recent_chat_employee(
        &self,
        context: &ManagerContextKey,
        employee_id: u64,
    ) -> Result<(), ChatPreferencesError> {
        let _guard = self
            .chat_preferences_lock
            .lock()
            .map_err(|_| ChatPreferencesError::LockPoisoned)?;
        let mut preferences = self.load_chat_preferences_unlocked()?;
        if let Some(entry) = preferences
            .entries
            .iter_mut()
            .find(|entry| entry.matches(context))
        {
            entry.employee_id = employee_id;
        } else {
            preferences.entries.push(ChatPreferenceEntry {
                environment: context.environment.clone(),
                account_id: context.account_id.clone(),
                organization_id: context.organization_id.clone(),
                employee_id,
                conversations: Default::default(),
                platforms: Default::default(),
                platform_conversations: Default::default(),
            });
        }
        write_json_atomically(&self.chat_preferences_path(), &preferences)?;
        Ok(())
    }

    pub fn load_recent_chat_conversation(
        &self,
        context: &ManagerContextKey,
        employee_id: u64,
    ) -> Result<Option<String>, ChatPreferencesError> {
        let _guard = self
            .chat_preferences_lock
            .lock()
            .map_err(|_| ChatPreferencesError::LockPoisoned)?;
        Ok(self
            .load_chat_preferences_unlocked()?
            .entries
            .iter()
            .find(|entry| entry.matches(context))
            .and_then(|entry| entry.conversations.get(&employee_id).cloned()))
    }

    pub fn save_recent_chat_conversation(
        &self,
        context: &ManagerContextKey,
        employee_id: u64,
        conversation_id: &str,
    ) -> Result<(), ChatPreferencesError> {
        let _guard = self
            .chat_preferences_lock
            .lock()
            .map_err(|_| ChatPreferencesError::LockPoisoned)?;
        let mut preferences = self.load_chat_preferences_unlocked()?;
        let index = preferences
            .entries
            .iter()
            .position(|entry| entry.matches(context));
        let entry = match index {
            Some(index) => &mut preferences.entries[index],
            None => {
                preferences.entries.push(ChatPreferenceEntry {
                    environment: context.environment.clone(),
                    account_id: context.account_id.clone(),
                    organization_id: context.organization_id.clone(),
                    employee_id,
                    conversations: Default::default(),
                    platforms: Default::default(),
                    platform_conversations: Default::default(),
                });
                preferences.entries.last_mut().expect("inserted preference")
            }
        };
        entry.employee_id = employee_id;
        entry
            .conversations
            .insert(employee_id, conversation_id.to_owned());
        write_json_atomically(&self.chat_preferences_path(), &preferences)?;
        Ok(())
    }

    pub fn load_chat_platform_state(
        &self,
        context: &ManagerContextKey,
        employee_id: u64,
        platform_id: Option<u64>,
    ) -> Result<(Option<u64>, Option<String>), ChatPreferencesError> {
        let _guard = self
            .chat_preferences_lock
            .lock()
            .map_err(|_| ChatPreferencesError::LockPoisoned)?;
        let preferences = self.load_chat_preferences_unlocked()?;
        let entry = preferences
            .entries
            .iter()
            .find(|entry| entry.matches(context));
        Ok(entry
            .map(|entry| {
                (
                    entry.platforms.get(&employee_id).copied(),
                    platform_id.and_then(|id| {
                        entry
                            .platform_conversations
                            .get(&employee_id)?
                            .get(&id)
                            .cloned()
                    }),
                )
            })
            .unwrap_or_default())
    }

    pub fn save_chat_platform_state(
        &self,
        context: &ManagerContextKey,
        employee_id: u64,
        platform_id: u64,
        conversation_id: Option<&str>,
    ) -> Result<(), ChatPreferencesError> {
        let _guard = self
            .chat_preferences_lock
            .lock()
            .map_err(|_| ChatPreferencesError::LockPoisoned)?;
        let mut preferences = self.load_chat_preferences_unlocked()?;
        let index = preferences
            .entries
            .iter()
            .position(|entry| entry.matches(context))
            .unwrap_or_else(|| {
                preferences.entries.push(ChatPreferenceEntry {
                    environment: context.environment.clone(),
                    account_id: context.account_id.clone(),
                    organization_id: context.organization_id.clone(),
                    employee_id,
                    conversations: Default::default(),
                    platforms: Default::default(),
                    platform_conversations: Default::default(),
                });
                preferences.entries.len() - 1
            });
        let entry = &mut preferences.entries[index];
        if let Some(id) = conversation_id {
            entry
                .platform_conversations
                .entry(employee_id)
                .or_default()
                .insert(platform_id, id.to_owned());
        } else {
            entry.platforms.insert(employee_id, platform_id);
        }
        write_json_atomically(&self.chat_preferences_path(), &preferences)?;
        Ok(())
    }

    fn load_chat_preferences_unlocked(&self) -> Result<ChatPreferences, ChatPreferencesError> {
        let path = self.chat_preferences_path();
        if !path.exists() {
            return Ok(ChatPreferences::default());
        }
        let mut value: serde_json::Value = serde_json::from_str(&fs::read_to_string(path)?)?;
        if matches!(
            value
                .get("schema_version")
                .and_then(serde_json::Value::as_u64),
            Some(1 | 2)
        ) {
            if let Some(entries) = value
                .get_mut("entries")
                .and_then(serde_json::Value::as_array_mut)
            {
                entries.retain(|entry| {
                    entry.get("environment").and_then(serde_json::Value::as_str) != Some("beta")
                });
            }
        }
        let mut preferences: ChatPreferences = serde_json::from_value(value)?;
        if !matches!(
            preferences.schema_version,
            1 | 2 | CHAT_PREFERENCES_SCHEMA_VERSION
        ) {
            return Err(ChatPreferencesError::UnsupportedSchemaVersion {
                expected: CHAT_PREFERENCES_SCHEMA_VERSION,
                actual: preferences.schema_version,
            });
        }
        preferences.schema_version = CHAT_PREFERENCES_SCHEMA_VERSION;
        Ok(preferences)
    }

    fn chat_preferences_path(&self) -> PathBuf {
        self.client_computers_paths
            .global_config(GlobalConfigFile::ChatPreferences)
    }

    pub fn legacy_settings_path(&self) -> &std::path::Path {
        &self.settings_file
    }
}

fn validate_manager_session_schema(
    config: &ManagerSessionConfig,
) -> Result<(), ManagerSessionConfigError> {
    // Schema v2 remains writable only so the startup configuration migration can preserve an
    // existing restore hint. The Manager Context upgrades it to v3 after live `/auth/me` checks.
    if !matches!(config.schema_version, 2 | MANAGER_SESSION_SCHEMA_VERSION) {
        return Err(ManagerSessionConfigError::UnsupportedSchemaVersion {
            expected: MANAGER_SESSION_SCHEMA_VERSION,
            actual: config.schema_version,
        });
    }
    Ok(())
}

fn validate_complete_manager_session(
    config: &ManagerSessionConfig,
) -> Result<(), ManagerSessionConfigError> {
    if config.schema_version == MANAGER_SESSION_SCHEMA_VERSION
        && config
            .session
            .as_ref()
            .is_some_and(|session| !session.has_complete_identity())
    {
        return Err(ManagerSessionConfigError::IncompleteContext);
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum ManagerSessionConfigError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error(transparent)]
    AtomicJsonWrite(#[from] AtomicJsonWriteError),

    #[error("manager session config is empty: {0}")]
    EmptyFile(PathBuf),

    #[error("unsupported manager session schema version {actual}; expected {expected}")]
    UnsupportedSchemaVersion { expected: u32, actual: u32 },

    #[error("Manager session metadata is missing complete user, account, organization, or permission identity")]
    IncompleteContext,
}

#[derive(Debug, thiserror::Error)]
pub enum ChatPreferencesError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error(transparent)]
    AtomicJsonWrite(#[from] AtomicJsonWriteError),

    #[error("unsupported chat preferences schema version {actual}; expected {expected}")]
    UnsupportedSchemaVersion { expected: u32, actual: u32 },

    #[error("chat preferences lock is poisoned")]
    LockPoisoned,
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn setup() -> (SettingsService, tempfile::TempDir) {
        let tmp = tempdir().unwrap();
        let svc = SettingsService::new(tmp.path().to_path_buf());
        (svc, tmp)
    }

    #[test]
    fn missing_or_invalid_manager_environment_defaults_to_prod_without_resetting_other_settings() {
        let (service, dir) = setup();
        assert_eq!(
            service.manager_environment().unwrap(),
            ManagerEnvironment::Prod
        );
        for invalid in [
            None,
            Some(serde_json::json!("demo")),
            Some(serde_json::json!(42)),
        ] {
            let mut document = serde_json::to_value(AppSettings::default()).unwrap();
            document["language"] = serde_json::json!("zh");
            document
                .as_object_mut()
                .unwrap()
                .remove("manager_environment");
            if let Some(invalid) = invalid {
                document["manager_environment"] = invalid;
            }
            std::fs::write(dir.path().join("settings.json"), document.to_string()).unwrap();
            let loaded = service.load();
            assert_eq!(loaded.manager_environment, ManagerEnvironment::Prod);
            assert_eq!(
                service.manager_environment().unwrap(),
                ManagerEnvironment::Prod
            );
            assert_eq!(loaded.language, "zh");
        }
    }

    #[test]
    fn setting_manager_environment_only_updates_the_environment_field() {
        let (service, _dir) = setup();
        let mut document = serde_json::json!({
            "theme": 17,
            "language": "zh",
            "manager_environment": "test",
            "future_setting": { "enabled": true }
        });
        fs::write(&service.settings_file, document.to_string()).unwrap();
        assert_eq!(
            service.manager_environment().unwrap(),
            ManagerEnvironment::Test
        );
        assert_eq!(service.load().manager_environment, ManagerEnvironment::Test);

        service
            .set_manager_environment(ManagerEnvironment::Staging)
            .unwrap();
        document["manager_environment"] = serde_json::json!("staging");
        assert!(service.claim_automatic_update_check(100, 10).is_err());
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&service.settings_file).unwrap()).unwrap();
        assert_eq!(saved, document);
    }

    #[test]
    fn malformed_settings_cannot_be_used_for_sign_in_or_overwritten_by_setting_updates() {
        let (service, _dir) = setup();
        for content in ["{ broken json", "[]"] {
            fs::write(&service.settings_file, content).unwrap();
            assert!(service.manager_environment().is_err());
            assert!(service
                .set_manager_environment(ManagerEnvironment::Test)
                .is_err());
            assert!(service.claim_automatic_update_check(100, 10).is_err());
            assert_eq!(fs::read_to_string(&service.settings_file).unwrap(), content);
        }
    }

    #[cfg(unix)]
    #[test]
    fn missing_settings_symlink_target_does_not_default_or_replace_the_link() {
        let (service, dir) = setup();
        let target = dir.path().join("unavailable.json");
        std::os::unix::fs::symlink(&target, &service.settings_file).unwrap();

        assert!(service.manager_environment().is_err());
        assert!(service
            .set_manager_environment(ManagerEnvironment::Test)
            .is_err());
        assert!(service.claim_automatic_update_check(100, 10).is_err());
        assert_eq!(fs::read_link(&service.settings_file).unwrap(), target);
    }

    #[test]
    fn stale_settings_save_preserves_manager_environment_and_other_preferences() {
        let (service, dir) = setup();
        let mut stale = service.load();
        service
            .set_manager_environment(ManagerEnvironment::Test)
            .unwrap();
        stale.diagnostic_retention_days = 14;
        service.save_user_settings(&stale).unwrap();
        let reopened = SettingsService::new(dir.path().to_path_buf()).load();
        assert_eq!(reopened.manager_environment, ManagerEnvironment::Test);
        assert_eq!(reopened.diagnostic_retention_days, 14);
    }

    #[test]
    fn chat_platform_preferences_survive_restart_and_isolate_all_scopes() {
        let (svc, tmp) = setup();
        let context = ManagerContextKey {
            environment: ManagerEnvironment::Staging,
            account_id: "account-a".into(),
            organization_id: "org-a".into(),
        };
        svc.save_recent_chat_conversation(&context, 42, "legacy-unknown-platform")
            .unwrap();
        assert_eq!(
            svc.load_chat_platform_state(&context, 42, Some(1)).unwrap(),
            (None, None)
        );
        svc.save_chat_platform_state(&context, 42, 1, None).unwrap();
        svc.save_chat_platform_state(&context, 42, 1, Some("platform-one"))
            .unwrap();
        svc.save_chat_platform_state(&context, 42, 2, Some("platform-two"))
            .unwrap();
        // Saving a late conversation selection must not change the selected platform.
        assert_eq!(
            svc.load_chat_platform_state(&context, 42, Some(2)).unwrap(),
            (Some(1), Some("platform-two".into()))
        );
        let reopened = SettingsService::new(tmp.path().to_path_buf());
        assert_eq!(
            reopened
                .load_chat_platform_state(&context, 42, Some(1))
                .unwrap(),
            (Some(1), Some("platform-one".into()))
        );
        assert_eq!(
            reopened
                .load_chat_platform_state(&context, 43, Some(1))
                .unwrap(),
            (None, None)
        );
        for other in [
            ManagerContextKey {
                account_id: "account-b".into(),
                ..context.clone()
            },
            ManagerContextKey {
                organization_id: "org-b".into(),
                ..context.clone()
            },
            ManagerContextKey {
                environment: ManagerEnvironment::Prod,
                ..context.clone()
            },
        ] {
            assert_eq!(
                reopened
                    .load_chat_platform_state(&other, 42, Some(1))
                    .unwrap(),
                (None, None)
            );
        }
    }

    #[test]
    fn test_load_default_settings() {
        let (svc, _tmp) = setup();
        let settings = svc.load();
        assert_eq!(settings.language, "system");
        assert_eq!(settings.activity_retention_days, 30);
        assert!(matches!(settings.theme, ThemeMode::System));
    }

    #[test]
    fn test_save_and_load_roundtrip() {
        let (svc, _tmp) = setup();
        let mut settings = svc.load();
        settings.language = "zh".to_string();
        settings.activity_retention_days = 7;
        settings.theme = ThemeMode::Dark;
        svc.save(&settings).unwrap();

        let loaded = svc.load();
        assert_eq!(loaded.language, "zh");
        assert_eq!(loaded.activity_retention_days, 7);
        assert!(matches!(loaded.theme, ThemeMode::Dark));
    }

    #[test]
    fn automatic_update_check_is_claimed_once_per_interval() {
        let (svc, _tmp) = setup();
        assert!(svc.claim_automatic_update_check(1_000, 86_400_000).unwrap());
        assert!(!svc
            .claim_automatic_update_check(1_000 + 86_400_000 - 1, 86_400_000)
            .unwrap());
        assert!(svc
            .claim_automatic_update_check(1_000 + 86_400_000, 86_400_000)
            .unwrap());
        assert_eq!(svc.load().updater.last_automatic_check_at, Some(86_401_000));
    }

    #[test]
    fn deferred_update_version_survives_settings_roundtrip() {
        let (svc, _tmp) = setup();
        svc.set_deferred_update_version(Some("0.3.0".to_string()))
            .unwrap();
        assert_eq!(
            svc.load().updater.deferred_version.as_deref(),
            Some("0.3.0")
        );
    }

    #[test]
    fn ui_notice_counters_accumulate_and_dismissal_sticks() {
        let (svc, _tmp) = setup();
        svc.record_ui_notice_event(
            "mcp-runtime",
            UiNoticePatch {
                impressions_delta: 2,
                ..UiNoticePatch::default()
            },
            1_000,
        )
        .unwrap();

        let state = svc
            .record_ui_notice_event(
                "mcp-runtime",
                UiNoticePatch {
                    dismissed: true,
                    impressions_delta: 3,
                    help_clicks_delta: 1,
                },
                2_000,
            )
            .unwrap();
        let entry = state.entries.get("mcp-runtime").unwrap();
        assert_eq!(entry.first_seen_at, Some(1_000));
        assert_eq!(entry.dismissed_at, Some(2_000));
        assert_eq!(entry.impressions, 5);
        assert_eq!(entry.help_clicks, 1);

        let repeated = svc
            .record_ui_notice_event(
                "mcp-runtime",
                UiNoticePatch {
                    dismissed: true,
                    ..UiNoticePatch::default()
                },
                3_000,
            )
            .unwrap();
        assert_eq!(
            repeated.entries.get("mcp-runtime").unwrap().dismissed_at,
            Some(2_000)
        );
    }

    #[test]
    fn user_settings_save_preserves_ui_notice_state() {
        let (svc, _tmp) = setup();
        svc.record_ui_notice_event(
            "mcp-runtime",
            UiNoticePatch {
                dismissed: true,
                ..UiNoticePatch::default()
            },
            1_000,
        )
        .unwrap();

        // Simulate a Settings page that was rendered before the dismissal happened.
        let mut stale = svc.load();
        stale.ui_notices = UiNoticeState::default();
        stale.diagnostic_retention_days = 14;
        svc.save_user_settings(&stale).unwrap();

        let loaded = svc.load();
        assert!(loaded.ui_notices.entries.contains_key("mcp-runtime"));
        assert_eq!(loaded.diagnostic_retention_days, 14);
    }

    #[test]
    fn corrupt_ui_notices_field_does_not_reset_other_settings() {
        let (svc, _tmp) = setup();
        std::fs::write(
            svc.legacy_settings_path(),
            r#"{
              "theme": "dark",
              "language": "zh",
              "custom_runtime_paths": {},
              "ui_notices": "not-an-object"
            }"#,
        )
        .unwrap();

        let settings = svc.load();
        assert!(matches!(settings.theme, ThemeMode::Dark));
        assert_eq!(settings.language, "zh");
        assert_eq!(settings.ui_notices.schema_version, UI_NOTICE_SCHEMA_VERSION);
        assert!(settings.ui_notices.entries.is_empty());
    }

    #[test]
    fn corrupt_ui_notice_entries_are_dropped_individually() {
        let (svc, _tmp) = setup();
        std::fs::write(
            svc.legacy_settings_path(),
            r#"{
              "theme": "dark",
              "language": "zh",
              "custom_runtime_paths": {},
              "ui_notices": {
                "schemaVersion": 1,
                "entries": {
                  "mcp-runtime": { "dismissedAt": 5, "impressions": 2 },
                  "broken": 42
                }
              }
            }"#,
        )
        .unwrap();

        let settings = svc.load();
        assert_eq!(settings.ui_notices.entries.len(), 1);
        let entry = settings.ui_notices.entries.get("mcp-runtime").unwrap();
        assert_eq!(entry.dismissed_at, Some(5));
        assert_eq!(entry.impressions, 2);
        assert_eq!(entry.first_seen_at, None);
    }

    #[test]
    fn ui_notice_batch_write_merges_every_entry() {
        let (svc, _tmp) = setup();
        svc.record_ui_notice_events(
            &std::collections::BTreeMap::from([
                (
                    "mcp-runtime".to_string(),
                    UiNoticePatch {
                        impressions_delta: 1,
                        ..UiNoticePatch::default()
                    },
                ),
                (
                    "remote-control-security".to_string(),
                    UiNoticePatch {
                        dismissed: true,
                        ..UiNoticePatch::default()
                    },
                ),
            ]),
            1_000,
        )
        .unwrap();

        let state = svc.load_ui_notice_state();
        assert_eq!(state.entries.len(), 2);
        assert_eq!(state.entries["mcp-runtime"].impressions, 1);
        assert_eq!(
            state.entries["remote-control-security"].dismissed_at,
            Some(1_000)
        );
        assert!(state
            .entries
            .values()
            .all(|entry| entry.first_seen_at == Some(1_000)));
    }

    #[test]
    fn ui_notice_entries_are_capped() {
        let (svc, _tmp) = setup();
        for index in 0..MAX_UI_NOTICE_ENTRIES {
            svc.record_ui_notice_event(&format!("notice-{index}"), UiNoticePatch::default(), 1_000)
                .unwrap();
        }

        assert!(svc
            .record_ui_notice_event("notice-overflow", UiNoticePatch::default(), 1_000)
            .is_err());
        assert!(svc
            .record_ui_notice_event("notice-0", UiNoticePatch::default(), 1_000)
            .is_ok());
    }

    #[test]
    fn user_settings_save_preserves_newer_updater_state() {
        let (svc, _tmp) = setup();
        let mut current = svc.load();
        current.updater.last_automatic_check_at = Some(1234);
        current.updater.deferred_version = Some("0.3.0".to_string());
        svc.save(&current).unwrap();

        let mut stale = svc.load();
        stale.updater.last_automatic_check_at = None;
        stale.updater.deferred_version = None;
        stale.diagnostic_retention_days = 14;
        svc.save_user_settings(&stale).unwrap();

        let persisted = svc.load();
        assert_eq!(persisted.diagnostic_retention_days, 14);
        assert_eq!(persisted.updater.last_automatic_check_at, Some(1234));
        assert_eq!(persisted.updater.deferred_version.as_deref(), Some("0.3.0"));
    }

    #[test]
    fn test_load_missing_file_returns_defaults() {
        let (svc, _tmp) = setup();
        let settings = svc.load();
        assert_eq!(settings.language, "system");
    }

    #[test]
    fn test_load_corrupted_file_returns_defaults() {
        let (svc, tmp) = setup();
        fs::write(tmp.path().join("settings.json"), "invalid json").unwrap();
        let settings = svc.load();
        // Should fall back to defaults
        assert_eq!(settings.language, "system");
    }

    #[test]
    fn migrates_legacy_log_retention_to_activity_retention() {
        let (svc, tmp) = setup();
        fs::write(
            tmp.path().join("settings.json"),
            r#"{"theme":"system","language":"en","log_retention_days":7,"custom_runtime_paths":{}}"#,
        )
        .unwrap();

        assert_eq!(svc.load().activity_retention_days, 7);
    }

    #[test]
    fn clamps_zero_retention_from_persisted_settings() {
        let (svc, tmp) = setup();
        fs::write(
            tmp.path().join("settings.json"),
            r#"{"theme":"system","language":"en","diagnostic_retention_days":0,"activity_retention_days":0,"tool_history_retention_days":0,"custom_runtime_paths":{}}"#,
        )
        .unwrap();

        let settings = svc.load();
        assert_eq!(settings.diagnostic_retention_days, 1);
        assert_eq!(settings.activity_retention_days, 1);
        assert_eq!(settings.tool_history_retention_days, 1);
    }

    #[test]
    fn test_custom_runtime_paths() {
        let (svc, _tmp) = setup();
        let mut settings = svc.load();
        settings.custom_runtime_paths.node = Some("/usr/local/bin/node".to_string());
        svc.save(&settings).unwrap();

        let loaded = svc.load();
        assert_eq!(
            loaded.custom_runtime_paths.node.as_deref(),
            Some("/usr/local/bin/node")
        );
    }

    fn chat_context(
        environment: ManagerEnvironment,
        account_id: &str,
        organization_id: &str,
    ) -> ManagerContextKey {
        ManagerContextKey {
            environment,
            account_id: account_id.into(),
            organization_id: organization_id.into(),
        }
    }

    #[test]
    fn recent_chat_employee_roundtrips_and_isolates_manager_contexts() {
        let (svc, _tmp) = setup();
        let account_a = chat_context(ManagerEnvironment::Staging, "account-a", "organization-1");
        let account_b = chat_context(ManagerEnvironment::Staging, "account-b", "organization-1");
        let organization_b =
            chat_context(ManagerEnvironment::Staging, "account-a", "organization-2");
        let production = chat_context(ManagerEnvironment::Prod, "account-a", "organization-1");

        assert_eq!(svc.load_recent_chat_employee(&account_a).unwrap(), None);
        svc.save_recent_chat_employee(&account_a, 42).unwrap();
        svc.save_recent_chat_employee(&account_b, 77).unwrap();
        svc.save_recent_chat_employee(&organization_b, 88).unwrap();

        assert_eq!(svc.load_recent_chat_employee(&account_a).unwrap(), Some(42));
        assert_eq!(svc.load_recent_chat_employee(&account_b).unwrap(), Some(77));
        assert_eq!(
            svc.load_recent_chat_employee(&organization_b).unwrap(),
            Some(88)
        );
        assert_eq!(svc.load_recent_chat_employee(&production).unwrap(), None);

        svc.save_recent_chat_employee(&account_a, 43).unwrap();
        assert_eq!(svc.load_recent_chat_employee(&account_a).unwrap(), Some(43));
    }

    #[test]
    fn conversation_preferences_survive_restart_and_preserve_other_robots_and_identities() {
        let (svc, tmp) = setup();
        let context = chat_context(ManagerEnvironment::Staging, "a", "org");
        svc.save_recent_chat_conversation(&context, 42, "second-page")
            .unwrap();
        svc.save_recent_chat_conversation(&context, 43, "other-robot")
            .unwrap();
        svc.save_recent_chat_employee(&context, 42).unwrap();
        drop(svc);
        let reopened = SettingsService::new(tmp.path().to_path_buf());
        assert_eq!(
            reopened.load_recent_chat_employee(&context).unwrap(),
            Some(42)
        );
        assert_eq!(
            reopened
                .load_recent_chat_conversation(&context, 42)
                .unwrap()
                .as_deref(),
            Some("second-page")
        );
        assert_eq!(
            reopened
                .load_recent_chat_conversation(&context, 43)
                .unwrap()
                .as_deref(),
            Some("other-robot")
        );
        for other in [
            chat_context(ManagerEnvironment::Prod, "a", "org"),
            chat_context(ManagerEnvironment::Staging, "b", "org"),
            chat_context(ManagerEnvironment::Staging, "a", "other"),
        ] {
            assert_eq!(
                reopened.load_recent_chat_conversation(&other, 42).unwrap(),
                None
            );
        }
    }

    #[test]
    fn conversation_preferences_upgrade_v1_without_losing_the_recent_robot() {
        let (svc, _tmp) = setup();
        let context = chat_context(ManagerEnvironment::Staging, "a", "org");
        std::fs::create_dir_all(svc.chat_preferences_path().parent().unwrap()).unwrap();
        std::fs::write(svc.chat_preferences_path(),
            r#"{"schema_version":1,"entries":[{"environment":"staging","accountId":"a","organizationId":"org","employeeId":42}]}"#).unwrap();
        assert_eq!(svc.load_recent_chat_employee(&context).unwrap(), Some(42));
        assert_eq!(
            svc.load_recent_chat_conversation(&context, 42).unwrap(),
            None
        );
        svc.save_recent_chat_conversation(&context, 42, "history")
            .unwrap();
        let stored: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(svc.chat_preferences_path()).unwrap())
                .unwrap();
        assert_eq!(stored["schema_version"], CHAT_PREFERENCES_SCHEMA_VERSION);
        assert_eq!(
            svc.load_recent_chat_conversation(&context, 42)
                .unwrap()
                .as_deref(),
            Some("history")
        );
    }

    #[test]
    fn recent_chat_employee_rejects_unsupported_or_corrupt_preferences() {
        let (svc, _tmp) = setup();
        let context = chat_context(ManagerEnvironment::Prod, "account-a", "organization-1");
        std::fs::create_dir_all(svc.chat_preferences_path().parent().unwrap()).unwrap();
        std::fs::write(
            svc.chat_preferences_path(),
            r#"{"schema_version":99,"entries":[]}"#,
        )
        .unwrap();

        assert!(matches!(
            svc.load_recent_chat_employee(&context),
            Err(ChatPreferencesError::UnsupportedSchemaVersion { actual: 99, .. })
        ));

        std::fs::write(svc.chat_preferences_path(), "not json").unwrap();
        assert!(matches!(
            svc.load_recent_chat_employee(&context),
            Err(ChatPreferencesError::Json(_))
        ));
    }

    #[test]
    fn normal_settings_save_does_not_recreate_legacy_manager_session() {
        let (svc, _tmp) = setup();
        let mut settings = svc.load();
        settings.manager_session = Some(ManagerSessionSettings {
            base_url: "https://manager.example.com".to_string(),
            user_id: 7,
            account_id: 42,
            account_name: "client_uat".to_string(),
        });
        svc.save(&settings).unwrap();

        assert!(svc.load().manager_session.is_none());
        assert!(!std::fs::read_to_string(svc.legacy_settings_path())
            .unwrap()
            .contains("manager_session"));
    }

    #[test]
    fn strict_legacy_loader_reads_manager_session_and_rejects_corruption() {
        let (svc, _tmp) = setup();
        std::fs::write(
            svc.legacy_settings_path(),
            r#"{
                "theme":"system",
                "language":"en",
                "log_retention_days":30,
                "custom_runtime_paths":{},
                "manager_session":{
                    "baseUrl":"https://manager.example.com",
                    "userId":7,
                    "accountId":42,
                    "accountName":"client_uat"
                }
            }"#,
        )
        .unwrap();
        assert_eq!(
            svc.load_legacy_for_migration()
                .unwrap()
                .manager_session
                .unwrap()
                .account_id,
            42
        );

        std::fs::write(svc.legacy_settings_path(), "not json").unwrap();
        assert!(matches!(
            svc.load_legacy_for_migration().unwrap_err(),
            ManagerSessionConfigError::Json(_)
        ));
    }

    #[test]
    fn retired_beta_session_requires_fresh_login() {
        let dir = tempfile::tempdir().unwrap();
        let svc = SettingsService::new(dir.path().to_path_buf());
        std::fs::create_dir_all(svc.global_manager_session_path().parent().unwrap()).unwrap();
        for version in [1, 2, 3] {
            std::fs::write(
                svc.global_manager_session_path(),
                serde_json::json!({
                    "schema_version": version, "session": {"environment": "beta"}
                })
                .to_string(),
            )
            .unwrap();
            assert_eq!(
                svc.load_global_manager_session().unwrap(),
                ManagerSessionConfig::default()
            );
        }
        std::fs::write(
            svc.global_manager_session_path(),
            r#"{"schema_version":4,"session":{"environment":"beta"}}"#,
        )
        .unwrap();
        assert!(svc.load_global_manager_session().is_err());
    }

    #[test]
    fn retired_beta_preferences_do_not_hide_supported_entries() {
        let dir = tempfile::tempdir().unwrap();
        let svc = SettingsService::new(dir.path().to_path_buf());
        std::fs::create_dir_all(svc.chat_preferences_path().parent().unwrap()).unwrap();
        for version in [1, 2] {
            std::fs::write(svc.chat_preferences_path(), serde_json::json!({
                "schema_version": version,
                "entries": [
                    {"environment":"beta","accountId":"a","organizationId":"org","employeeId":99},
                    {"environment":"staging","accountId":"a","organizationId":"org","employeeId":42},
                    {"environment":"prod","accountId":"a","organizationId":"org","employeeId":77}
                ]
            }).to_string()).unwrap();
            let staging = chat_context(ManagerEnvironment::Staging, "a", "org");
            let prod = chat_context(ManagerEnvironment::Prod, "a", "org");
            assert_eq!(svc.load_recent_chat_employee(&staging).unwrap(), Some(42));
            assert_eq!(svc.load_recent_chat_employee(&prod).unwrap(), Some(77));
            svc.save_recent_chat_employee(&staging, 43).unwrap();
            assert!(!std::fs::read_to_string(svc.chat_preferences_path())
                .unwrap()
                .contains("beta"));
        }
    }

    #[test]
    fn global_manager_session_roundtrip_is_separate_from_app_settings() {
        let (svc, tmp) = setup();
        let config = ManagerSessionConfig {
            schema_version: MANAGER_SESSION_SCHEMA_VERSION,
            session: Some(PersistedManagerSession {
                environment: ManagerEnvironment::Staging,
                user_id: "7".to_string(),
                user_nickname: Some("Ada".to_string()),
                user_email: Some("ada@example.com".to_string()),
                user_phone: Some(String::new()),
                account_id: "org-legacy-1:account-7".to_string(),
                account_name: "client_uat".to_string(),
                account_nickname: Some("Ada".to_string()),
                account_avatar: Some("https://example.com/avatar.png".to_string()),
                employee_no: Some("E-7".to_string()),
                organization_id: Some("org-legacy-1".to_string()),
                organization_name: Some("Example Org".to_string()),
                organization_type: Some("enterprise".to_string()),
                permissions: Some(vec!["robot:read".to_string()]),
            }),
        };

        svc.save_global_manager_session(&config).unwrap();

        assert_eq!(svc.load_global_manager_session().unwrap(), config);
        assert_eq!(
            svc.global_manager_session_path(),
            tmp.path()
                .join("client_computers/global/manager_session.json")
        );
        assert!(!tmp.path().join("settings.json").exists());
    }

    #[test]
    fn global_manager_session_rejects_unknown_schema_version() {
        let (svc, _tmp) = setup();
        let config = ManagerSessionConfig {
            schema_version: MANAGER_SESSION_SCHEMA_VERSION + 1,
            session: None,
        };

        assert!(matches!(
            svc.save_global_manager_session(&config).unwrap_err(),
            ManagerSessionConfigError::UnsupportedSchemaVersion { .. }
        ));

        std::fs::create_dir_all(svc.global_manager_session_path().parent().unwrap()).unwrap();
        std::fs::write(
            svc.global_manager_session_path(),
            r#"{"schema_version": 4, "session": null}"#,
        )
        .unwrap();
        assert!(matches!(
            svc.load_global_manager_session().unwrap_err(),
            ManagerSessionConfigError::UnsupportedSchemaVersion { .. }
        ));
    }

    #[test]
    fn global_manager_session_v1_requires_a_fresh_environment_scoped_login() {
        let (svc, _tmp) = setup();
        std::fs::create_dir_all(svc.global_manager_session_path().parent().unwrap()).unwrap();
        std::fs::write(
            svc.global_manager_session_path(),
            r#"{
              "schema_version": 1,
              "session": {
                "baseUrl": "https://manager.example.com",
                "userId": 7,
                "accountId": 42,
                "accountName": "client_uat"
              }
            }"#,
        )
        .unwrap();

        assert_eq!(
            svc.load_global_manager_session().unwrap(),
            ManagerSessionConfig::default()
        );
    }

    #[test]
    fn global_manager_session_v2_is_only_a_restore_hint() {
        let (svc, _tmp) = setup();
        std::fs::create_dir_all(svc.global_manager_session_path().parent().unwrap()).unwrap();
        std::fs::write(
            svc.global_manager_session_path(),
            r#"{
              "schema_version": 2,
              "session": {
                "environment": "staging",
                "userId": 7,
                "accountId": "org-legacy-1:account-7",
                "accountName": "client_uat"
              }
            }"#,
        )
        .unwrap();

        let config = svc.load_global_manager_session().unwrap();
        assert_eq!(config.schema_version, 2);
        let session = config.session.unwrap();
        assert_eq!(session.user_id, "7");
        assert!(!session.has_complete_identity());
    }

    #[test]
    fn global_manager_session_incomplete_v3_becomes_restore_hint() {
        let (svc, _tmp) = setup();
        std::fs::create_dir_all(svc.global_manager_session_path().parent().unwrap()).unwrap();
        std::fs::write(
            svc.global_manager_session_path(),
            r#"{
              "schema_version": 3,
              "session": {
                "environment": "staging",
                "userId": "7",
                "userNickname": "Ada",
                "userEmail": "ada@example.com",
                "userPhone": "",
                "accountId": "org-legacy-1:account-7",
                "accountName": "client_uat",
                "accountNickname": "Ada",
                "accountAvatar": "",
                "employeeNo": "E-7",
                "permissions": []
              }
            }"#,
        )
        .unwrap();

        let config = svc.load_global_manager_session().unwrap();
        assert_eq!(config.schema_version, 2);
        assert!(!config.session.unwrap().has_complete_identity());
    }

    #[test]
    fn global_manager_session_v3_with_empty_scope_has_no_authority() {
        let (svc, _tmp) = setup();
        std::fs::create_dir_all(svc.global_manager_session_path().parent().unwrap()).unwrap();
        std::fs::write(
            svc.global_manager_session_path(),
            r#"{
              "schema_version": 3,
              "session": {
                "environment": "staging",
                "userId": "7",
                "userNickname": "Ada",
                "userEmail": "ada@example.com",
                "userPhone": "",
                "accountId": "  ",
                "accountName": "client_uat",
                "accountNickname": "Ada",
                "accountAvatar": "",
                "employeeNo": "E-7",
                "organizationId": "org-legacy-1",
                "organizationName": "Example Org",
                "organizationType": "enterprise",
                "permissions": []
              }
            }"#,
        )
        .unwrap();

        let config = svc.load_global_manager_session().unwrap();
        assert_eq!(config.schema_version, 2);
        assert!(!config.session.unwrap().has_complete_identity());
    }

    #[test]
    fn global_manager_session_partial_v3_becomes_restore_hint() {
        let (svc, _tmp) = setup();
        std::fs::create_dir_all(svc.global_manager_session_path().parent().unwrap()).unwrap();
        std::fs::write(
            svc.global_manager_session_path(),
            r#"{
              "schema_version": 3,
              "session": {
                "environment": "staging",
                "userId": "7",
                "userNickname": "Ada",
                "userEmail": "ada@example.com",
                "userPhone": "",
                "accountId": "org-legacy-1:account-7",
                "accountName": "client_uat",
                "accountNickname": "Ada",
                "accountAvatar": "",
                "employeeNo": "E-7",
                "organizationId": "org-legacy-1",
                "organizationName": "Example Org",
                "organizationType": "enterprise"
              }
            }"#,
        )
        .unwrap();

        let config = svc.load_global_manager_session().unwrap();
        assert_eq!(config.schema_version, 2);
        assert!(!config.session.unwrap().has_complete_identity());
    }

    #[test]
    fn global_manager_session_rejects_nested_secret_fields() {
        let (svc, _tmp) = setup();
        std::fs::create_dir_all(svc.global_manager_session_path().parent().unwrap()).unwrap();
        std::fs::write(
            svc.global_manager_session_path(),
            r#"{
              "schema_version": 2,
              "session": {
                "environment": "staging",
                "userId": 7,
                "accountId": "org-legacy-1:",
                "accountName": "client_uat",
                "jwt": "plaintext"
              }
            }"#,
        )
        .unwrap();

        assert!(matches!(
            svc.load_global_manager_session().unwrap_err(),
            ManagerSessionConfigError::Json(_)
        ));
    }
}
