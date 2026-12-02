//! `.arch` manifest v1 (compatible with the ArchiveTune MODULES.md spec).

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    #[serde(rename = "formatVersion")]
    pub format_version: u32,
    #[serde(rename = "apiVersion")]
    pub api_version: u32,
    pub entry: String,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(rename = "iconSha256", default)]
    pub icon_sha256: Option<String>,
    /// `"archivetune"` (default) or `"extension"` (registerExtension API).
    #[serde(default)]
    pub runtime: Option<String>,
    /// Extension-runtime network/file/storage permissions (ignored by native modules).
    #[serde(default)]
    pub permissions: Option<serde_json::Value>,
    /// Extension-runtime signed-session declaration (not used by tuitone yet).
    #[serde(default, rename = "signedSession")]
    pub signed_session: Option<serde_json::Value>,
    /// Some extension packages put runtime requirements at the root.
    #[serde(
        default,
        rename = "requiredRuntimeFeatures",
        deserialize_with = "str_or_list"
    )]
    pub required_runtime_features: Vec<String>,
    pub module: ModuleMeta,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleMeta {
    pub id: String,
    pub name: String,
    #[serde(default)]
    #[serde(rename = "displayName")]
    pub display_name: Option<String>,
    pub version: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default, deserialize_with = "str_or_list")]
    #[serde(rename = "type")]
    pub kind: Vec<String>,
    #[serde(
        default,
        rename = "requiredRuntimeFeatures",
        deserialize_with = "str_or_list"
    )]
    pub required_runtime_features: Vec<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    pub capabilities: Vec<String>,
    #[serde(default, deserialize_with = "settings_map")]
    pub settings: HashMap<String, SettingDef>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default, rename = "minAppVersion")]
    pub min_app_version: Option<String>,
    #[serde(default, rename = "qualityOptions")]
    pub quality_options: Option<Vec<QualityOption>>,
    #[serde(default, rename = "defaultQuality")]
    pub default_quality: Option<serde_json::Value>,
    #[serde(default, rename = "qualityLabel")]
    pub quality_label: Option<String>,
    /// Extension-runtime declarations can live inside `module` too.
    #[serde(default)]
    pub permissions: Option<serde_json::Value>,
    #[serde(default, rename = "signedSession")]
    pub signed_session: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityOption {
    pub id: serde_json::Value,
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingDef {
    /// Present when `settings` is authored as an array (ArchiveTune accepts
    /// both array and object forms).
    #[serde(default)]
    pub key: Option<String>,
    #[serde(rename = "type")]
    pub stype: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, rename = "defaultValue")]
    pub default_value: Option<serde_json::Value>,
    // Compatibility aliases used by ArchiveTune
    #[serde(default)]
    pub default: Option<serde_json::Value>,
    #[serde(default)]
    pub value: Option<serde_json::Value>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub options: Option<Vec<serde_json::Value>>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
}

impl SettingDef {
    pub fn effective_default(&self) -> Option<serde_json::Value> {
        self.default_value
            .clone()
            .or_else(|| self.default.clone())
            .or_else(|| self.value.clone())
    }
    pub fn canonical_type(&self) -> &str {
        match self.stype.as_str() {
            "string" | "text" | "url" => "text",
            "switch" | "toggle" | "checkbox" => "boolean",
            "selector" | "dropdown" | "list" => "select",
            other => other,
        }
    }
}

fn settings_map<'de, D>(d: D) -> Result<HashMap<String, SettingDef>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error as DeError;
    let value = serde_json::Value::deserialize(d)?;
    match value {
        serde_json::Value::Null => Ok(HashMap::new()),
        serde_json::Value::Object(map) => {
            let mut out = HashMap::new();
            for (key, field) in map {
                let def: SettingDef = serde_json::from_value(field).map_err(D::Error::custom)?;
                out.insert(key, def);
            }
            Ok(out)
        }
        serde_json::Value::Array(items) => {
            let mut out = HashMap::new();
            for item in items {
                let mut obj = item
                    .as_object()
                    .cloned()
                    .ok_or_else(|| D::Error::custom("settings array entries must be objects"))?;
                let key = obj
                    .remove("key")
                    .and_then(|k| k.as_str().map(|s| s.to_string()))
                    .ok_or_else(|| {
                        D::Error::custom("settings array entry is missing a string key")
                    })?;
                let def: SettingDef = serde_json::from_value(serde_json::Value::Object(obj))
                    .map_err(D::Error::custom)?;
                out.insert(key, def);
            }
            Ok(out)
        }
        _ => Err(D::Error::custom("settings must be an object or an array")),
    }
}

fn str_or_list<'de, D>(d: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{self, Visitor};
    struct V;
    impl<'de> Visitor<'de> for V {
        type Value = Vec<String>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("string or list of strings")
        }
        fn visit_none<E>(self) -> Result<Self::Value, E>
        where
            E: de::Error,
        {
            Ok(vec![])
        }
        fn visit_unit<E>(self) -> Result<Self::Value, E>
        where
            E: de::Error,
        {
            Ok(vec![])
        }
        fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
        where
            E: de::Error,
        {
            Ok(vec![v.to_string()])
        }
        fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
        where
            A: de::SeqAccess<'de>,
        {
            let mut out = Vec::new();
            while let Some(s) = seq.next_element::<String>()? {
                out.push(s);
            }
            Ok(out)
        }
    }
    d.deserialize_any(V)
}

const KNOWN_CAPS: &[&str] = &[
    "searchTracks",
    "getTrackStreamUrl",
    "download",
    "getAlbum",
    "getArtist",
    "getPlaylist",
    "onPlaybackError",
    "getLyrics",
    "getTrackMetadata",
    "getCanvas",
];

const KNOWN_FEATURES: &[&str] = &[
    // Native `.arch` runtime (module.exports)
    "fetch@1",
    "settings@1",
    "streamResolution@1",
    "packagedIcon@1",
    "qualityOptions@1",
    "songContext@1",
    // ArchiveTune extension compatibility (registerExtension)
    "downloadSegments@1",
    "preparedContext@1",
    "signedSession@3",
    "sessionGrant@1",
    // Recognized but unavailable on desktop (rejected below).
    "appAttestation@1",
];

const EXTENSION_ONLY_FEATURES: &[&str] = &[
    "downloadSegments@1",
    "preparedContext@1",
    "signedSession@3",
    "sessionGrant@1",
];

impl Manifest {
    /// ArchiveTune extension packages use `registerExtension(...)` instead of
    /// `module.exports`; the runtime adapter maps `download` to
    /// `getTrackStreamUrl`.
    pub fn is_extension(&self) -> bool {
        self.runtime.as_deref() == Some("extension")
            || self
                .module
                .required_runtime_features
                .iter()
                .chain(self.required_runtime_features.iter())
                .any(|f| EXTENSION_ONLY_FEATURES.contains(&f.as_str()))
    }

    pub fn validate(&self) -> Result<()> {
        if self.format != "archivetune.module" {
            bail!("unknown format: {}", self.format);
        }
        if self.format_version != 1 || self.api_version != 1 {
            bail!("only API v1 is supported (format 1 / api 1)");
        }
        if self.entry != "provider.js" {
            bail!("entry must be provider.js");
        }
        if let Some(runtime) = &self.runtime {
            if runtime != "archivetune" && runtime != "extension" {
                bail!("unknown runtime: {runtime} (expected archivetune or extension)");
            }
        }
        if self.module.id.is_empty() || self.module.id.len() > 128 {
            bail!("invalid module.id");
        }
        let ok_id = self.module.id.chars().enumerate().all(|(i, c)| {
            c.is_ascii_lowercase()
                || c.is_ascii_digit()
                || ((c == '.' || c == '_' || c == '-') && i > 0)
        });
        if !ok_id {
            bail!("module.id has an invalid format: {}", self.module.id);
        }
        if self.module.name.is_empty() || self.module.name.len() > 256 {
            bail!("invalid module.name");
        }
        if self.module.version.is_empty() || self.module.version.len() > 128 {
            bail!("invalid module.version");
        }
        if self.module.capabilities.is_empty() {
            bail!("capabilities must not be empty");
        }
        for c in &self.module.capabilities {
            if !KNOWN_CAPS.contains(&c.as_str()) {
                bail!("unknown capability: {c}");
            }
        }
        let has_audio = self
            .module
            .capabilities
            .contains(&"searchTracks".to_string())
            && (self
                .module
                .capabilities
                .contains(&"getTrackStreamUrl".to_string())
                || self.module.capabilities.contains(&"download".to_string()));
        let has_other = ["getLyrics", "getTrackMetadata", "getCanvas"]
            .iter()
            .any(|c| self.module.capabilities.contains(&c.to_string()));
        if !(has_audio || has_other) {
            bail!("module must declare searchTracks+getTrackStreamUrl or getLyrics/getTrackMetadata/getCanvas");
        }
        for f in self
            .module
            .required_runtime_features
            .iter()
            .chain(self.required_runtime_features.iter())
        {
            if !KNOWN_FEATURES.contains(&f.as_str()) {
                bail!("unknown requiredRuntimeFeature: {f} (tuitone supports: fetch@1, settings@1, streamResolution@1, packagedIcon@1, qualityOptions@1, songContext@1, downloadSegments@1, preparedContext@1, signedSession@3, sessionGrant@1; appAttestation@1 is rejected)");
            }
            if f == "appAttestation@1" {
                bail!("appAttestation@1 is not supported in tuitone (no Android Keystore) — a module requiring attestation cannot run on desktop");
            }
        }
        if self.module.settings.len() > 128 {
            bail!("too many settings (max 128)");
        }
        Ok(())
    }

    pub fn display_name(&self) -> String {
        self.module
            .display_name
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.module.name.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(features: Vec<&str>) -> Manifest {
        serde_json::from_value(serde_json::json!({
            "format": "archivetune.module",
            "formatVersion": 1,
            "apiVersion": 1,
            "entry": "provider.js",
            "runtime": "extension",
            "module": {
                "id": "org.example.semitone",
                "name": "Semitone",
                "version": "1.5.0",
                "requiredRuntimeFeatures": features,
                "capabilities": ["searchTracks", "getTrackStreamUrl"],
                "settings": {}
            }
        }))
        .unwrap()
    }

    #[test]
    fn extension_runtime_features_are_accepted() {
        let m = manifest(vec!["fetch@1", "downloadSegments@1", "preparedContext@1"]);
        assert!(m.is_extension());
        m.validate().unwrap();
    }

    #[test]
    fn attestation_is_still_rejected() {
        let m = manifest(vec!["fetch@1", "appAttestation@1"]);
        let err = m.validate().unwrap_err().to_string();
        assert!(err.contains("appAttestation"));
    }

    #[test]
    fn settings_array_is_normalized() {
        let m: Manifest = serde_json::from_value(serde_json::json!({
            "format": "archivetune.module",
            "formatVersion": 1,
            "apiVersion": 1,
            "entry": "provider.js",
            "runtime": "extension",
            "module": {
                "id": "org.example.semitone",
                "name": "Semitone",
                "version": "1.5.0",
                "capabilities": ["searchTracks", "getTrackStreamUrl"],
                "settings": [
                    {"key": "refreshToken", "type": "password", "required": true},
                    {"key": "quality", "type": "select", "defaultValue": "lossless", "options": ["lossless", "high"]}
                ]
            }
        }))
        .unwrap();
        assert!(m.module.settings.contains_key("refreshToken"));
        assert_eq!(
            m.module.settings["quality"].effective_default().unwrap(),
            "lossless"
        );
        m.validate().unwrap();
    }

    #[test]
    fn unknown_runtime_is_rejected() {
        let mut m = manifest(vec!["fetch@1"]);
        m.runtime = Some("mystery".into());
        assert!(m.validate().is_err());
    }
}
