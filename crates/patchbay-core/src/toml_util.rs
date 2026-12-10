use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Result, StoreError};

pub(crate) const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Deserialize)]
struct VersionHeader {
    schema_version: Option<u32>,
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

pub(crate) fn parse_versioned_toml<T>(raw: &str, path: &Path) -> Result<T>
where
    T: for<'de> Deserialize<'de>,
{
    check_schema_version(raw, path)?;
    toml::from_str(raw).map_err(|err| StoreError::Config {
        path: path.to_path_buf(),
        message: err.to_string(),
    })
}

pub(crate) fn serialize_toml_pretty<T: Serialize>(doc: &T, path: &Path) -> Result<String> {
    let serialized = toml::to_string_pretty(doc).map_err(|err| StoreError::Config {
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
