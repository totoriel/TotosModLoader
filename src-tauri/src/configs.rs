//! Mod settings: the files in a profile's BepInEx/config folder. BepInEx `.cfg`
//! files describe each setting (description, type, default, allowed values), so
//! they can be shown as a form. Saving rewrites only the changed values' lines,
//! keeping every comment.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::projects::{self, FileContent};

#[derive(Serialize)]
pub struct ConfigSummary {
    file: String,
    /// The mod's name from the file's header, or the file name.
    title: String,
    /// False for files that aren't BepInEx settings (they open as text).
    is_cfg: bool,
}

#[derive(Serialize)]
pub struct ConfigFile {
    file: String,
    title: String,
    sections: Vec<Section>,
}

#[derive(Serialize)]
pub struct Section {
    name: String,
    entries: Vec<Entry>,
}

#[derive(Serialize)]
pub struct Entry {
    key: String,
    value: String,
    description: String,
    /// "bool", "int", "float", "choice", "flags" (several choices at once) or "text".
    kind: &'static str,
    default: Option<String>,
    choices: Vec<String>,
    min: Option<f64>,
    max: Option<f64>,
    #[serde(skip)]
    line: usize,
}

#[derive(Deserialize)]
pub struct Change {
    section: String,
    key: String,
    value: String,
}

fn folder(profile_dir: &Path) -> PathBuf {
    profile_dir.join("BepInEx").join("config")
}

/// A file in the config folder, by plain file name only.
fn file_path(profile_dir: &Path, file: &str) -> Result<PathBuf, String> {
    let plain = !file.is_empty() && !file.contains(['/', '\\', ':']) && file != "." && file != "..";
    if !plain {
        return Err("Unknown settings file.".to_owned());
    }
    let path = folder(profile_dir).join(file);
    if !path.is_file() {
        return Err(format!(
            "{file} doesn't exist (yet). Settings files appear after the game runs once with the mod."
        ));
    }
    Ok(path)
}

pub fn list(profile_dir: &Path) -> Vec<ConfigSummary> {
    let mut out: Vec<ConfigSummary> = fs::read_dir(folder(profile_dir))
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().is_file())
                .filter_map(|e| e.file_name().into_string().ok())
                .map(|file| {
                    let is_cfg = file.to_ascii_lowercase().ends_with(".cfg");
                    let title = if file.eq_ignore_ascii_case("BepInEx.cfg") {
                        "BepInEx (mod loader)".to_owned()
                    } else if is_cfg {
                        fs::read_to_string(folder(profile_dir).join(&file))
                            .ok()
                            .and_then(|text| header_title(&text))
                            .unwrap_or_else(|| file.trim_end_matches(".cfg").to_owned())
                    } else {
                        file.clone()
                    };
                    ConfigSummary {
                        file,
                        title,
                        is_cfg,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    // BepInEx's own settings first, then mods by name, then other files.
    out.sort_by_key(|c| {
        (
            !c.file.eq_ignore_ascii_case("BepInEx.cfg"),
            !c.is_cfg,
            c.title.to_lowercase(),
        )
    });
    out
}

/// "## Settings file was created by plugin Debug Mod v1.2.4" → "Debug Mod".
fn header_title(text: &str) -> Option<String> {
    let line = text.lines().next()?;
    let rest = line.strip_prefix("## Settings file was created by plugin ")?;
    let name = match rest.rsplit_once(" v") {
        Some((name, version)) if version.starts_with(|c: char| c.is_ascii_digit()) => name,
        _ => rest,
    };
    Some(name.trim().to_owned())
}

pub fn read(profile_dir: &Path, file: &str) -> Result<ConfigFile, String> {
    let path = file_path(profile_dir, file)?;
    let text = fs::read_to_string(&path).map_err(|e| format!("Couldn't read {file}: {e}"))?;
    Ok(ConfigFile {
        file: file.to_owned(),
        title: header_title(&text).unwrap_or_else(|| file.trim_end_matches(".cfg").to_owned()),
        sections: parse(&text),
    })
}

fn parse(text: &str) -> Vec<Section> {
    let mut sections: Vec<Section> = Vec::new();
    let mut description: Vec<String> = Vec::new();
    let mut setting_type = String::new();
    let mut default = None;
    let mut choices = Vec::new();
    let mut range = (None, None);
    // BepInEx's note for "flags" enums, whose value can be several choices at once.
    let mut several = false;
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.push(Section {
                name: name.to_owned(),
                entries: Vec::new(),
            });
            description.clear();
        } else if let Some(text) = line.strip_prefix("##") {
            if !text.trim_start().starts_with("Settings file was created")
                && !text.trim_start().starts_with("Plugin GUID")
            {
                description.push(text.trim().to_owned());
            }
        } else if let Some(text) = line.strip_prefix("# Setting type:") {
            setting_type = text.trim().to_owned();
        } else if let Some(text) = line.strip_prefix("# Default value:") {
            default = Some(text.trim().to_owned());
        } else if let Some(text) = line.strip_prefix("# Acceptable values:") {
            choices = text
                .split(',')
                .map(|c| c.trim().to_owned())
                .filter(|c| !c.is_empty())
                .collect();
        } else if let Some(text) = line.strip_prefix("# Acceptable value range: From ") {
            if let Some((min, max)) = text.split_once(" to ") {
                range = (min.trim().parse().ok(), max.trim().parse().ok());
            }
        } else if line.starts_with("# Multiple values can be set at the same time") {
            several = true;
        } else if !line.is_empty() && !line.starts_with('#') {
            if let (Some((key, value)), Some(section)) = (line.split_once('='), sections.last_mut())
            {
                let kind = if !choices.is_empty() && several {
                    "flags"
                } else if !choices.is_empty() {
                    "choice"
                } else {
                    match setting_type.as_str() {
                        "Boolean" => "bool",
                        "Int32" | "Int64" | "Int16" | "Byte" | "SByte" | "UInt16" | "UInt32"
                        | "UInt64" => "int",
                        "Single" | "Double" | "Decimal" => "float",
                        _ => "text",
                    }
                };
                section.entries.push(Entry {
                    key: key.trim().to_owned(),
                    value: value.trim().to_owned(),
                    description: description.join(" "),
                    kind,
                    default: default.take(),
                    choices: std::mem::take(&mut choices),
                    min: range.0,
                    max: range.1,
                    line: index,
                });
            }
            description.clear();
            setting_type.clear();
            range = (None, None);
            several = false;
        }
    }
    sections.retain(|s| !s.entries.is_empty());
    sections
}

/// Applies changes to a `.cfg` file, checking each value against its setting's type.
pub fn save(profile_dir: &Path, file: &str, changes: Vec<Change>) -> Result<ConfigFile, String> {
    let path = file_path(profile_dir, file)?;
    let text = fs::read_to_string(&path).map_err(|e| format!("Couldn't read {file}: {e}"))?;
    let sections = parse(&text);
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    for change in changes {
        let entry = sections
            .iter()
            .filter(|s| s.name == change.section)
            .flat_map(|s| &s.entries)
            .find(|e| e.key == change.key)
            .ok_or_else(|| format!("{} isn't in {file} anymore.", change.key))?;
        let value = validate(entry, change.value.trim())?;
        lines[entry.line] = format!("{} = {value}", entry.key);
    }
    let mut out = lines.join("\r\n");
    out.push_str("\r\n");
    projects::write_text_file(&path, &out)?;
    read(profile_dir, file)
}

fn validate(entry: &Entry, value: &str) -> Result<String, String> {
    let bad = |why: &str| Err(format!("{}: {why}", entry.key));
    if value.contains(['\r', '\n']) {
        return bad("must be on one line");
    }
    match entry.kind {
        "bool" => match value.to_ascii_lowercase().as_str() {
            "true" | "false" => Ok(value.to_ascii_lowercase()),
            _ => bad("must be true or false"),
        },
        "int" | "float" => {
            let Ok(number) = value.parse::<f64>() else {
                return bad("must be a number");
            };
            if entry.kind == "int" && value.parse::<i64>().is_err() {
                return bad("must be a whole number");
            }
            if entry.min.is_some_and(|min| number < min)
                || entry.max.is_some_and(|max| number > max)
            {
                return bad("is outside the allowed range");
            }
            Ok(value.to_owned())
        }
        "choice" if !entry.choices.iter().any(|c| c == value) => {
            bad("isn't one of the allowed values")
        }
        "flags" => {
            let parts: Vec<&str> = value
                .split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .collect();
            if parts.is_empty() || !parts.iter().all(|p| entry.choices.iter().any(|c| c == p)) {
                return bad("has a value that isn't allowed");
            }
            Ok(parts.join(", "))
        }
        _ => Ok(value.to_owned()),
    }
}

pub fn read_text(profile_dir: &Path, file: &str) -> Result<FileContent, String> {
    projects::read_text_file(&file_path(profile_dir, file)?, file)
}

pub fn write_text(profile_dir: &Path, file: &str, text: &str) -> Result<(), String> {
    projects::write_text_file(&file_path(profile_dir, file)?, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "## Settings file was created by plugin Debug Mod v1.2.4\n## Plugin GUID: io.github.debugmod\n\n[General]\n\n## Show the overlay\n# Setting type: Boolean\n# Default value: true\nShow overlay = true\n\n## How big\n# Setting type: Int32\n# Default value: 5\n# Acceptable value range: From 1 to 10\nSize = 5\n\n## Which side\n# Setting type: Side\n# Default value: Left\n# Acceptable values: Left, Right\nSide = Left\n";

    #[test]
    fn reads_bepinex_settings() {
        assert_eq!(header_title(SAMPLE).as_deref(), Some("Debug Mod"));
        let sections = parse(SAMPLE);
        assert_eq!(sections.len(), 1);
        let entries = &sections[0].entries;
        assert_eq!(entries.len(), 3);
        assert_eq!(
            (
                entries[0].key.as_str(),
                entries[0].kind,
                entries[0].value.as_str()
            ),
            ("Show overlay", "bool", "true")
        );
        assert_eq!(entries[0].description, "Show the overlay");
        assert_eq!(
            (entries[1].kind, entries[1].min, entries[1].max),
            ("int", Some(1.0), Some(10.0))
        );
        assert_eq!((entries[2].kind, entries[2].choices.len()), ("choice", 2));
    }

    #[test]
    fn reads_settings_with_several_values() {
        let text = "[Harmony.Logger]\n\n## Which channels\n# Setting type: LogChannel\n# Default value: Warn, Error\n# Acceptable values: None, Info, IL, Warn, Error, Debug, All\n# Multiple values can be set at the same time by separating them with , (e.g. Debug, Warning)\nLogChannels = Warn, Error\n\n## Next one\n# Setting type: String\n# Default value: x\nOther = x\n";
        let sections = parse(text);
        let e = &sections[0].entries;
        assert_eq!((e[0].kind, e[0].value.as_str()), ("flags", "Warn, Error"));
        assert_eq!(e[1].kind, "text", "the note applies to one setting only");
        assert_eq!(validate(&e[0], "Info,Error").unwrap(), "Info, Error");
        assert!(validate(&e[0], "Warn, Loud").is_err());
    }

    #[test]
    fn checks_values() {
        let sections = parse(SAMPLE);
        let e = &sections[0].entries;
        assert_eq!(validate(&e[0], "False").unwrap(), "false");
        assert!(validate(&e[0], "maybe").is_err());
        assert!(validate(&e[1], "11").is_err());
        assert!(validate(&e[1], "2.5").is_err());
        assert!(validate(&e[2], "Up").is_err());
        assert_eq!(validate(&e[2], "Right").unwrap(), "Right");
    }
}
