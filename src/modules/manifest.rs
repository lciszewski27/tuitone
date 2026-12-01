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
    #[serde(default, rename = "requiredRuntimeFeatures")]
    pub required_runtime_features: Vec<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    pub capabilities: Vec<String>,
    #[serde(default)]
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
    "getAlbum",
    "getArtist",
    "getPlaylist",
    "onPlaybackError",
    "getLyrics",
    "getTrackMetadata",
    "getCanvas",
];

const KNOWN_FEATURES: &[&str] = &[
    "fetch@1",
    "settings@1",
    "streamResolution@1",
    "packagedIcon@1",
    "qualityOptions@1",
    "appAttestation@1",
    "songContext@1",
];

impl Manifest {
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
            && self
                .module
                .capabilities
                .contains(&"getTrackStreamUrl".to_string());
        let has_other = ["getLyrics", "getTrackMetadata", "getCanvas"]
            .iter()
            .any(|c| self.module.capabilities.contains(&c.to_string()));
        if !(has_audio || has_other) {
            bail!("module must declare searchTracks+getTrackStreamUrl or getLyrics/getTrackMetadata/getCanvas");
        }
        for f in &self.module.required_runtime_features {
            if !KNOWN_FEATURES.contains(&f.as_str()) {
                bail!("unknown requiredRuntimeFeature: {f} (tuitone supports: fetch@1, settings@1, streamResolution@1, packagedIcon@1, qualityOptions@1, songContext@1; appAttestation@1 is rejected)");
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
