//! Milestone 26 — Automated Release Metadata Consistency Verification
//!
//! Enforces that every version-bearing manifest, installer, changelog, lockfile, and README
//! stays strictly synchronized across releases:
//! - Workspace `Cargo.toml` `[workspace.package].version`
//! - `Cargo.lock` workspace crate versions
//! - `packaging/macos/Info.plist` (`CFBundleShortVersionString` & `CFBundleVersion`)
//! - `packaging/windows/glasstube.iss` (`#define MyAppVersion`)
//! - `CHANGELOG.md` top release heading (`## [X.Y.Z]`) with non-empty body
//! - `README.md` `## What's New in vX.Y.Z` heading

use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("gt-tests must reside under <workspace>/crates/gt-tests")
        .to_path_buf()
}

fn extract_workspace_version(cargo_toml: &str) -> Option<String> {
    let mut in_ws_pkg = false;
    for line in cargo_toml.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_ws_pkg = trimmed == "[workspace.package]";
            continue;
        }
        if in_ws_pkg && let Some(rest) = trimmed.strip_prefix("version") {
            let val = rest.trim().strip_prefix('=')?.trim();
            let unquoted = val.trim_matches('"');
            if !unquoted.is_empty() {
                return Some(unquoted.to_string());
            }
        }
    }
    None
}

fn extract_plist_string(plist: &str, key: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let mut lines = plist.lines();
    while let Some(line) = lines.next() {
        if line.trim() == needle {
            let val_line = lines.next()?.trim();
            let inner = val_line
                .strip_prefix("<string>")?
                .strip_suffix("</string>")?;
            return Some(inner.to_string());
        }
    }
    None
}

fn extract_changelog_top_section(changelog: &str) -> Option<(String, String)> {
    let mut current_ver: Option<String> = None;
    let mut body = String::new();
    for line in changelog.lines() {
        if let Some(rest) = line.strip_prefix("## [") {
            if current_ver.is_some() {
                break;
            }
            if let Some((ver, _)) = rest.split_once(']') {
                current_ver = Some(ver.trim().to_string());
                continue;
            }
        } else if current_ver.is_some() {
            if line.trim() == "---" {
                break;
            }
            body.push_str(line);
            body.push('\n');
        }
    }
    current_ver.map(|v| (v, body.trim().to_string()))
}

#[test]
fn release_metadata_is_synchronized_across_cargo_packaging_changelog_and_readme() {
    let root = workspace_root();
    let pkg_version = env!("CARGO_PKG_VERSION");

    // 1. Validate strict SemVer X.Y.Z format.
    let parts: Vec<&str> = pkg_version.split('.').collect();
    assert_eq!(
        parts.len(),
        3,
        "workspace version '{pkg_version}' must be strict SemVer X.Y.Z"
    );
    assert!(
        parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())),
        "workspace version '{pkg_version}' must have numeric SemVer components"
    );

    // 2. Workspace Cargo.toml matches compiled crate version.
    let cargo_toml = std::fs::read_to_string(root.join("Cargo.toml")).expect("read Cargo.toml");
    let ws_version = extract_workspace_version(&cargo_toml)
        .expect("[workspace.package] version missing in Cargo.toml");
    assert_eq!(
        ws_version, pkg_version,
        "Cargo.toml [workspace.package].version drift"
    );

    // 3. Cargo.lock pins gt-app & gt-core to the exact same version so `--locked` never drifts.
    let cargo_lock = std::fs::read_to_string(root.join("Cargo.lock")).expect("read Cargo.lock");
    for crate_name in ["gt-app", "gt-core", "gt-ui"] {
        let needle = format!("name = \"{crate_name}\"\nversion = \"{ws_version}\"");
        let needle_crlf = format!("name = \"{crate_name}\"\r\nversion = \"{ws_version}\"");
        assert!(
            cargo_lock.contains(&needle) || cargo_lock.contains(&needle_crlf),
            "Cargo.lock does not pin '{crate_name}' to version '{ws_version}'"
        );
    }

    // 4. macOS Info.plist matches workspace version.
    let info_plist = std::fs::read_to_string(root.join("packaging/macos/Info.plist"))
        .expect("read packaging/macos/Info.plist");
    assert_eq!(
        extract_plist_string(&info_plist, "CFBundleShortVersionString").as_deref(),
        Some(ws_version.as_str()),
        "packaging/macos/Info.plist CFBundleShortVersionString drift"
    );
    assert_eq!(
        extract_plist_string(&info_plist, "CFBundleVersion").as_deref(),
        Some(ws_version.as_str()),
        "packaging/macos/Info.plist CFBundleVersion drift"
    );

    // 5. Windows Inno Setup script matches workspace version.
    let iss = std::fs::read_to_string(root.join("packaging/windows/glasstube.iss"))
        .expect("read packaging/windows/glasstube.iss");
    let expected_iss = format!("#define MyAppVersion \"{ws_version}\"");
    assert!(
        iss.contains(&expected_iss),
        "packaging/windows/glasstube.iss missing '{expected_iss}'"
    );

    // 6. CHANGELOG.md top section matches workspace version and has non-empty notes.
    let changelog = std::fs::read_to_string(root.join("CHANGELOG.md")).expect("read CHANGELOG.md");
    let (top_ver, top_body) =
        extract_changelog_top_section(&changelog).expect("CHANGELOG.md missing top ## [X.Y.Z]");
    assert_eq!(
        top_ver, ws_version,
        "CHANGELOG.md top section '[{top_ver}]' does not match Cargo.toml '{ws_version}'"
    );
    assert!(
        top_body.len() >= 40,
        "CHANGELOG.md section for v{ws_version} is unexpectedly short"
    );

    // 7. README.md What's New heading matches workspace version.
    let readme = std::fs::read_to_string(root.join("README.md")).expect("read README.md");
    let expected_readme = format!("## What's New in v{ws_version}");
    assert!(
        readme.contains(&expected_readme),
        "README.md missing synchronized heading '{expected_readme}'"
    );
}
