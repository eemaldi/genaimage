use std::{
    fs,
    io::{self, Write},
};

use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use toml_edit::{DocumentMut, Item, Table, Value as TomlValue};

use super::*;

#[derive(Clone, Debug)]
pub enum SettingSource<'a> {
    Default,
    File(&'a Path),
    Env(&'static str),
}

#[derive(Debug)]
pub struct SettingIssue {
    pub key: String,
    pub reason: String,
}

impl SettingIssue {
    fn new(key: &str, reason: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            reason: reason.into(),
        }
    }

    fn from_validation(error: HarnessError) -> Self {
        match error {
            HarnessError::InvalidSetting { key, reason, .. } => Self { key, reason },
            _ => unreachable!("core field validation returns a structured error"),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Metadata {
    pub(super) target: PathBuf,
    digest: Option<[u8; 32]>,
    file_keys: Vec<String>,
    env: BTreeMap<&'static str, &'static str>,
}

impl Metadata {
    pub(super) fn new(target: PathBuf, source: Option<&str>) -> Self {
        let mut metadata = Self {
            target,
            digest: None,
            file_keys: Vec::new(),
            env: BTreeMap::new(),
        };
        if let Some(source) = source {
            metadata.digest = Some(Sha256::digest(source).into());
            if let Ok(doc) = source.parse::<DocumentMut>() {
                metadata.record_keys(&doc);
            }
        }
        metadata
    }

    fn record_keys(&mut self, doc: &DocumentMut) {
        self.file_keys = doc
            .iter()
            .filter_map(|(section, item)| item.as_table_like().map(|table| (section, table)))
            .flat_map(|(section, table)| {
                table.iter().map(move |(key, _)| format!("{section}.{key}"))
            })
            .collect();
    }

    pub(super) fn mark_env(&mut self, field: &'static str, variable: &'static str) {
        self.env
            .insert(field.strip_prefix("config.").unwrap_or(field), variable);
    }
}

// Explicit wire allow-list: adding a field to core configuration does not expose it.
macro_rules! setting_fields {
    ($callback:ident) => {
        $callback! {
            "server.host" => server.host: string,
            "server.port" => server.port: integer,
            "server.max_upload_bytes" => server.max_upload_bytes: integer,
            "comfyui.base_url" => comfyui.base_url: string,
            "comfyui.request_timeout_seconds" => comfyui.request_timeout_seconds: integer,
            "comfyui.websocket_reconnect_seconds" => comfyui.websocket_reconnect_seconds: integer,
            "comfyui.allowed_hosts" => comfyui.allowed_hosts: strings,
            "llm.base_url" => llm.base_url: string,
            "llm.text_model" => llm.text_model: string,
            "llm.vision_model" => llm.vision_model: string,
            "llm.allowed_hosts" => llm.allowed_hosts: strings,
            "llm.connect_timeout_secs" => llm.connect_timeout_secs: integer,
            "llm.request_timeout_secs" => llm.request_timeout_secs: integer,
            "llm.idle_timeout_secs" => llm.idle_timeout_secs: integer,
            "llm.context_window" => llm.context_window: optional_integer,
            "paths.state_database" => state_database: path,
            "paths.workflows" => workflows: path,
            "paths.runs" => runs: path,
            "paths.uploads" => uploads: path,
            "paths.templates" => templates: path,
        }
    };
}

impl ResolvedConfig {
    pub fn settings_file(&self) -> &Path {
        &self.settings.target
    }

    pub fn setting_source(&self, key: &str) -> SettingSource<'_> {
        if let Some(variable) = self.settings.env.get(key) {
            SettingSource::Env(variable)
        } else if self
            .settings
            .file_keys
            .iter()
            .any(|file_key| file_key == key)
        {
            SettingSource::File(self.settings_file())
        } else {
            SettingSource::Default
        }
    }

    pub fn llm_api_key_set(&self) -> bool {
        self.llm
            .api_key
            .as_ref()
            .is_some_and(|value| !value.is_empty())
    }

    pub fn llm_api_key_read_only(&self) -> bool {
        self.settings.env.contains_key("llm.api_key")
    }

    pub fn settings_values(&self) -> BTreeMap<&'static str, Value> {
        macro_rules! fields {
            ($($key:literal => $($field:ident).+: $kind:ident,)*) => {
                BTreeMap::from([
                    $(($key, fields!(@json self.$($field).+, $kind)),)*
                    ("claim_legacy_state", json!(self.claim_legacy_state)),
                ])
            };
            (@json $field:expr, path) => { json!($field.to_string_lossy()) };
            (@json $field:expr, $kind:ident) => { json!($field) };
        }
        setting_fields!(fields)
    }

    /// Check and overlay a sparse settings request without reading files or the environment.
    pub fn propose_settings(
        &self,
        patch: BTreeMap<String, Value>,
    ) -> std::result::Result<SettingsUpdate, Vec<SettingIssue>> {
        let current = self.settings_values();
        let mut config = self.clone();
        let mut edits = BTreeMap::new();
        let mut api_key_edit = None;
        let mut errors = Vec::new();
        for (key, value) in patch {
            if key == "llm.model" {
                errors.push(SettingIssue::new(
                    &key,
                    "the legacy llm.model key was removed; use llm.text_model and, when needed, llm.vision_model",
                ));
                continue;
            }
            if key == "llm.api_key" {
                if matches!(self.setting_source(&key), SettingSource::Env(_)) {
                    errors.push(SettingIssue::new(&key, "this setting is read-only"));
                    continue;
                }
                let replacement = match value {
                    Value::Null => None,
                    Value::String(value) if !value.is_empty() => Some(value),
                    Value::String(_) => {
                        errors.push(SettingIssue::new(
                            &key,
                            "use null to clear the API key, or provide a non-empty string",
                        ));
                        continue;
                    }
                    _ => {
                        errors.push(SettingIssue::new(
                            &key,
                            "expected a non-empty string or null",
                        ));
                        continue;
                    }
                };
                if replacement != config.llm.api_key {
                    config.llm.api_key = replacement.clone();
                    api_key_edit = Some(replacement);
                }
                continue;
            }
            let Some(previous) = current.get(key.as_str()) else {
                errors.push(SettingIssue::new(&key, "unknown setting"));
                continue;
            };
            if previous == &value {
                continue;
            }
            if matches!(self.setting_source(&key), SettingSource::Env(_))
                || key == "claim_legacy_state"
            {
                errors.push(SettingIssue::new(&key, "this setting is read-only"));
                continue;
            }
            macro_rules! fields {
                ($($name:literal => $($field:ident).+: $kind:ident,)*) => {
                    match key.as_str() {
                        $($name => set_field!($kind, &mut config.$($field).+),)*
                        _ => unreachable!("unknown and read-only keys have been checked"),
                    }
                };
            }
            macro_rules! set_field {
                (path, $field:expr) => {
                    parse::<String>(&key, value, "a non-empty path string").and_then(|path| {
                        let resolved = resolve_path(
                            &self.workspace,
                            &key,
                            Some(PathBuf::from(&path)),
                            PathBuf::new(),
                        )
                        .map_err(SettingIssue::from_validation)?;
                        *$field = resolved;
                        Ok(Some(TomlValue::from(path)))
                    })
                };
                (integer, $field:expr) => {
                    parse(&key, value, "a non-negative integer in range").and_then(|number| {
                        let toml = i64::try_from(number)
                            .map_err(|_| SettingIssue::new(&key, "use an integer in TOML range"))?;
                        *$field = number;
                        Ok(Some(TomlValue::from(toml)))
                    })
                };
                (optional_integer, $field:expr) => {
                    parse::<Option<u32>>(&key, value, "a positive integer in range, or null").map(
                        |number| {
                            *$field = number;
                            number.map(|number| TomlValue::from(i64::from(number)))
                        },
                    )
                };
                (string, $field:expr) => {
                    parse::<String>(&key, value, "a string").map(|text| {
                        *$field = text.clone();
                        Some(TomlValue::from(text))
                    })
                };
                (strings, $field:expr) => {
                    parse::<Vec<String>>(&key, value, "an array of strings").map(|strings| {
                        let array: toml_edit::Array = strings.iter().map(|s| s.as_str()).collect();
                        *$field = strings;
                        Some(TomlValue::from(array))
                    })
                };
            }
            match setting_fields!(fields) {
                Ok(value) => {
                    edits.insert(key, value);
                }
                Err(issue) => errors.push(issue),
            }
        }
        errors.extend(
            validate_fields(&config.server, &config.comfyui, &config.llm)
                .into_iter()
                .map(SettingIssue::from_validation),
        );
        if errors.is_empty() {
            Ok(SettingsUpdate {
                config,
                edits,
                api_key_edit,
            })
        } else {
            Err(errors)
        }
    }
}

fn parse<T: DeserializeOwned>(
    key: &str,
    value: Value,
    expected: &str,
) -> std::result::Result<T, SettingIssue> {
    serde_json::from_value(value)
        .map_err(|_| SettingIssue::new(key, format!("expected {expected}")))
}

/// The validated configuration and pending edits to its original config file.
pub struct SettingsUpdate {
    config: ResolvedConfig,
    edits: BTreeMap<String, Option<TomlValue>>,
    api_key_edit: Option<Option<String>>,
}

impl std::fmt::Debug for SettingsUpdate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SettingsUpdate")
            .field("config", &self.config)
            .field("edits", &self.edits)
            .field(
                "api_key_edit",
                &self.api_key_edit.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

impl SettingsUpdate {
    pub fn config(&self) -> &ResolvedConfig {
        &self.config
    }

    pub fn has_edits(&self) -> bool {
        !self.edits.is_empty() || self.api_key_edit.is_some()
    }

    /// Reject new non-loopback URLs from the HTTP settings surface. Private/Compose
    /// opt-ins still work via trusted files and environment at startup.
    pub fn validate_http_endpoints(
        &self,
        probe: Option<&str>,
    ) -> std::result::Result<(), Vec<SettingIssue>> {
        let mut errors = Vec::new();
        for (key, value, test) in [
            (
                "comfyui.base_url",
                &self.config.comfyui.base_url,
                probe == Some("comfyui") || probe == Some("both"),
            ),
            (
                "llm.base_url",
                &self.config.llm.base_url,
                probe == Some("llm") || probe == Some("both"),
            ),
        ] {
            if !value.is_empty()
                && (test || self.edits.contains_key(key))
                && validate_endpoint(key, value, &[]).is_err()
            {
                errors.push(SettingIssue::new(
                    key,
                    "use a loopback URL for the settings API",
                ));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Check the target and its ancestors, returning whether the database exists.
    pub(crate) fn validate_database_path(&self) -> Result<bool> {
        let target = &self.config.state_database;
        let error = |reason| invalid("paths.state_database", &target.to_string_lossy(), reason);
        let file_reason = "use a regular file or a path to a new database file";
        if matches!(
            target
                .to_string_lossy()
                .rsplit(std::path::is_separator)
                .next(),
            Some("" | "." | "..")
        ) {
            return Err(error(file_reason));
        }
        let ancestors: Vec<_> = target.ancestors().collect();
        let mut exists = false;
        let mut nearest_directory = None;
        for path in ancestors.into_iter().rev() {
            let database = path == target;
            match fs::metadata(path) {
                Ok(metadata)
                    if (database && metadata.is_file()) || (!database && metadata.is_dir()) =>
                {
                    if database {
                        exists = true;
                    } else {
                        nearest_directory = Some(path);
                    }
                }
                // A missing component is fine; a dangling link is not.
                Err(error)
                    if error.kind() == io::ErrorKind::NotFound
                        && fs::symlink_metadata(path)
                            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound) =>
                {
                    continue
                }
                _ => {
                    return Err(error(if database {
                        file_reason
                    } else {
                        "use directories for the database path's ancestors"
                    }))
                }
            }
        }
        let directory =
            nearest_directory.ok_or_else(|| error("choose a path under an existing directory"))?;
        if exists {
            check_write_access(target, false)
                .map_err(|_| error("choose a writable database file"))?;
            // SQLite may put WAL sidecars next to the resolved target of a symlink.
            let resolved = target.canonicalize().map_err(|_| error(file_reason))?;
            if let Some(parent) = resolved.parent().filter(|parent| *parent != directory) {
                check_write_access(parent, true).map_err(|_| {
                    error("choose a writable database directory for SQLite sidecar files")
                })?;
            }
        }
        check_write_access(directory, true).map_err(|_| {
            error(if exists {
                "choose a writable database directory for SQLite sidecar files"
            } else {
                "choose a new database path under a writable directory"
            })
        })?;
        Ok(exists)
    }

    /// Atomically replace only the known changed values, refusing a stale source.
    pub fn persist(mut self) -> Result<ResolvedConfig> {
        if !self.has_edits() {
            return Ok(self.config);
        }
        let metadata = &mut self.config.settings;
        let path = &metadata.target;
        let expected = metadata.digest;
        let read_current = || -> Result<Option<String>> {
            let current = match fs::symlink_metadata(path) {
                Ok(info) if info.is_file() => Some(fs::read_to_string(path)?),
                Ok(_) => {
                    return Err(HarnessError::SettingsConflict(
                        "The configuration path is no longer a regular file.",
                    ))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            };
            if current
                .as_ref()
                .map(|source| <[u8; 32]>::from(Sha256::digest(source)))
                != expected
            {
                return Err(HarnessError::SettingsConflict("The configuration file changed outside the server. Restart to load it before saving."));
            }
            Ok(current)
        };
        let original = read_current()?;
        let mut doc = original.as_deref().unwrap_or_default().parse::<DocumentMut>().map_err(|_| {
            HarnessError::SettingsConflict("The configuration file cannot be edited without losing formatting. Edit it manually and restart.")
        })?;
        for (key, value) in self.edits {
            let (section, key) = key
                .split_once('.')
                .expect("editable settings have a section");
            let Some(mut value) = value else {
                if let Some(table) = doc.get_mut(section).and_then(Item::as_table_like_mut) {
                    table.remove(key);
                }
                continue;
            };
            let table = doc
                .entry(section)
                .or_insert(Item::Table(Table::new()))
                .as_table_like_mut()
                .expect("validated config sections are tables");
            if let Some(existing) = table.get_mut(key) {
                if let Some(existing_value) = existing.as_value() {
                    *value.decor_mut() = existing_value.decor().clone();
                }
                *existing = Item::Value(value);
            } else {
                table.insert(key, Item::Value(value));
            }
        }
        if let Some(api_key) = self.api_key_edit {
            let table = doc
                .entry("llm")
                .or_insert(Item::Table(Table::new()))
                .as_table_like_mut()
                .expect("llm is a validated table");
            match api_key {
                Some(api_key) => {
                    table.insert("api_key", Item::Value(TomlValue::from(api_key)));
                }
                None => {
                    table.remove("api_key");
                }
            }
        }
        let source = doc.to_string();
        // Both TOML implementations must agree before the file is replaced.
        toml::from_str::<HarnessConfig>(&source).map_err(|_| {
            HarnessError::SettingsConflict(
                "The configuration file could not be updated safely. Edit it manually and restart.",
            )
        })?;
        atomic_write(path, source.as_bytes(), || read_current().map(|_| ()))?;
        metadata.digest = Some(Sha256::digest(&source).into());
        metadata.record_keys(&doc);
        Ok(self.config)
    }
}

#[cfg(unix)]
fn check_write_access(path: &Path, directory: bool) -> io::Result<()> {
    use rustix::fs::{accessat, Access, AtFlags, CWD};

    let access = if directory {
        Access::WRITE_OK | Access::EXEC_OK
    } else {
        Access::WRITE_OK
    };
    accessat(CWD, path, access, AtFlags::EACCESS).map_err(io::Error::from)
}

#[cfg(windows)]
fn check_write_access(path: &Path, directory: bool) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;

    let mut options = fs::OpenOptions::new();
    if directory {
        const FILE_ADD_FILE: u32 = 0x0002;
        const FILE_ADD_SUBDIRECTORY: u32 = 0x0004;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        options
            .access_mode(FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    } else {
        options.write(true);
    }
    options.open(path).map(drop)
}

#[cfg(not(any(unix, windows)))]
fn check_write_access(path: &Path, _directory: bool) -> io::Result<()> {
    if fs::metadata(path)?.permissions().readonly() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn atomic_write(
    path: &Path,
    contents: &[u8],
    before_rename: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let parent = path
        .parent()
        .expect("absolute configuration path has a parent");
    fs::create_dir_all(parent)?;
    #[cfg(unix)]
    let directory = fs::File::open(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    if let Ok(metadata) = fs::metadata(path) {
        if metadata.permissions().readonly() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "configuration file is read-only",
            )
            .into());
        }
        temporary
            .as_file()
            .set_permissions(metadata.permissions())?;
    }
    temporary.write_all(contents)?;
    temporary.as_file().sync_all()?;
    before_rename()?;
    temporary.persist(path).map_err(|error| error.error)?;
    // Once rename succeeds, the new file is authoritative. Some filesystems
    // cannot sync directories; a failure here cannot undo the replacement.
    #[cfg(unix)]
    let _ = directory.sync_all();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_save_uses_xdg_and_external_changes_are_not_overwritten() {
        let workspace = tempfile::tempdir().unwrap();
        let xdg = workspace.path().join("config");
        let load = || {
            HarnessConfig::load_with(
                workspace.path(),
                None,
                workspace.path(),
                |name| match name {
                    "XDG_CONFIG_HOME" => Some(xdg.to_str().unwrap().to_owned()),
                    "XDG_DATA_HOME" => Some(workspace.path().to_str().unwrap().to_owned()),
                    _ => None,
                },
            )
            .unwrap()
        };
        let initial = load();
        let target = xdg.join("genaimage/genaimage.toml");
        assert_eq!(initial.settings_file(), target);
        assert!(!target.exists());
        let saved = initial
            .propose_settings(BTreeMap::from([("llm.text_model".into(), json!("local"))]))
            .unwrap()
            .persist()
            .unwrap();
        assert!(
            matches!(saved.setting_source("llm.text_model"), SettingSource::File(path) if path == target)
        );
        assert_eq!(load().llm.text_model, "local");

        let externally_edited = "[llm]\nmodel = 'external'\nunknown = true\n";
        fs::write(&target, externally_edited).unwrap();
        let error = saved
            .propose_settings(BTreeMap::from([(
                "llm.text_model".into(),
                json!("another"),
            )]))
            .unwrap()
            .persist()
            .unwrap_err();
        assert!(matches!(error, HarnessError::SettingsConflict(_)));
        assert_eq!(fs::read_to_string(&target).unwrap(), externally_edited);
    }

    #[test]
    fn api_key_is_set_cleared_but_never_exposed_as_a_setting() {
        let workspace = tempfile::tempdir().unwrap();
        let path = workspace.path().join(PROJECT_CONFIG);
        let load = || {
            HarnessConfig::load_with(workspace.path(), Some(&path), workspace.path(), |name| {
                match name {
                    "XDG_CONFIG_HOME" | "XDG_DATA_HOME" => {
                        Some(workspace.path().to_str().unwrap().to_owned())
                    }
                    _ => None,
                }
            })
            .unwrap()
        };
        fs::write(&path, "# example\n").unwrap();
        let initial = load();
        let set = initial
            .propose_settings(BTreeMap::from([(
                "llm.api_key".into(),
                json!("write-only-secret"),
            )]))
            .unwrap();
        assert!(!format!("{set:?}").contains("write-only-secret"));
        assert!(!serde_json::to_string(set.config())
            .unwrap()
            .contains("write-only-secret"));
        let saved = set.persist().unwrap();
        assert!(saved.llm_api_key_set());
        assert!(!saved.settings_values().contains_key("llm.api_key"));
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains("api_key") && contents.contains("write-only-secret"));
        let cleared = saved
            .propose_settings(BTreeMap::from([("llm.api_key".into(), Value::Null)]))
            .unwrap()
            .persist()
            .unwrap();
        assert!(!cleared.llm_api_key_set());
        assert!(!fs::read_to_string(&path).unwrap().contains("api_key"));
    }

    #[test]
    fn the_context_window_is_optional_and_identical_after_a_reload() {
        let workspace = tempfile::tempdir().unwrap();
        let path = workspace.path().join(PROJECT_CONFIG);
        let load = |window: Option<&'static str>| {
            HarnessConfig::load_with(workspace.path(), Some(&path), workspace.path(), |name| {
                match name {
                    "XDG_CONFIG_HOME" | "XDG_DATA_HOME" => {
                        Some(workspace.path().to_str().unwrap().to_owned())
                    }
                    "GENAIMAGE_LLM_CONTEXT_WINDOW" => window.map(str::to_owned),
                    _ => None,
                }
            })
        };
        let patch = |value: Value| BTreeMap::from([("llm.context_window".into(), value)]);
        fs::write(&path, "[llm]\n# keep me\ntext_model = \"local\"\n").unwrap();
        let initial = load(None).unwrap();
        assert_eq!(initial.llm.context_window, None);
        assert_eq!(initial.settings_values()["llm.context_window"], Value::Null);

        let saved = initial
            .propose_settings(patch(json!(8192)))
            .unwrap()
            .persist()
            .unwrap();
        let reloaded = load(None).unwrap();
        assert_eq!(saved.llm.context_window, Some(8192));
        assert_eq!(reloaded.llm.context_window, Some(8192));
        assert_eq!(reloaded.settings_values(), saved.settings_values());
        assert!(fs::read_to_string(&path).unwrap().contains("# keep me"));

        let cleared = saved
            .propose_settings(patch(Value::Null))
            .unwrap()
            .persist()
            .unwrap();
        assert_eq!(cleared.llm.context_window, None);
        assert_eq!(load(None).unwrap().llm.context_window, None);
        let contents = fs::read_to_string(&path).unwrap();
        assert!(!contents.contains("context_window") && contents.contains("# keep me"));

        for bad in [json!(0), json!(-1), json!("big"), json!(4_294_967_296_u64)] {
            assert!(cleared.propose_settings(patch(bad)).is_err());
        }
    }

    #[test]
    fn an_environment_context_window_is_read_only_and_must_be_positive() {
        let workspace = tempfile::tempdir().unwrap();
        let load = |value: &'static str| {
            HarnessConfig::load_with(
                workspace.path(),
                None,
                workspace.path(),
                |name| match name {
                    "XDG_CONFIG_HOME" | "XDG_DATA_HOME" => {
                        Some(workspace.path().to_str().unwrap().to_owned())
                    }
                    "GENAIMAGE_LLM_CONTEXT_WINDOW" => Some(value.to_owned()),
                    _ => None,
                },
            )
        };
        let config = load("16384").unwrap();
        assert_eq!(config.llm.context_window, Some(16384));
        assert!(matches!(
            config.setting_source("llm.context_window"),
            SettingSource::Env("GENAIMAGE_LLM_CONTEXT_WINDOW")
        ));
        assert!(config
            .propose_settings(BTreeMap::from([("llm.context_window".into(), json!(1))]))
            .is_err());
        assert_eq!(load("").unwrap().llm.context_window, None);
        assert!(load("0").is_err());
        assert!(load("lots").is_err());
    }

    #[test]
    fn pack_roots_are_read_only_and_survive_a_settings_rewrite() {
        let workspace = tempfile::tempdir().unwrap();
        let path = workspace.path().join(PROJECT_CONFIG);
        let load = || {
            HarnessConfig::load_with(workspace.path(), Some(&path), workspace.path(), |name| {
                match name {
                    "XDG_CONFIG_HOME" | "XDG_DATA_HOME" => {
                        Some(workspace.path().to_str().unwrap().to_owned())
                    }
                    _ => None,
                }
            })
            .unwrap()
        };
        fs::write(
            &path,
            "[paths]\n# keep me\npacks = [\"packs-a\", \"packs-b\"]\nruns = \"old\"\n",
        )
        .unwrap();
        let initial = load();
        assert!(!initial.settings_values().contains_key("paths.packs"));
        let rejected =
            initial.propose_settings(BTreeMap::from([("paths.packs".into(), json!(["x"]))]));
        assert!(rejected.is_err());
        let saved = initial
            .propose_settings(BTreeMap::from([("paths.runs".into(), json!("new"))]))
            .unwrap()
            .persist()
            .unwrap();
        assert_eq!(saved.packs.len(), 2);
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains("# keep me"));
        assert!(contents.contains("packs = [\"packs-a\", \"packs-b\"]"));
        assert_eq!(load().packs, saved.packs);
    }

    #[test]
    fn sinks_are_read_only_and_survive_a_settings_rewrite() {
        let workspace = tempfile::tempdir().unwrap();
        let path = workspace.path().join(PROJECT_CONFIG);
        let load = || {
            HarnessConfig::load_with(workspace.path(), Some(&path), workspace.path(), |name| {
                match name {
                    "XDG_CONFIG_HOME" | "XDG_DATA_HOME" => {
                        Some(workspace.path().to_str().unwrap().to_owned())
                    }
                    "HOOK_SECRET" => Some("s3cret".into()),
                    _ => None,
                }
            })
            .unwrap()
        };
        let sinks = "[[sinks]]\n# keep me\nname = \"audit\"\nkind = \"jsonl\"\npath = \"events.jsonl\"\nevents = [\"run_failed\"]\n\n[[sinks]]\nname = \"hook\"\nkind = \"webhook\"\nurl = \"http://127.0.0.1:9000/h\"\nsecret_env = \"HOOK_SECRET\"\n";
        fs::write(&path, format!("[paths]\nruns = \"old\"\n\n{sinks}")).unwrap();
        let initial = load();
        assert!(!initial.settings_values().contains_key("sinks"));
        assert!(initial
            .propose_settings(BTreeMap::from([("sinks".into(), json!([]))]))
            .is_err());
        let saved = initial
            .propose_settings(BTreeMap::from([("paths.runs".into(), json!("new"))]))
            .unwrap()
            .persist()
            .unwrap();
        assert_eq!(saved.sinks.len(), 2);
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains(sinks), "{contents}");
        assert!(!contents.contains("s3cret"));
        assert_eq!(load().sinks, saved.sinks);
    }

    #[test]
    fn interrupted_write_never_replaces_original() {
        let workspace = tempfile::tempdir().unwrap();
        let path = workspace.path().join(PROJECT_CONFIG);
        fs::write(&path, "# original\n").unwrap();
        let result = atomic_write(&path, b"[server]\nport = 3001\n", || {
            assert_eq!(fs::read_to_string(&path).unwrap(), "# original\n");
            Err(io::Error::other("interrupted before rename").into())
        });
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "# original\n");
        assert_eq!(fs::read_dir(workspace.path()).unwrap().count(), 1);
    }
}
