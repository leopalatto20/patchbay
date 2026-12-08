use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Result, StoreError};
use crate::model::{AgentId, AgentSettings, StoreSettings, SyncStrategy};

pub(crate) const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Deserialize)]
struct VersionHeader {
    schema_version: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigDoc {
    schema_version: u32,
    #[serde(default)]
    agents: BTreeMap<AgentId, AgentConfigDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentConfigDto {
    #[serde(default)]
    skill_strategy: SyncStrategy,
}

pub(crate) fn check_schema_version(raw: &str, path: &Path) -> Result<()> {
    let header: VersionHeader = toml::from_str(raw).map_err(|err| StoreError::Config {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;

    match header.schema_version {
        Some(v) if v == SCHEMA_VERSION => Ok(()),
        Some(found) => Err(StoreError::UnsupportedSchema {
            path: path.to_path_buf(),
            found,
            supported: SCHEMA_VERSION,
        }),
        None => Err(StoreError::Config {
            path: path.to_path_buf(),
            message: "missing required `schema_version` field".to_owned(),
        }),
    }
}

pub(crate) fn parse_config(raw: &str, path: &Path) -> Result<StoreSettings> {
    check_schema_version(raw, path)?;
    let doc: ConfigDoc = toml::from_str(raw).map_err(|err| StoreError::Config {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;

    let agents = doc
        .agents
        .into_iter()
        .map(|(agent, cfg)| {
            (
                agent,
                AgentSettings {
                    skill_strategy: cfg.skill_strategy,
                },
            )
        })
        .collect();

    Ok(StoreSettings { agents })
}

pub(crate) fn serialize_config(settings: &StoreSettings, path: &Path) -> Result<String> {
    let agents = settings
        .agents
        .iter()
        .map(|(&agent, cfg)| {
            (
                agent,
                AgentConfigDto {
                    skill_strategy: cfg.skill_strategy,
                },
            )
        })
        .collect();

    let doc = ConfigDoc {
        schema_version: SCHEMA_VERSION,
        agents,
    };

    let serialized = toml::to_string_pretty(&doc).map_err(|err| StoreError::Config {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;

    Ok(normalize_toml_output(serialized))
}

pub(crate) fn normalize_toml_output(mut s: String) -> String {
    if s.contains('\r') {
        s = s.replace("\r\n", "\n");
    }
    while s.ends_with("\n\n") {
        s.pop();
    }
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s
}
