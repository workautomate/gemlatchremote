use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::Serialize;

/// Metadata for a single Chrome profile directory inside a dedicated `--user-data-dir`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChromeProfileInfo {
    /// Directory name passed to Chrome's `--profile-directory=<directory>` flag (e.g. `Default`, `Profile 1`).
    pub directory: String,
    /// Display name from Chrome's `Local State` (`profile.info_cache.<dir>.name`), or `directory` if unavailable.
    pub name: String,
    /// Signed-in Google account email (`user_name`) if recorded in `Local State`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_name: Option<String>,
    /// Signed-in Google account display name (`gaia_name`) if recorded in `Local State`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gaia_name: Option<String>,
    /// Whether this profile matches `profile.last_used` in `Local State`.
    pub is_last_used: bool,
}

/// Result of scanning a dedicated Chrome `--user-data-dir` for usable profiles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChromeProfileScan {
    pub profile_dir: String,
    pub exists: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used: Option<String>,
    pub profiles: Vec<ChromeProfileInfo>,
}

const EXCLUDED_DIRS: &[&str] = &[
    "System Profile",
    "Guest Profile",
    "Snapshots",
    "Crashpad",
    "ShaderCache",
    "GrShaderCache",
    "GraphiteDawnCache",
    "Extensions",
    "WidevineCdm",
    "hyphen-data",
    "OnDeviceHeadSuggestModel",
    "OptimizationGuidePredictionModels",
    "SafetyTips",
    "Safe Browsing",
    "CertificateRevocation",
    "MEIPreload",
    "Subresource Filter",
    "ZxcvbnData",
];

/// Validate a Chrome `--profile-directory` name so it cannot traverse paths or inject flags.
pub fn validate_profile_directory(raw: &str) -> Result<&str, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.starts_with('-')
        || trimmed.contains(['/', '\\', '\0'])
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err(format!("invalid Chrome profile directory name '{raw}'"));
    }
    Ok(trimmed)
}

fn is_excluded_profile_dir(name: &str) -> bool {
    EXCLUDED_DIRS
        .iter()
        .any(|excluded| excluded.eq_ignore_ascii_case(name))
}

fn non_empty_str(value: Option<&serde_json::Value>) -> Option<String> {
    value
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn profile_sort_key(directory: &str) -> (u8, u64, String) {
    if directory == "Default" {
        return (0, 0, String::new());
    }
    if let Some(rest) = directory.strip_prefix("Profile ")
        && let Ok(num) = rest.trim().parse::<u64>()
    {
        return (1, num, directory.to_ascii_lowercase());
    }
    (2, u64::MAX, directory.to_ascii_lowercase())
}

/// Scan a dedicated Chrome `--user-data-dir` for available profiles.
///
/// Reads `<user_data_dir>/Local State` (`profile.info_cache` and `profile.last_used`) when present,
/// and falls back to scanning immediate subdirectories (`Default`, `Profile *`, or directories
/// containing a `Preferences` file). Only directories that actually exist on disk are returned.
pub fn scan_chrome_profiles(user_data_dir: &Path) -> ChromeProfileScan {
    let dir_display = user_data_dir.display().to_string();
    if !user_data_dir.is_dir() {
        return ChromeProfileScan {
            profile_dir: dir_display,
            exists: false,
            last_used: None,
            profiles: Vec::new(),
        };
    }

    let mut last_used: Option<String> = None;
    let mut by_dir: BTreeMap<String, ChromeProfileInfo> = BTreeMap::new();

    let local_state_path = user_data_dir.join("Local State");
    if let Ok(raw) = fs::read_to_string(&local_state_path)
        && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw)
        && let Some(profile_obj) = parsed.get("profile").and_then(|v| v.as_object())
    {
        if let Some(lu) = non_empty_str(profile_obj.get("last_used"))
            && validate_profile_directory(&lu).is_ok()
            && !is_excluded_profile_dir(&lu)
            && user_data_dir.join(&lu).is_dir()
        {
            last_used = Some(lu);
        }
        if let Some(cache) = profile_obj.get("info_cache").and_then(|v| v.as_object()) {
            for (dir_name, meta) in cache {
                if validate_profile_directory(dir_name).is_err()
                    || is_excluded_profile_dir(dir_name)
                    || !user_data_dir.join(dir_name).is_dir()
                {
                    continue;
                }
                let name = non_empty_str(meta.get("name")).unwrap_or_else(|| dir_name.clone());
                let user_name = non_empty_str(meta.get("user_name"));
                let gaia_name = non_empty_str(meta.get("gaia_name"));
                by_dir.insert(
                    dir_name.clone(),
                    ChromeProfileInfo {
                        directory: dir_name.clone(),
                        name,
                        user_name,
                        gaia_name,
                        is_last_used: last_used.as_deref() == Some(dir_name.as_str()),
                    },
                );
            }
        }
    }

    if let Ok(entries) = fs::read_dir(user_data_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(dir_name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
                continue;
            };
            if by_dir.contains_key(&dir_name)
                || validate_profile_directory(&dir_name).is_err()
                || is_excluded_profile_dir(&dir_name)
            {
                continue;
            }
            let is_profile_like = dir_name == "Default"
                || dir_name.starts_with("Profile ")
                || path.join("Preferences").is_file();
            if !is_profile_like {
                continue;
            }
            by_dir.insert(
                dir_name.clone(),
                ChromeProfileInfo {
                    directory: dir_name.clone(),
                    name: dir_name.clone(),
                    user_name: None,
                    gaia_name: None,
                    is_last_used: last_used.as_deref() == Some(dir_name.as_str()),
                },
            );
        }
    }

    let mut profiles: Vec<ChromeProfileInfo> = by_dir.into_values().collect();
    profiles.sort_by(|a, b| profile_sort_key(&a.directory).cmp(&profile_sort_key(&b.directory)));

    ChromeProfileScan {
        profile_dir: dir_display,
        exists: true,
        last_used,
        profiles,
    }
}

/// Format a human-readable single-line label for CLI/UI display.
pub fn format_profile_label(profile: &ChromeProfileInfo) -> String {
    let mut out = profile.directory.clone();
    if !profile.name.is_empty() && profile.name != profile.directory {
        out.push_str(" — ");
        out.push_str(&profile.name);
    }
    if let Some(email) = &profile.user_name {
        out.push_str(" (");
        out.push_str(email);
        out.push(')');
    } else if let Some(gaia) = &profile.gaia_name
        && gaia != &profile.name
    {
        out.push_str(" (");
        out.push_str(gaia);
        out.push(')');
    }
    if profile.is_last_used {
        out.push_str(" [last used]");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn validate_profile_directory_rejects_unsafe_inputs() {
        assert_eq!(validate_profile_directory("Default").unwrap(), "Default");
        assert_eq!(
            validate_profile_directory("Profile 2").unwrap(),
            "Profile 2"
        );
        assert!(validate_profile_directory("").is_err());
        assert!(validate_profile_directory("   ").is_err());
        assert!(validate_profile_directory(".").is_err());
        assert!(validate_profile_directory("..").is_err());
        assert!(validate_profile_directory("../Default").is_err());
        assert!(validate_profile_directory("Profile/1").is_err());
        assert!(validate_profile_directory("Profile\\1").is_err());
        assert!(validate_profile_directory("--remote-debugging-port=0").is_err());
        assert!(validate_profile_directory("Profile\n1").is_err());
    }

    #[test]
    fn scan_reads_local_state_filters_missing_and_sorts_naturally() {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("Default")).unwrap();
        fs::create_dir(dir.path().join("Profile 1")).unwrap();
        fs::create_dir(dir.path().join("Profile 10")).unwrap();
        fs::create_dir(dir.path().join("Profile 2")).unwrap();
        fs::create_dir(dir.path().join("System Profile")).unwrap();
        fs::create_dir(dir.path().join("Crashpad")).unwrap();

        let local_state = serde_json::json!({
            "profile": {
                "last_used": "Profile 2",
                "info_cache": {
                    "Default": {
                        "name": "Personal",
                        "user_name": "me@example.com",
                        "gaia_name": "Me"
                    },
                    "Profile 2": {
                        "name": "Work",
                        "user_name": "work@corp.example",
                        "gaia_name": "Work User"
                    },
                    "Profile 99": {
                        "name": "Deleted Ghost",
                        "user_name": "ghost@example.com"
                    },
                    "System Profile": {
                        "name": "System"
                    }
                }
            }
        });
        fs::write(
            dir.path().join("Local State"),
            serde_json::to_string_pretty(&local_state).unwrap(),
        )
        .unwrap();

        let scan = scan_chrome_profiles(dir.path());
        assert!(scan.exists);
        assert_eq!(scan.last_used.as_deref(), Some("Profile 2"));
        let dirs: Vec<&str> = scan.profiles.iter().map(|p| p.directory.as_str()).collect();
        assert_eq!(
            dirs,
            vec!["Default", "Profile 1", "Profile 2", "Profile 10"]
        );
        assert_eq!(scan.profiles[0].name, "Personal");
        assert_eq!(
            scan.profiles[0].user_name.as_deref(),
            Some("me@example.com")
        );
        assert!(!scan.profiles[0].is_last_used);
        assert!(scan.profiles[2].is_last_used);
        assert_eq!(
            format_profile_label(&scan.profiles[2]),
            "Profile 2 — Work (work@corp.example) [last used]"
        );
    }

    #[test]
    fn scan_handles_missing_dir_and_fallback_without_local_state() {
        let dir = TempDir::new().unwrap();
        let missing = dir.path().join("does-not-exist");
        let empty_scan = scan_chrome_profiles(&missing);
        assert!(!empty_scan.exists);
        assert!(empty_scan.profiles.is_empty());

        fs::create_dir(dir.path().join("Default")).unwrap();
        fs::create_dir(dir.path().join("CustomAcct")).unwrap();
        fs::write(dir.path().join("CustomAcct").join("Preferences"), "{}").unwrap();
        fs::create_dir(dir.path().join("NotAProfile")).unwrap();

        let scan = scan_chrome_profiles(dir.path());
        assert!(scan.exists);
        let dirs: Vec<&str> = scan.profiles.iter().map(|p| p.directory.as_str()).collect();
        assert_eq!(dirs, vec!["Default", "CustomAcct"]);
    }
}
