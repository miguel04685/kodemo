use crate::settings::home_dir;
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize)]
pub struct PluginCommand {
    pub title: String,
    pub script: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub folder_context: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub menu_title: Option<String>,
    #[serde(default)]
    pub commands: Vec<PluginCommand>,
}

#[derive(Clone, Debug)]
pub struct InstalledPlugin {
    pub root: PathBuf,
    pub manifest: PluginManifest,
}

pub fn load_plugins(workspace: Option<&Path>) -> Vec<InstalledPlugin> {
    let mut roots = vec![home_dir().join(".local/share/kodemo/plugins")];
    if let Some(workspace) = workspace {
        roots.push(workspace.join(".kodemo/plugins"));
    }

    let mut plugins = Vec::new();
    for root in roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let manifest_path = dir.join("kodemo-plugin.json");
            let Ok(data) = fs::read_to_string(&manifest_path) else {
                continue;
            };
            match serde_json::from_str::<PluginManifest>(&data) {
                Ok(manifest) => plugins.push(InstalledPlugin {
                    root: dir,
                    manifest,
                }),
                Err(err) => eprintln!("Kodemo plugin {}: {err}", manifest_path.display()),
            }
        }
    }
    plugins.sort_by(|a, b| a.manifest.name.cmp(&b.manifest.name));
    plugins.dedup_by(|a, b| a.manifest.id == b.manifest.id);
    plugins
}
