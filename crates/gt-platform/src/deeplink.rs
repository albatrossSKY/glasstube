use anyhow::Result;
use gt_core::DeepLinkAction;
use url::Url;

/// Parses a `glasstube://`, `ytmusic://`, or YouTube / YouTube Music URL into a [`DeepLinkAction`].
pub fn parse_deep_link(raw: &str) -> Option<DeepLinkAction> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }

    let url = Url::parse(trimmed).ok()?;
    let scheme = url.scheme().to_ascii_lowercase();

    match scheme.as_str() {
        "glasstube" | "ytmusic" => parse_custom_scheme(&url),
        "http" | "https" => parse_youtube_http(&url),
        _ => None,
    }
}

fn parse_custom_scheme(url: &Url) -> Option<DeepLinkAction> {
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let path_seg = url
        .path_segments()
        .and_then(|mut s| s.find(|p| !p.is_empty()))
        .unwrap_or("")
        .to_string();

    match host.as_str() {
        "play" | "watch" | "track" => {
            let video_id = if !path_seg.is_empty() {
                path_seg
            } else {
                query_param(url, "v")?
            };
            let playlist_id = query_param(url, "list");
            Some(DeepLinkAction::PlayVideo {
                video_id,
                playlist_id,
            })
        }
        "playlist" => {
            let list = if !path_seg.is_empty() {
                path_seg
            } else {
                query_param(url, "list")?
            };
            let browse_id = if list.starts_with("VL") {
                list
            } else {
                format!("VL{list}")
            };
            Some(DeepLinkAction::OpenBrowse { browse_id })
        }
        "album" | "artist" | "browse" | "channel" => {
            if path_seg.is_empty() {
                return None;
            }
            Some(DeepLinkAction::OpenBrowse {
                browse_id: path_seg,
            })
        }
        "search" => {
            let q = query_param(url, "q").unwrap_or(path_seg);
            if q.trim().is_empty() {
                return None;
            }
            Some(DeepLinkAction::Search { query: q })
        }
        "jam" => {
            let room_code = if !path_seg.is_empty() {
                path_seg
            } else {
                query_param(url, "room")?
            };
            let server_url =
                query_param(url, "server").unwrap_or_else(|| "ws://127.0.0.1:17890".to_string());
            Some(DeepLinkAction::JoinJam {
                server_url,
                room_code,
            })
        }
        _ => None,
    }
}

fn parse_youtube_http(url: &Url) -> Option<DeepLinkAction> {
    let host = url.host_str()?.to_ascii_lowercase();
    let segments: Vec<&str> = url
        .path_segments()
        .map(|s| s.filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();

    if host == "youtu.be" {
        let video_id = segments.first()?.to_string();
        if video_id.len() >= 8 {
            return Some(DeepLinkAction::PlayVideo {
                video_id,
                playlist_id: query_param(url, "list"),
            });
        }
        return None;
    }

    let is_yt = host == "youtube.com"
        || host.ends_with(".youtube.com")
        || host == "youtube-nocookie.com"
        || host.ends_with(".youtube-nocookie.com");
    if !is_yt {
        return None;
    }

    // /watch?v=... or /shorts/<id> or /embed/<id>
    if let Some(v) = query_param(url, "v")
        && v.len() >= 8
    {
        return Some(DeepLinkAction::PlayVideo {
            video_id: v,
            playlist_id: query_param(url, "list"),
        });
    }

    match segments.as_slice() {
        ["shorts", id, ..] | ["embed", id, ..] | ["live", id, ..] if id.len() >= 8 => {
            Some(DeepLinkAction::PlayVideo {
                video_id: (*id).to_string(),
                playlist_id: query_param(url, "list"),
            })
        }
        ["playlist", ..] => {
            let list = query_param(url, "list")?;
            let browse_id = if list.starts_with("VL") {
                list
            } else {
                format!("VL{list}")
            };
            Some(DeepLinkAction::OpenBrowse { browse_id })
        }
        ["browse", id, ..] | ["channel", id, ..] => Some(DeepLinkAction::OpenBrowse {
            browse_id: (*id).to_string(),
        }),
        ["search", ..] => {
            let query = query_param(url, "q")?;
            Some(DeepLinkAction::Search { query })
        }
        _ => None,
    }
}

fn query_param(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .filter(|v| !v.is_empty())
}

/// Registers the `glasstube://` custom URL scheme with the current user's desktop environment.
pub fn register_url_scheme() -> Result<String> {
    let exe = std::env::current_exe()?;
    let exe_str = exe.to_string_lossy().to_string();

    #[cfg(target_os = "windows")]
    {
        use std::process::Command;
        let commands: &[(&str, &str, &str)] = &[
            (
                r"HKCU\Software\Classes\glasstube",
                "",
                "URL:GlassTube Protocol",
            ),
            (r"HKCU\Software\Classes\glasstube", "URL Protocol", ""),
        ];
        for (key, name, val) in commands {
            let mut cmd = Command::new("reg");
            cmd.arg("add").arg(key);
            if name.is_empty() {
                cmd.arg("/ve");
            } else {
                cmd.arg("/v").arg(name);
            }
            cmd.args(["/d", val, "/f"]);
            let _ = cmd.output();
        }
        let open_val = format!("\"{exe_str}\" \"%1\"");
        let status = Command::new("reg")
            .args([
                "add",
                r"HKCU\Software\Classes\glasstube\shell\open\command",
                "/ve",
                "/d",
                &open_val,
                "/f",
            ])
            .status()?;
        if status.success() {
            Ok("Registered glasstube:// URL handler in Windows Registry (HKCU)".to_string())
        } else {
            anyhow::bail!("Windows registry registration exited with {status}")
        }
    }

    #[cfg(target_os = "linux")]
    {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        let apps_dir = std::path::PathBuf::from(home).join(".local/share/applications");
        std::fs::create_dir_all(&apps_dir)?;
        let desktop_path = apps_dir.join("glasstube.desktop");
        let content = format!(
            "[Desktop Entry]\nName=GlassTube\nComment=Native YouTube Music Client\nExec=\"{exe_str}\" %u\nType=Application\nTerminal=false\nCategories=AudioVideo;Audio;Music;Player;\nMimeType=x-scheme-handler/glasstube;x-scheme-handler/ytmusic;\n"
        );
        std::fs::write(&desktop_path, content)?;
        let _ = std::process::Command::new("xdg-mime")
            .args(["default", "glasstube.desktop", "x-scheme-handler/glasstube"])
            .status();
        Ok(format!(
            "Registered glasstube:// handler at {}",
            desktop_path.display()
        ))
    }

    #[cfg(target_os = "macos")]
    {
        let _ = exe_str;
        Ok(
            "macOS URL schemes (glasstube://) are registered automatically when launched from the .app bundle."
                .to_string(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_youtube_music_and_custom_deep_links() {
        assert_eq!(
            parse_deep_link("https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RDAMVM"),
            Some(DeepLinkAction::PlayVideo {
                video_id: "dQw4w9WgXcQ".into(),
                playlist_id: Some("RDAMVM".into()),
            })
        );
        assert_eq!(
            parse_deep_link("https://youtu.be/kJQP7kiw5Fk?t=42"),
            Some(DeepLinkAction::PlayVideo {
                video_id: "kJQP7kiw5Fk".into(),
                playlist_id: None,
            })
        );
        assert_eq!(
            parse_deep_link("https://music.youtube.com/playlist?list=PL123456"),
            Some(DeepLinkAction::OpenBrowse {
                browse_id: "VLPL123456".into(),
            })
        );
        assert_eq!(
            parse_deep_link("glasstube://play/9bZkp7q19f0"),
            Some(DeepLinkAction::PlayVideo {
                video_id: "9bZkp7q19f0".into(),
                playlist_id: None,
            })
        );
        assert_eq!(
            parse_deep_link("glasstube://jam/LOFI-42?server=ws://192.168.1.5:17890"),
            Some(DeepLinkAction::JoinJam {
                server_url: "ws://192.168.1.5:17890".into(),
                room_code: "LOFI-42".into(),
            })
        );
        assert_eq!(
            parse_deep_link("glasstube://search?q=nujabes%20modal%20soul"),
            Some(DeepLinkAction::Search {
                query: "nujabes modal soul".into(),
            })
        );
    }
}
