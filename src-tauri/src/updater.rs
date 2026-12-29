use crate::tasks::AppError;
use serde::{Deserialize, Serialize};

pub const GITHUB_REPO: &str = "LLhamster/focus-calendar";
pub const GITHUB_RELEASES_API_URL: &str =
    "https://api.github.com/repos/LLhamster/focus-calendar/releases/latest";
pub const GITHUB_RELEASES_PAGE_URL: &str = "https://github.com/LLhamster/focus-calendar/releases";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_name: String,
    pub release_notes: String,
    pub release_url: String,
    pub published_at: Option<String>,
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
    pub asset_size: Option<u64>,
    pub checked_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateDownloadResult {
    pub file_path: String,
    pub asset_name: String,
    pub bytes_written: u64,
    pub launched: bool,
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    name: Option<String>,
    body: Option<String>,
    html_url: String,
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

fn strip_version_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
}

/// Parses `MAJOR.MINOR.PATCH[-prerelease]` into sortable numeric parts.
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64, Option<String>)> {
    let cleaned = strip_version_prefix(raw);
    let (core, pre) = match cleaned.split_once('-') {
        Some((c, p)) => (c, Some(p.split('+').next().unwrap_or(p).to_owned())),
        None => (cleaned.split('+').next().unwrap_or(cleaned), None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch, pre))
}

/// Returns true if `latest` is strictly newer than `current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let Some((c_maj, c_min, c_pat, c_pre)) = parse_semver(current) else {
        return false;
    };
    let Some((l_maj, l_min, l_pat, l_pre)) = parse_semver(latest) else {
        return false;
    };
    match (l_maj, l_min, l_pat).cmp(&(c_maj, c_min, c_pat)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => match (c_pre, l_pre) {
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (Some(cp), Some(lp)) => lp > cp,
            (None, None) => false,
        },
    }
}

fn pick_best_asset<'a>(assets: &'a [GitHubAsset], os: &str, arch: &str) -> Option<&'a GitHubAsset> {
    let candidates: Vec<&GitHubAsset> = assets
        .iter()
        .filter(|a| {
            let lower = a.name.to_ascii_lowercase();
            match os {
                "windows" => lower.ends_with(".exe") || lower.ends_with(".msi"),
                "macos" => lower.ends_with(".dmg"),
                _ => lower.ends_with(".appimage") || lower.ends_with(".deb"),
            }
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    if os == "windows" {
        if let Some(asset) = candidates.iter().find(|a| {
            let l = a.name.to_ascii_lowercase();
            l.contains("setup") && l.ends_with(".exe")
        }) {
            return Some(*asset);
        }
        if let Some(asset) = candidates
            .iter()
            .find(|a| a.name.to_ascii_lowercase().ends_with(".msi"))
        {
            return Some(*asset);
        }
    } else if os == "macos" {
        let want_arm = arch == "aarch64";
        if let Some(asset) = candidates.iter().find(|a| {
            let l = a.name.to_ascii_lowercase();
            if want_arm {
                l.contains("aarch64") || l.contains("arm64")
            } else {
                l.contains("x64") || l.contains("x86_64") || l.contains("intel")
            }
        }) {
            return Some(*asset);
        }
    }
    candidates.first().copied()
}

pub fn validate_github_release_url(url: &str) -> Result<(), AppError> {
    let expected_prefix = format!("https://github.com/{GITHUB_REPO}/");
    if !url.starts_with(&expected_prefix) {
        return Err(AppError::new(
            "validation",
            "更新地址不属于官方 GitHub Releases 仓库",
        ));
    }
    Ok(())
}

pub fn parse_release_response(
    current_version: &str,
    body: &str,
) -> Result<UpdateCheckResult, AppError> {
    let release: GitHubRelease = serde_json::from_str(body)
        .map_err(|e| AppError::new("update_parse", format!("解析 GitHub Release 响应失败：{e}")))?;
    if release.draft || release.prerelease {
        return Ok(UpdateCheckResult {
            current_version: current_version.to_owned(),
            latest_version: current_version.to_owned(),
            has_update: false,
            release_name: String::new(),
            release_notes: String::new(),
            release_url: GITHUB_RELEASES_PAGE_URL.to_owned(),
            published_at: None,
            download_url: None,
            asset_name: None,
            asset_size: None,
            checked_at: chrono::Utc::now().to_rfc3339(),
        });
    }
    let latest_clean = strip_version_prefix(&release.tag_name).to_owned();
    let has_update = is_newer_version(current_version, &release.tag_name);
    let asset = pick_best_asset(
        &release.assets,
        std::env::consts::OS,
        std::env::consts::ARCH,
    );
    let release_url = if release
        .html_url
        .starts_with(&format!("https://github.com/{GITHUB_REPO}/"))
    {
        release.html_url
    } else {
        GITHUB_RELEASES_PAGE_URL.to_owned()
    };
    Ok(UpdateCheckResult {
        current_version: current_version.to_owned(),
        latest_version: latest_clean,
        has_update,
        release_name: release.name.unwrap_or_else(|| release.tag_name.clone()),
        release_notes: release.body.unwrap_or_default().trim().to_owned(),
        release_url,
        published_at: release.published_at,
        download_url: asset.map(|a| a.browser_download_url.clone()),
        asset_name: asset.map(|a| a.name.clone()),
        asset_size: asset.map(|a| a.size),
        checked_at: chrono::Utc::now().to_rfc3339(),
    })
}

#[cfg(target_os = "windows")]
fn http_get_bytes(url: &str, headers: &[(&str, &str)]) -> Result<(u16, Vec<u8>), AppError> {
    crate::auth::winhttp_get_bytes(url, headers)
}

#[cfg(not(target_os = "windows"))]
fn http_get_bytes(url: &str, headers: &[(&str, &str)]) -> Result<(u16, Vec<u8>), AppError> {
    let mut cmd = std::process::Command::new("curl");
    cmd.args(["-sSL", "-w", "\n%{http_code}"]);
    for (k, v) in headers {
        cmd.args(["-H", &format!("{k}: {v}")]);
    }
    cmd.arg(url);
    let output = cmd
        .output()
        .map_err(|e| AppError::new("network", format!("调用 curl 失败：{e}")))?;
    if !output.status.success() {
        return Err(AppError::new(
            "network",
            format!("网络请求失败：{}", String::from_utf8_lossy(&output.stderr)),
        ));
    }
    let data = output.stdout;
    let Some(pos) = data.iter().rposition(|b| *b == b'\n') else {
        return Err(AppError::new("network", "无法解析 HTTP 状态码"));
    };
    let status = String::from_utf8_lossy(&data[pos + 1..])
        .trim()
        .parse::<u16>()
        .map_err(|_| AppError::new("network", "HTTP 状态码无效"))?;
    Ok((status, data[..pos].to_vec()))
}

pub fn check_for_updates() -> Result<UpdateCheckResult, AppError> {
    let headers = [
        ("Accept", "application/vnd.github+json"),
        (
            "User-Agent",
            concat!("Focus-Calendar/", env!("CARGO_PKG_VERSION")),
        ),
        ("X-GitHub-Api-Version", "2022-11-28"),
    ];
    let (status, bytes) = http_get_bytes(GITHUB_RELEASES_API_URL, &headers)?;
    if status == 404 {
        return Ok(UpdateCheckResult {
            current_version: CURRENT_VERSION.to_owned(),
            latest_version: CURRENT_VERSION.to_owned(),
            has_update: false,
            release_name: "尚无已发布版本".to_owned(),
            release_notes: "GitHub Releases 暂未发布正式版本。".to_owned(),
            release_url: GITHUB_RELEASES_PAGE_URL.to_owned(),
            published_at: None,
            download_url: None,
            asset_name: None,
            asset_size: None,
            checked_at: chrono::Utc::now().to_rfc3339(),
        });
    }
    if status != 200 {
        return Err(AppError::new(
            "update_http",
            format!("检查更新失败（GitHub API 返回 HTTP {status}）"),
        ));
    }
    let text = String::from_utf8(bytes)
        .map_err(|e| AppError::new("update_parse", format!("响应编码无效：{e}")))?;
    parse_release_response(CURRENT_VERSION, &text)
}

fn sanitize_asset_filename(name: &str) -> Result<String, AppError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
    {
        return Err(AppError::new("validation", "安装包文件名无效"));
    }
    Ok(trimmed.to_owned())
}

pub fn download_and_launch_update(
    download_url: &str,
    asset_name: &str,
) -> Result<UpdateDownloadResult, AppError> {
    validate_github_release_url(download_url)?;
    let safe_name = sanitize_asset_filename(asset_name)?;
    let headers = [
        ("Accept", "application/octet-stream"),
        (
            "User-Agent",
            concat!("Focus-Calendar/", env!("CARGO_PKG_VERSION")),
        ),
    ];
    let (status, bytes) = http_get_bytes(download_url, &headers)?;
    if status != 200 {
        return Err(AppError::new(
            "update_download",
            format!("下载安装包失败（HTTP {status}）"),
        ));
    }
    if bytes.is_empty() {
        return Err(AppError::new("update_download", "下载的安装包为空"));
    }
    let dir = std::env::temp_dir().join("focus-calendar-updates");
    std::fs::create_dir_all(&dir)
        .map_err(|e| AppError::new("io", format!("无法创建更新缓存目录：{e}")))?;
    let path = dir.join(&safe_name);
    std::fs::write(&path, &bytes)
        .map_err(|e| AppError::new("io", format!("写入安装包失败：{e}")))?;

    let launched = launch_installer(&path)?;
    Ok(UpdateDownloadResult {
        file_path: path.to_string_lossy().into_owned(),
        asset_name: safe_name,
        bytes_written: bytes.len() as u64,
        launched,
    })
}

fn launch_installer(path: &std::path::Path) -> Result<bool, AppError> {
    #[cfg(target_os = "windows")]
    {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let spawned = if ext == "msi" {
            std::process::Command::new("msiexec")
                .args(["/i", &path.to_string_lossy()])
                .spawn()
        } else {
            std::process::Command::new(path).spawn()
        };
        spawned
            .map(|_| true)
            .map_err(|e| AppError::new("update_launch", format!("启动安装程序失败：{e}")))
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map(|_| true)
            .map_err(|e| AppError::new("update_launch", format!("打开安装包失败：{e}")))
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = path;
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_works() {
        assert!(is_newer_version("0.5.2", "v0.5.3"));
        assert!(is_newer_version("0.5.2", "0.6.0"));
        assert!(is_newer_version("0.5.2", "v1.0.0"));
        assert!(is_newer_version("0.6.0-beta.1", "v0.6.0"));
        assert!(!is_newer_version("0.5.2", "v0.5.2"));
        assert!(!is_newer_version("0.5.2", "v0.5.1"));
        assert!(!is_newer_version("0.6.0", "v0.6.0-beta.1"));
    }

    #[test]
    fn parses_release_and_picks_asset() {
        let json = r#"{
            "tag_name": "v0.6.0",
            "name": "Focus Calendar v0.6.0",
            "body": "新增黑夜模式与检查更新。",
            "html_url": "https://github.com/LLhamster/focus-calendar/releases/tag/v0.6.0",
            "published_at": "2026-12-28T14:00:00Z",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "Focus.Calendar_0.6.0_x64-setup.exe",
                    "browser_download_url": "https://github.com/LLhamster/focus-calendar/releases/download/v0.6.0/Focus.Calendar_0.6.0_x64-setup.exe",
                    "size": 12345678
                },
                {
                    "name": "Focus.Calendar_0.6.0_aarch64.dmg",
                    "browser_download_url": "https://github.com/LLhamster/focus-calendar/releases/download/v0.6.0/Focus.Calendar_0.6.0_aarch64.dmg",
                    "size": 23456789
                }
            ]
        }"#;
        let res = parse_release_response("0.5.2", json).expect("should parse");
        assert!(res.has_update);
        assert_eq!(res.latest_version, "0.6.0");
        assert_eq!(res.release_name, "Focus Calendar v0.6.0");
        assert!(res.download_url.is_some());
    }

    #[test]
    fn rejects_untrusted_urls() {
        assert!(validate_github_release_url(
            "https://github.com/LLhamster/focus-calendar/releases/download/v0.6.0/app.exe"
        )
        .is_ok());
        assert!(validate_github_release_url("https://evil.example/app.exe").is_err());
        assert!(sanitize_asset_filename("../evil.exe").is_err());
    }
}
