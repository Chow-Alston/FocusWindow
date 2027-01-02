use super::*;
use serde::Deserialize;
use std::cmp::Ordering as CmpOrdering;
use std::ffi::c_void;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc::Sender, Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Networking::WinHttp::*,
    Security::{Cryptography::*, Credentials::*},
    Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING},
    System::Threading::*,
    UI::Shell::ShellExecuteW,
};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
// Numeric workspace test builds retain preview-channel opt-in independent of SemVer spelling.
const WORKSPACE_PREVIEW_BUILD: bool = true;
#[allow(dead_code)]
pub const DEFAULT_RELEASE_API: &str =
    "https://api.github.com/repos/Chow-Alston/FocusWindow/releases?per_page=20";
pub const DEFAULT_RELEASE_PAGE: &str =
    "https://github.com/Chow-Alston/FocusWindow/releases";
const GITHUB_WEB_ORIGIN: &str = "https://github.com";
const GITHUB_API_TAGS_BASE: &str =
    "https://api.github.com/repos/Chow-Alston/FocusWindow/releases/tags";
const GITHUB_EXPANDED_ASSETS_BASE: &str =
    "https://github.com/Chow-Alston/FocusWindow/releases/expanded_assets";
pub const UPDATE_EVENT: u32 = WM_APP + 21;

const ASSET_NAME: &str = "FocusWindow.exe";
const MAX_API_BYTES: usize = 2 * 1024 * 1024;
const PROGRESS_STEP_BYTES: u64 = 64 * 1024;
const PROGRESS_INTERVAL_MS: u64 = 80;

static WRITE_PROBE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Option<String>,
}

impl Version {
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        let s = s.strip_prefix('v').or_else(|| s.strip_prefix('V')).unwrap_or(s);
        let s = s.split('+').next()?;
        let (core, prerelease) = match s.split_once('-') {
            Some((c, pre)) => {
                if pre.is_empty() {
                    return None;
                }
                (c, Some(pre.to_owned()))
            }
            None => (s, None),
        };
        let mut parts = core.split('.');
        let parse_num = |seg: Option<&str>| -> Option<u64> {
            let seg = seg?;
            if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            seg.parse().ok()
        };
        let major = parse_num(parts.next())?;
        let minor = parse_num(parts.next())?;
        let patch = parse_num(parts.next())?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }

    pub fn is_prerelease(&self) -> bool {
        self.prerelease.is_some()
    }

    pub fn normalized(&self) -> String {
        match &self.prerelease {
            Some(pre) => format!("{}.{}.{}-{pre}", self.major, self.minor, self.patch),
            None => format!("{}.{}.{}", self.major, self.minor, self.patch),
        }
    }
}

fn cmp_prerelease(a: &str, b: &str) -> CmpOrdering {
    for (pa, pb) in a.split('.').zip(b.split('.')) {
        let ord = match (pa.parse::<u64>(), pb.parse::<u64>()) {
            (Ok(na), Ok(nb)) => na.cmp(&nb),
            (Ok(_), Err(_)) => CmpOrdering::Less,
            (Err(_), Ok(_)) => CmpOrdering::Greater,
            (Err(_), Err(_)) => pa.cmp(pb),
        };
        if ord != CmpOrdering::Equal {
            return ord;
        }
    }
    a.split('.').count().cmp(&b.split('.').count())
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => CmpOrdering::Equal,
                (None, Some(_)) => CmpOrdering::Greater,
                (Some(_), None) => CmpOrdering::Less,
                (Some(a), Some(b)) => cmp_prerelease(a, b),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

/// 常规仅当远端为正式版且严格高于当前版本时返回 true。
pub fn is_newer_stable(remote: &Version, current: &Version) -> bool {
    !remote.is_prerelease() && remote > current
}

fn workspace_preview_channel(current: &Version) -> bool {
    current.prerelease.as_deref().is_some_and(|s| s.starts_with("preview."))
        || (WORKSPACE_PREVIEW_BUILD && current.normalized() == CURRENT_VERSION)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub html_url: String,
    pub body: String,
    pub download_url: String,
    pub asset_size: u64,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckOutcome {
    UpdateAvailable {
        info: ReleaseInfo,
        etag: Option<String>,
    },
    UpToDate {
        latest_tag: String,
        etag: Option<String>,
    },
    NotModified,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    Network(String),
    Timeout,
    RateLimited,
    NoWindowsAsset,
    InvalidResponse(String),
    ReadOnlyDir(String),
    Cancelled,
    SizeMismatch { expected: u64, actual: u64 },
    HashMismatch { expected: String, actual: String },
    InvalidPe64(String),
    Io(String),
    ReplaceFailed(String),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(msg) => write!(f, "网络请求失败：{msg}"),
            Self::Timeout => write!(f, "连接超时，请检查网络或代理设置"),
            Self::RateLimited => write!(f, "GitHub API 访问受限，请稍后再试或前往发布页"),
            Self::NoWindowsAsset => write!(f, "未在最新版本中找到 FocusWindow.exe"),
            Self::InvalidResponse(msg) => write!(f, "版本信息解析失败：{msg}"),
            Self::ReadOnlyDir(msg) => write!(f, "{msg}"),
            Self::Cancelled => write!(f, "已取消下载"),
            Self::SizeMismatch { expected, actual } => {
                write!(f, "下载文件大小不匹配（预期 {expected}，实际 {actual}）")
            }
            Self::HashMismatch { .. } => write!(f, "SHA-256 校验失败，已清理下载文件"),
            Self::InvalidPe64(msg) => write!(f, "安装包校验失败：{msg}"),
            Self::Io(msg) => write!(f, "文件读写失败：{msg}"),
            Self::ReplaceFailed(msg) => write!(f, "原地替换失败：{msg}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateView {
    Idle,
    Checking,
    UpToDate,
    Available {
        version: String,
        html_url: String,
    },
    Downloading {
        version: String,
        downloaded: u64,
        total: u64,
    },
    Applying {
        version: String,
    },
    Error {
        message: String,
        release_url: String,
        can_retry_download: bool,
    },
}

pub enum WorkerEvent {
    CheckDone {
        manual: bool,
        result: Result<CheckOutcome, UpdateError>,
    },
    PeerCheckDone { manual:bool, summary:String },
    DownloadProgress {
        downloaded: u64,
        total: u64,
    },
    DownloadDone {
        info: ReleaseInfo,
        result: Result<PathBuf, UpdateError>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReattachTarget {
    pub hwnd: usize,
    pub pid: u32,
    pub start_time: u64,
}

impl ReattachTarget {
    pub fn matches(&self, hwnd: usize, pid: u32, start_time: u64) -> bool {
        self.hwnd == hwnd && self.pid == pid && self.start_time == start_time
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartupArgs {
    pub startup: bool,
    pub updated_from: Option<u32>,
    pub reattach: Vec<ReattachTarget>,
}

pub fn format_reattach_arg(targets: &[ReattachTarget]) -> String {
    targets
        .iter()
        .map(|t| format!("{}:{}:{}", t.hwnd, t.pid, t.start_time))
        .collect::<Vec<_>>()
        .join(",")
}

pub fn parse_reattach_arg(raw: &str) -> Vec<ReattachTarget> {
    let mut out = Vec::new();
    for item in raw.split(',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let mut parts = item.split(':');
        let (Some(h), Some(p), Some(s), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if let (Ok(hwnd), Ok(pid), Ok(start_time)) =
            (h.parse::<usize>(), p.parse::<u32>(), s.parse::<u64>())
        {
            if hwnd != 0 && pid != 0 {
                out.push(ReattachTarget {
                    hwnd,
                    pid,
                    start_time,
                });
            }
        }
    }
    out
}

pub fn parse_startup_args<I: IntoIterator<Item = String>>(args: I) -> StartupArgs {
    let mut out = StartupArgs::default();
    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--startup" => out.startup = true,
            "--updated-from" => {
                if let Some(val) = iter.next() {
                    if let Ok(pid) = val.parse::<u32>() {
                        out.updated_from = Some(pid);
                    }
                }
            }
            "--reattach" => {
                if let Some(val) = iter.next() {
                    out.reattach = parse_reattach_arg(&val);
                }
            }
            _ => {}
        }
    }
    out
}

#[derive(Deserialize, serde::Serialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize, serde::Serialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

fn parse_sha256_digest(raw: &str) -> Result<String, UpdateError> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
        .ok_or_else(|| UpdateError::InvalidResponse("不支持的资产 digest 格式".into()))?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(UpdateError::InvalidResponse("无效的 SHA-256 摘要".into()));
    }
    Ok(hex.to_ascii_lowercase())
}

pub fn parse_release_json(
    bytes: &[u8],
    current_version: &str,
    etag: Option<String>,
) -> Result<CheckOutcome, UpdateError> {
    let rel: GithubRelease =
        serde_json::from_slice(bytes).map_err(|e| UpdateError::InvalidResponse(e.to_string()))?;
    let current = Version::parse(current_version)
        .ok_or_else(|| UpdateError::InvalidResponse("当前版本号格式异常".into()))?;
    let remote = Version::parse(&rel.tag_name)
        .ok_or_else(|| UpdateError::InvalidResponse(format!("无法解析版本号 {}", rel.tag_name)))?;
    let eligible=if current.prerelease.is_none() && remote.prerelease.is_some() {
        false // Numeric builds never return to the legacy preview.N channel.
    } else if rel.prerelease {
        workspace_preview_channel(&current)
            && remote.prerelease.as_deref().is_none_or(|s|s.starts_with("preview."))
            && remote>current
    } else {is_newer_stable(&remote,&current)};
    if rel.draft || !eligible {
        return Ok(CheckOutcome::UpToDate {
            latest_tag: rel.tag_name,
            etag,
        });
    }
    let asset = rel
        .assets
        .into_iter()
        .find(|a| a.name == ASSET_NAME || a.name == format!("FocusWindow-Workspace-v{}.exe",remote.normalized()))
        .ok_or(UpdateError::NoWindowsAsset)?;
    let sha256 = match asset.digest.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(d) => Some(parse_sha256_digest(d)?),
        None => None,
    };
    let html_url = if rel.html_url.trim().is_empty() {
        DEFAULT_RELEASE_PAGE.to_owned()
    } else {
        rel.html_url
    };
    Ok(CheckOutcome::UpdateAvailable {
        info: ReleaseInfo {
            tag: rel.tag_name,
            version: remote.normalized(),
            html_url,
            body: rel.body.unwrap_or_default(),
            download_url: asset.browser_download_url,
            asset_size: asset.size,
            sha256,
        },
        etag,
    })
}

// =========================================================================
// Win32 BCrypt SHA-256 增量哈希（零第三方 crate）
// =========================================================================
pub struct Sha256 {
    alg: BCRYPT_ALG_HANDLE,
    hash: BCRYPT_HASH_HANDLE,
}

impl Sha256 {
    pub fn new() -> Result<Self, UpdateError> {
        unsafe {
            let mut alg: BCRYPT_ALG_HANDLE = null_mut();
            let st = BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_SHA256_ALGORITHM, null(), 0);
            if st < 0 || alg.is_null() {
                return Err(UpdateError::Io(format!("BCrypt 初始化失败 (0x{:08x})", st as u32)));
            }
            let mut hash: BCRYPT_HASH_HANDLE = null_mut();
            let st = BCryptCreateHash(alg, &mut hash, null_mut(), 0, null(), 0, 0);
            if st < 0 || hash.is_null() {
                BCryptCloseAlgorithmProvider(alg, 0);
                return Err(UpdateError::Io(format!("BCrypt 创建哈希失败 (0x{:08x})", st as u32)));
            }
            Ok(Self { alg, hash })
        }
    }

    pub fn update(&mut self, data: &[u8]) -> Result<(), UpdateError> {
        if data.is_empty() {
            return Ok(());
        }
        unsafe {
            let st = BCryptHashData(self.hash, data.as_ptr(), data.len() as u32, 0);
            if st < 0 {
                return Err(UpdateError::Io(format!("SHA-256 计算失败 (0x{:08x})", st as u32)));
            }
        }
        Ok(())
    }

    pub fn finalize_hex(self) -> Result<String, UpdateError> {
        let mut digest = [0u8; 32];
        unsafe {
            let st = BCryptFinishHash(self.hash, digest.as_mut_ptr(), digest.len() as u32, 0);
            if st < 0 {
                return Err(UpdateError::Io(format!("SHA-256 结束失败 (0x{:08x})", st as u32)));
            }
        }
        let mut hex = String::with_capacity(64);
        for b in digest {
            use fmt::Write as _;
            let _ = write!(hex, "{b:02x}");
        }
        Ok(hex)
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        unsafe {
            if !self.hash.is_null() {
                BCryptDestroyHash(self.hash);
            }
            if !self.alg.is_null() {
                BCryptCloseAlgorithmProvider(self.alg, 0);
            }
        }
    }
}

#[cfg(test)]
pub fn sha256_bytes(data: &[u8]) -> Result<String, UpdateError> {
    let mut h = Sha256::new()?;
    h.update(data)?;
    h.finalize_hex()
}

// =========================================================================
// PE64 魔数校验与目录可写性检测
// =========================================================================
pub fn validate_pe64(path: &Path) -> Result<(), UpdateError> {
    let mut f = File::open(path).map_err(|e| UpdateError::Io(e.to_string()))?;
    let file_len = f.metadata().map_err(|e| UpdateError::Io(e.to_string()))?.len();
    if file_len < 64 {
        return Err(UpdateError::InvalidPe64("文件过小，非有效 PE64 可执行文件".into()));
    }
    let mut dos = [0u8; 64];
    f.read_exact(&mut dos)
        .map_err(|e| UpdateError::Io(e.to_string()))?;
    if &dos[0..2] != b"MZ" {
        return Err(UpdateError::InvalidPe64("缺少 MZ 头".into()));
    }
    let e_lfanew = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]) as u64;
    if e_lfanew < 64 || e_lfanew.checked_add(6).is_none_or(|end| end > file_len) {
        return Err(UpdateError::InvalidPe64("PE 头偏移越界".into()));
    }
    f.seek(SeekFrom::Start(e_lfanew))
        .map_err(|e| UpdateError::Io(e.to_string()))?;
    let mut pe = [0u8; 6];
    f.read_exact(&mut pe)
        .map_err(|e| UpdateError::Io(e.to_string()))?;
    if &pe[0..4] != b"PE\0\0" {
        return Err(UpdateError::InvalidPe64("缺少 PE 签名".into()));
    }
    let machine = u16::from_le_bytes([pe[4], pe[5]]);
    if machine != 0x8664 {
        return Err(UpdateError::InvalidPe64(format!(
            "非 x64 架构镜像 (0x{machine:04x})"
        )));
    }
    Ok(())
}

pub fn check_dir_writable(dir: &Path) -> Result<(), UpdateError> {
    let seq = WRITE_PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let probe = dir.join(format!(".focuswindow_write_test_{pid}_{seq}.tmp"));
    let write_res = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .and_then(|mut f| f.write_all(b"1"));
    match write_res {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(_) => {
            let _ = fs::remove_file(&probe);
            Err(UpdateError::ReadOnlyDir(
                "当前程序目录只读，无法自动更新，请前往发布页手动下载。".into(),
            ))
        }
    }
}

// =========================================================================
// WinHTTP 原生请求（自动系统代理 + 系统 TLS 1.2/1.3）
// =========================================================================
struct WinHttpHandle(*mut c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

struct ParsedUrl {
    host: String,
    port: u16,
    object_name: String,
    https: bool,
}

fn crack_url(url: &str) -> Result<ParsedUrl, UpdateError> {
    let wurl = wide(url);
    let mut host_buf = vec![0u16; 512];
    let mut path_buf = vec![0u16; 2048];
    let mut extra_buf = vec![0u16; 2048];
    let mut comps = URL_COMPONENTS {
        dwStructSize: size_of::<URL_COMPONENTS>() as u32,
        lpszHostName: host_buf.as_mut_ptr(),
        dwHostNameLength: host_buf.len() as u32,
        lpszUrlPath: path_buf.as_mut_ptr(),
        dwUrlPathLength: path_buf.len() as u32,
        lpszExtraInfo: extra_buf.as_mut_ptr(),
        dwExtraInfoLength: extra_buf.len() as u32,
        ..Default::default()
    };
    let ok = unsafe { WinHttpCrackUrl(wurl.as_ptr(), 0, 0, &mut comps) };
    if ok == 0 {
        return Err(UpdateError::Network("无效的请求地址".into()));
    }
    let https = match comps.nScheme {
        WINHTTP_INTERNET_SCHEME_HTTPS => true,
        WINHTTP_INTERNET_SCHEME_HTTP => false,
        _ => return Err(UpdateError::Network("仅支持 HTTP/HTTPS 协议".into())),
    };
    let host = String::from_utf16_lossy(&host_buf[..comps.dwHostNameLength as usize]);
    let path = String::from_utf16_lossy(&path_buf[..comps.dwUrlPathLength as usize]);
    let extra = String::from_utf16_lossy(&extra_buf[..comps.dwExtraInfoLength as usize]);
    let mut object_name = String::with_capacity(path.len() + extra.len() + 1);
    if path.is_empty() {
        object_name.push('/');
    } else {
        object_name.push_str(&path);
    }
    object_name.push_str(&extra);
    Ok(ParsedUrl {
        host,
        port: comps.nPort,
        object_name,
        https,
    })
}

fn winhttp_last_err(stage: &str) -> UpdateError {
    let code = unsafe { GetLastError() };
    if code == ERROR_WINHTTP_TIMEOUT {
        UpdateError::Timeout
    } else if code == ERROR_WINHTTP_NAME_NOT_RESOLVED {
        UpdateError::Network("无法解析服务器域名".into())
    } else if code == ERROR_WINHTTP_CANNOT_CONNECT {
        UpdateError::Network("无法连接到服务器".into())
    } else {
        UpdateError::Network(format!("{stage} (错误码 {code})"))
    }
}

unsafe fn open_winhttp_request(
    url: &str,
    headers: &str,
    receive_timeout_ms: i32,
    follow_redirects: bool,
) -> Result<(WinHttpHandle, WinHttpHandle, WinHttpHandle, u32), UpdateError> {
    http_request(url, headers, receive_timeout_ms, follow_redirects, None)
}

unsafe fn http_request(
    url: &str, headers: &str, receive_timeout_ms: i32, follow_redirects: bool,
    body: Option<&[u8]>,
) -> Result<(WinHttpHandle, WinHttpHandle, WinHttpHandle, u32), UpdateError> {
    let parsed = crack_url(url)?;
    let agent = wide(&format!("FocusWindow/{CURRENT_VERSION}"));
    let session = WinHttpHandle(WinHttpOpen(
        agent.as_ptr(),
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        null(),
        null(),
        0,
    ));
    if session.0.is_null() {
        return Err(winhttp_last_err("初始化网络会话失败"));
    }
    let whost = wide(&parsed.host);
    let connect = WinHttpHandle(WinHttpConnect(session.0, whost.as_ptr(), parsed.port, 0));
    if connect.0.is_null() {
        return Err(winhttp_last_err("建立连接失败"));
    }
    let wpath = wide(&parsed.object_name);
    let flags = if parsed.https { WINHTTP_FLAG_SECURE } else { 0 };
    let request = WinHttpHandle(WinHttpOpenRequest(
        connect.0,
        if body.is_some() { w!("POST") } else { w!("GET") },
        wpath.as_ptr(),
        null(),
        null(),
        null(),
        flags,
    ));
    if request.0.is_null() {
        return Err(winhttp_last_err("创建请求失败"));
    }
    let _ = WinHttpSetTimeouts(request.0, 10_000, 10_000, 15_000, receive_timeout_ms);
    if follow_redirects {
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP;
        let _ = WinHttpSetOption(
            request.0,
            WINHTTP_OPTION_REDIRECT_POLICY,
            (&policy as *const u32).cast(),
            size_of::<u32>() as u32,
        );
    } else {
        let disable: u32 = WINHTTP_DISABLE_REDIRECTS;
        if WinHttpSetOption(
            request.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            (&disable as *const u32).cast(),
            size_of::<u32>() as u32,
        ) == 0
        {
            return Err(winhttp_last_err("配置重定向选项失败"));
        }
    }
    let wheaders: Vec<u16> = headers.encode_utf16().collect();
    let (hdr_ptr, hdr_len) = if wheaders.is_empty() {
        (null(), 0)
    } else {
        (wheaders.as_ptr(), wheaders.len() as u32)
    };
    let (data, len) = body.map_or((null(), 0), |b| (b.as_ptr().cast(), b.len() as u32));
    if WinHttpSendRequest(request.0, hdr_ptr, hdr_len, data, len, len, 0) == 0 {
        return Err(winhttp_last_err("发送请求失败"));
    }
    if WinHttpReceiveResponse(request.0, null_mut()) == 0 {
        return Err(winhttp_last_err("接收响应失败"));
    }
    let mut status: u32 = 0;
    let mut status_len = size_of::<u32>() as u32;
    if WinHttpQueryHeaders(
        request.0,
        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
        null(),
        (&mut status as *mut u32).cast(),
        &mut status_len,
        null_mut(),
    ) == 0
    {
        return Err(winhttp_last_err("读取响应状态失败"));
    }
    Ok((session, connect, request, status))
}

/// Validate a real HTTPS response through Windows' automatic proxy.
pub fn chatgpt_reachable() -> bool {
    unsafe {
        open_winhttp_request("https://chatgpt.com/", "", 4000, false)
            .is_ok_and(|(_, _, _, status)| (200..400).contains(&status))
    }
}

unsafe fn query_header_string(req: *mut c_void, level: u32) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut bytes = (buf.len() * 2) as u32;
    if WinHttpQueryHeaders(
        req,
        level,
        null(),
        buf.as_mut_ptr().cast(),
        &mut bytes,
        null_mut(),
    ) == 0
    {
        return None;
    }
    let len = (bytes as usize) / 2;
    let s = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
    let trimmed = s.trim_matches('\0').trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn qq_avatar_urls(number: &str) -> Vec<String> {
    if !(5..=12).contains(&number.len()) || !number.bytes().all(|b| b.is_ascii_digit()) { return vec![]; }
    vec![
        format!("https://q1.qlogo.cn/g?b=qq&nk={number}&s=0"),
        format!("https://q1.qlogo.cn/g?b=qq&nk={number}&s=5"),
        format!("https://q1.qlogo.cn/g?b=qq&nk={number}&s=640"),
        format!("https://q1.qlogo.cn/g?b=qq&nk={number}"),
        format!("https://q2.qlogo.cn/headimg_dl?dst_uin={number}&spec=640&img_type=jpg"),
    ]
}

fn trusted_qq_avatar_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == "qlogo.cn" || host.ends_with(".qlogo.cn") || host == "qpic.cn" || host.ends_with(".qpic.cn")
}

fn qq_avatar_download(url: &str) -> Option<Vec<u8>> {
    unsafe {
        // Permit only bounded HTTPS redirects to explicitly trusted Tencent avatar hosts.
        let mut current = url.to_owned();
        let mut hops = 0;
        let (_session, _connection, req) = loop {
            let parsed = crack_url(&current).ok()?;
            if !parsed.https || parsed.port != 443 || !trusted_qq_avatar_host(&parsed.host) { return None; }
            let (session, connection, req, status) = open_winhttp_request(&current, "", 3000, false).ok()?;
            if status == 200 { break (session, connection, req); }
            if !matches!(status, 301 | 302 | 303 | 307 | 308) || hops >= 3 { return None; }
            let next = query_header_string(req.0, WINHTTP_QUERY_LOCATION)?;
            current = if next.starts_with("//") { format!("https:{next}") }
                else if next.starts_with('/') { format!("https://{}{next}", parsed.host) }
                else { next };
            hops += 1;
        };
        let mut data = Vec::new();
        let mut buf = [0u8; 8192];
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        loop {
            if std::time::Instant::now() >= deadline { return None; }
            let mut read = 0u32;
            if WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read) == 0 { return None; }
            if read == 0 { break; }
            if data.len().saturating_add(read as usize) > 8 * 1024 * 1024 { return None; }
            data.extend_from_slice(&buf[..read as usize]);
        }
        if data.starts_with(&[0xff,0xd8,0xff]) || data.starts_with(b"\x89PNG\r\n\x1a\n") { Some(data) } else { None }
    }
}

pub fn qq_avatar_candidates(number: &str) -> Vec<(usize,Vec<u8>)> {
    // Parallel requests run off the UIA worker; compare actual decoded dimensions.
    std::thread::scope(|scope| {
        let tasks: Vec<_> = qq_avatar_urls(number).into_iter()
            .map(|url| scope.spawn(move || qq_avatar_download(&url))).collect();
        tasks.into_iter().enumerate().filter_map(|(i,t)| t.join().ok().flatten().map(|bytes|(i,bytes))).collect()
    })
}

#[test]
fn qq_avatar_variants_and_number_validation() {
    let urls = qq_avatar_urls("123456789");
    assert_eq!(urls.len(), 5);
    assert!(urls[0].ends_with("&s=0"));
    assert!(urls[1].ends_with("&s=5"));
    assert!(urls[2].ends_with("&s=640"));
    assert!(urls[3].ends_with("nk=123456789"));
    assert!(qq_avatar_urls("1&x=2").is_empty());
    assert!(trusted_qq_avatar_host("q1.qlogo.cn"));
    assert!(trusted_qq_avatar_host("thirdqq.qlogo.cn"));
    assert!(!trusted_qq_avatar_host("qlogo.cn.example.com"));
}

unsafe fn read_winhttp_body(req: *mut c_void) -> Result<Vec<u8>, UpdateError> {
    let mut body = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let mut read = 0u32;
        if WinHttpReadData(req, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read) == 0 {
            return Err(winhttp_last_err("读取版本信息失败"));
        }
        if read == 0 {
            break;
        }
        if body.len().saturating_add(read as usize) > MAX_API_BYTES {
            return Err(UpdateError::InvalidResponse("响应体积过大".into()));
        }
        body.extend_from_slice(&buf[..read as usize]);
    }
    Ok(body)
}

fn parse_tag_from_location(location: &str) -> Option<String> {
    let clean = location.split('#').next()?.split('?').next()?.trim_end_matches('/');
    let (_, tag) = clean.rsplit_once("/releases/tag/")?;
    if tag.is_empty() || tag.contains('/') {
        return None;
    }
    Some(tag.to_owned())
}

fn resolve_url(origin: &str, href: &str) -> String {
    if href.starts_with("https://") || href.starts_with("http://") {
        href.to_owned()
    } else if href.starts_with('/') {
        format!("{}{href}", origin.trim_end_matches('/'))
    } else {
        format!("{}/{href}", origin.trim_end_matches('/'))
    }
}

fn find_ascii_ci(haystack: &str, needle_lower: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    h.windows(n.len()).position(|w| {
        w.iter()
            .zip(n.iter())
            .all(|(a, b)| a.to_ascii_lowercase() == *b)
    })
}

fn rfind_ascii_ci(haystack: &str, needle_lower: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    h.windows(n.len()).rposition(|w| {
        w.iter()
            .zip(n.iter())
            .all(|(a, b)| a.to_ascii_lowercase() == *b)
    })
}

fn find_sha256_in_fragment(fragment: &str) -> Option<String> {
    let mut offset = 0usize;
    while let Some(rel) = find_ascii_ci(&fragment[offset..], "sha256:") {
        let start = offset + rel + 7;
        let rest = &fragment[start..];
        let bytes = rest.as_bytes();
        if bytes.len() >= 64
            && bytes[..64].iter().all(u8::is_ascii_hexdigit)
            && bytes.get(64).is_none_or(|b| !b.is_ascii_hexdigit())
        {
            return Some(rest[..64].to_ascii_lowercase());
        }
        offset = start;
    }
    None
}

/// 从 GitHub `releases/expanded_assets/<tag>` HTML 片段中精准匹配 `FocusWindow.exe`
/// 下载链接，并在同一资产项范围内提取对应的 `sha256:<64 hex>`（防止多资产串用）。
fn parse_expanded_assets_html(
    html: &str,
    tag: &str,
    download_origin: &str,
) -> Result<(String, Option<String>), UpdateError> {
    let expected_suffix = format!("/releases/download/{tag}/{ASSET_NAME}");
    let mut search_from = 0usize;
    let mut matched: Option<(usize, usize, String)> = None;

    while let Some(rel) = find_ascii_ci(&html[search_from..], "href=") {
        let attr_pos = search_from + rel;
        let val_start = attr_pos + 5;
        let Some(quote) = html.as_bytes().get(val_start).copied() else {
            break;
        };
        if quote != b'"' && quote != b'\'' {
            search_from = val_start;
            continue;
        }
        let inner_start = val_start + 1;
        let Some(end_rel) = html[inner_start..].find(quote as char) else {
            break;
        };
        let href = html[inner_start..inner_start + end_rel].trim();
        let href_end = inner_start + end_rel + 1;
        let href_path = href.split('#').next().unwrap_or(href).split('?').next().unwrap_or(href);
        if href_path.ends_with(&expected_suffix) {
            matched = Some((attr_pos, href_end, resolve_url(download_origin, href)));
            break;
        }
        search_from = href_end;
    }

    let Some((href_pos, href_end, download_url)) = matched else {
        return Err(UpdateError::NoWindowsAsset);
    };

    // 向后截断到当前 </li>、下一个 <li 或下一个 /releases/download/，绝不跨资产读取 sha256。
    let tail = &html[href_end..];
    let mut end_rel = tail.len();
    for marker in ["</li>", "<li", "/releases/download/"] {
        if let Some(pos) = find_ascii_ci(tail, marker) {
            end_rel = end_rel.min(pos);
        }
    }
    let after_slice = &tail[..end_rel];
    let mut sha256 = find_sha256_in_fragment(after_slice);

    // 兜底：若未来页面将 digest 放到同一 <li> 内链接之前，仅在未闭合的同一 <li> 内向前查找。
    if sha256.is_none() {
        let before = &html[..href_pos];
        if let Some(li_open) = rfind_ascii_ci(before, "<li") {
            let inside_li = &before[li_open..];
            if find_ascii_ci(inside_li, "</li>").is_none()
                && find_ascii_ci(inside_li, "/releases/download/").is_none()
            {
                sha256 = find_sha256_in_fragment(inside_li);
            }
        }
    }

    Ok((download_url, sha256))
}


const GH_CREDENTIAL: &str = "FocusWindow/GitHubConnect/v1";
const GH_USER: &str = "https://api.github.com/user";
const GH_DEVICE: &str = "https://github.com/login/device/code";
const GH_TOKEN: &str = "https://github.com/login/oauth/access_token";
const GH_VERIFY: &str = "https://github.com/login/device";
#[derive(Default)]
struct GithubState {
    generation: u64,
    running: bool,
    message: String,
    quota: Option<(u64,u64,u64)>,
    blocked_until: u64,
}
static GITHUB: Mutex<GithubState> = Mutex::new(GithubState {
    generation:0, running:false, message:String::new(), quota:None, blocked_until:0
});
fn epoch_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}
fn safe_gh_field(s:&str)->bool {
    !s.is_empty() && s.len()<=2048 && s.bytes().all(|b|b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
fn github_client_id()->Option<String>{
    let value=std::env::var("FOCUSWINDOW_GITHUB_CLIENT_ID").ok()
        .or_else(||std::env::current_exe().ok().and_then(|p|p.parent().map(|d|d.join("github-client-id.txt"))).and_then(|p|fs::read_to_string(p).ok()))
        .or_else(||option_env!("FOCUSWINDOW_GITHUB_CLIENT_ID").map(str::to_owned))
        // Public OAuth application identifier; not a client secret or access token.
        .or_else(||Some("Ov23limObvgYaUscUxS1".to_owned()))?;
    let s=value.trim();
    safe_gh_field(s).then(||s.to_owned())
}
// Read only this application's own, explicitly authorized credential.
fn github_credential()->Option<(String,String)>{
    unsafe {
        let target=wide(GH_CREDENTIAL);
        let mut raw: *mut CREDENTIALW=null_mut();
        if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw)==0 || raw.is_null(){return None;}
        let result=(||{
            let c=&*raw;
            if c.CredentialBlob.is_null() || c.CredentialBlobSize==0 || c.CredentialBlobSize>2048{return None;}
            let token=std::str::from_utf8(std::slice::from_raw_parts(c.CredentialBlob,c.CredentialBlobSize as usize)).ok()?.to_owned();
            if !safe_gh_field(&token){return None;}
            let mut n=0;
            if !c.UserName.is_null(){while n<128 && *c.UserName.add(n)!=0 {n+=1;}}
            let login=if n==0 {String::new()}else{String::from_utf16_lossy(std::slice::from_raw_parts(c.UserName,n))};
            Some((login,token))
        })();
        CredFree(raw.cast());
        result
    }
}
fn save_github_credential(login:&str,token:&str)->bool{
    if !safe_gh_field(token)||!safe_gh_field(login){return false;}
    unsafe{
        let mut target=wide(GH_CREDENTIAL);
        let mut user=wide(login);
        let mut bytes=token.as_bytes().to_vec();
        let mut cred:CREDENTIALW=std::mem::zeroed();
        cred.Type=CRED_TYPE_GENERIC;
        cred.TargetName=target.as_mut_ptr();
        cred.UserName=user.as_mut_ptr();
        cred.CredentialBlobSize=bytes.len() as u32;
        cred.CredentialBlob=bytes.as_mut_ptr();
        cred.Persist=CRED_PERSIST_LOCAL_MACHINE;
        let ok=CredWriteW(&cred,0)!=0;
        bytes.fill(0);
        ok
    }
}
fn delete_github_credential()->bool{
    unsafe{CredDeleteW(wide(GH_CREDENTIAL).as_ptr(),CRED_TYPE_GENERIC,0)!=0}
}
fn gh_header(req:*mut c_void,name:&str)->Option<String>{
    unsafe{
        let key=wide(name);
        let mut buf=[0u16;256];
        let mut size=(buf.len()*2) as u32;
        if WinHttpQueryHeaders(req,WINHTTP_QUERY_CUSTOM,key.as_ptr(),buf.as_mut_ptr().cast(),&mut size,null_mut())==0{return None;}
        Some(String::from_utf16_lossy(&buf[..((size/2) as usize).min(buf.len())]).trim_matches('\0').trim().to_owned())
    }
}
fn gh_rate(req:*mut c_void)->Option<(u64,u64,u64)>{
    Some((gh_header(req,"X-RateLimit-Remaining")?.parse().ok()?,
        gh_header(req,"X-RateLimit-Limit")?.parse().ok()?,
        gh_header(req,"X-RateLimit-Reset")?.parse().ok()?))
}
fn gh_backoff(status:u32,quota:Option<(u64,u64,u64)>,retry:Option<u64>,now:u64)->Option<u64>{
    if status!=403 && status!=429{return None;}
    if let Some(seconds)=retry{return Some(now.saturating_add(seconds.max(1)));}
    if let Some((0,_,reset))=quota{return Some(reset.max(now.saturating_add(1)));}
    if status==429{return Some(now.saturating_add(60));}
    None
}
fn gh_record_response(req:*mut c_void,status:u32){
    let quota=gh_rate(req);
    let retry=gh_header(req,"Retry-After").and_then(|s|s.parse().ok());
    if let Ok(mut state)=GITHUB.lock(){
        if quota.is_some(){state.quota=quota;}
        if let Some(until)=gh_backoff(status,quota,retry,epoch_now()){state.blocked_until=state.blocked_until.max(until);}
    }
}
pub fn github_connect_status()->String{
    let Ok(state)=GITHUB.lock() else{return "GitHub 状态不可用".into();};
    if state.running||!state.message.is_empty(){return state.message.clone();}
    let login=github_credential().map(|(login,_)|login);
    let identity=login.as_deref().map_or("匿名",|s|if s.is_empty(){"已连接"}else{s});
    let quota=state.quota.map(|(r,l,reset)|format!(" {r}/{l} · {}分钟重置",reset.saturating_sub(epoch_now()).div_ceil(60))).unwrap_or_default();
    if login.is_none() && github_client_id().is_none(){format!("GitHub 匿名 · 未配置 Client ID{quota}")}
    else {format!("GitHub {identity}{quota}")}
}
pub fn github_connect_button()-> &'static str {
    if GITHUB.lock().is_ok_and(|s|s.running){"取消授权"}
    else if github_credential().is_some(){"GitHub 退出"}
    else {"GitHub 登录"}
}
fn gh_refresh(dlg:usize){unsafe{PostMessageW(dlg as HWND,ui::DIALOG_REFRESH,0,0);}}
fn gh_message(generation:u64,dlg:usize,message:String,done:bool)->bool{
    let Ok(mut state)=GITHUB.lock() else{return false;};
    if generation!=state.generation{return false;}
    state.message=message;
    if done{state.running=false;}
    drop(state);
    gh_refresh(dlg);
    true
}
fn gh_active(generation:u64)->bool{
    GITHUB.lock().is_ok_and(|s|s.generation==generation&&s.running)
}
fn gh_json(url:&str,body:Option<&str>,token:Option<&str>)->Result<(u32,serde_json::Value,Option<(u64,u64,u64)>),String>{
    let mut headers=String::from("Accept: application/json\r\n");
    if body.is_some(){headers.push_str("Content-Type: application/x-www-form-urlencoded\r\n");}
    if let Some(t)=token{
        if url!=GH_USER||!safe_gh_field(t){return Err("GitHub 请求配置异常".into());}
        headers.push_str(&format!("Authorization: Bearer {t}\r\n"));
    }
    unsafe{
        let (_s,_c,r,status)=http_request(url,&headers,10_000,false,body.map(str::as_bytes)).map_err(|_|"GitHub 网络请求失败".to_owned())?;
        let quota=gh_rate(r.0);
        let data=read_winhttp_body(r.0).map_err(|_|"GitHub 响应读取失败".to_owned())?;
        let value=serde_json::from_slice(&data).map_err(|_|"GitHub 响应格式异常".to_owned())?;
        Ok((status,value,quota))
    }
}
fn github_device_login(client_id:&str,generation:u64,dlg:usize)->Result<(),String>{
    let (status,v,_)=gh_json(GH_DEVICE,Some(&format!("client_id={client_id}")),None)?;
    if status!=200{return Err(format!("设备授权请求失败 HTTP {status}"));}
    let device=v["device_code"].as_str().filter(|s|safe_gh_field(s)).ok_or("设备授权码缺失")?;
    let code=v["user_code"].as_str().filter(|s|safe_gh_field(s)&&s.len()<=24).ok_or("用户授权码缺失")?;
    if v["verification_uri"].as_str()!=Some(GH_VERIFY){return Err("GitHub 授权地址异常".into());}
    let expires=v["expires_in"].as_u64().ok_or("授权期限缺失")?.min(1800);
    let mut interval=v["interval"].as_u64().unwrap_or(5).max(5);
    let deadline=Instant::now()+Duration::from_secs(expires);
    if !gh_message(generation,dlg,format!("GitHub 授权码：{code}"),false){return Ok(());}
    unsafe{open_release_page(dlg as HWND,GH_VERIFY);}
    loop{
        let next=Instant::now()+Duration::from_secs(interval.min(1800));
        while Instant::now()<next{
            if !gh_active(generation){return Ok(());}
            if Instant::now()>=deadline{return Err("GitHub 授权已过期".into());}
            std::thread::sleep(Duration::from_millis(200));
        }
        let body=format!("client_id={client_id}&device_code={device}&grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code");
        let (status,response,_)=gh_json(GH_TOKEN,Some(&body),None)?;
        if let Some(token)=response["access_token"].as_str().filter(|s|safe_gh_field(s)){
            if !gh_active(generation){return Ok(());}
            let (status,user,quota)=gh_json(GH_USER,None,Some(token))?;
            if status!=200{return Err("GitHub 用户身份校验失败".into());}
            let login=user["login"].as_str().filter(|s|safe_gh_field(s)).ok_or("GitHub 用户名缺失")?;
            let mut state=GITHUB.lock().map_err(|_|"GitHub 状态异常")?;
            if state.generation!=generation||!state.running{return Ok(());}
            if !save_github_credential(login,token){return Err("Windows 凭据保存失败".into());}
            state.quota=quota;
            state.blocked_until=0;
            state.running=false;
            state.message.clear();
            drop(state);
            gh_refresh(dlg);
            return Ok(());
        }
        match response["error"].as_str(){
            Some("authorization_pending")=>{},
            Some("slow_down")=>interval=response["interval"].as_u64().unwrap_or(interval.saturating_add(5)).max(interval.saturating_add(5)),
            Some("access_denied")=>return Err("GitHub 授权已取消".into()),
            Some("expired_token")=>return Err("GitHub 授权已过期".into()),
            _ if status==429=>interval=interval.saturating_add(5),
            _=>return Err(format!("GitHub 授权失败 HTTP {status}")),
        }
    }
}
pub fn github_connect_click(dlg:HWND){
    let Ok(mut state)=GITHUB.lock()else{return;};
    state.generation=state.generation.wrapping_add(1);
    let generation=state.generation;
    if state.running{
        state.running=false;state.message="GitHub 授权已取消".into();return;
    }
    if github_credential().is_some(){
        if delete_github_credential(){state.message.clear();state.quota=None;state.blocked_until=0;}
        else{state.message="GitHub 本地凭据删除失败".into();}
        return;
    }
    let Some(id)=github_client_id()else{
        state.message="缺少 Client ID：配置 github-client-id.txt".into();return;
    };
    state.running=true;
    state.message="GitHub 正在请求设备授权…".into();
    let dlg=dlg as usize;
    drop(state);
    std::thread::spawn(move||{
        if let Err(error)=github_device_login(&id,generation,dlg){gh_message(generation,dlg,error,true);}
    });
}
#[test]
fn github_connect_rate_limit_classification(){
    assert_eq!(gh_backoff(403,Some((0,60,200)),None,100),Some(200));
    assert_eq!(gh_backoff(403,Some((59,60,200)),None,100),None);
    assert_eq!(gh_backoff(429,None,Some(12),100),Some(112));
    assert_eq!(gh_backoff(429,None,None,100),Some(160));
    assert!(!safe_gh_field("bad\r\nheader"));
}

fn check_release_api(
    api_url: &str,
    etag: Option<&str>,
    current_version: &str,
) -> Result<CheckOutcome, UpdateError> {
    let mut headers = String::from("Accept: application/vnd.github+json\r\n");
    if let Some(tag) = etag.map(str::trim).filter(|s| !s.is_empty()) {
        headers.push_str("If-None-Match: ");
        headers.push_str(tag);
        headers.push_str("\r\n");
    }
    let github = api_url == DEFAULT_RELEASE_API;
    if github {
        if GITHUB.lock().is_ok_and(|s|s.blocked_until>epoch_now()){return Err(UpdateError::RateLimited);}
        if let Some((_,token))=github_credential(){headers.push_str(&format!("Authorization: Bearer {token}\r\n"));}
    }
    unsafe {
        let (_session, _connect, req, status) =
            open_winhttp_request(api_url, &headers, 15_000, !github)?;
        if github {gh_record_response(req.0,status);}
        if status == 304 {
            return Ok(CheckOutcome::NotModified);
        }
        if github && status==401 {
            // Revoked credentials do not silently masquerade as an authenticated session.
            if let Ok(mut s)=GITHUB.lock(){s.message="GitHub 授权失效，请退出后重新登录".into();}
            return Err(UpdateError::Network("GitHub 授权失效（401）".into()));
        }
        if status == 429 || (status == 403 && (!github || GITHUB.lock().is_ok_and(|s|s.blocked_until>epoch_now()))) {
            return Err(UpdateError::RateLimited);
        }
        if status != 200 {
            return Err(UpdateError::Network(format!("HTTP {status}")));
        }
        let next_etag = query_header_string(req.0, WINHTTP_QUERY_ETAG);
        let body = read_winhttp_body(req.0)?;
        if api_url==DEFAULT_RELEASE_API {parse_release_list(&body,current_version,next_etag)} else {parse_release_json(&body, current_version, next_etag)}
    }
}

fn check_release_via_redirect(
    latest_url: &str,
    api_tags_base: &str,
    expanded_assets_base: &str,
    download_origin: &str,
    current_version: &str,
) -> Result<CheckOutcome, UpdateError> {
    let current = Version::parse(current_version)
        .ok_or_else(|| UpdateError::InvalidResponse("当前版本号格式异常".into()))?;

    let (tag, html_url) = unsafe {
        let (_session, _connect, req, status) =
            open_winhttp_request(latest_url, "Accept: text/html\r\n", 15_000, false)?;
        if status == 403 || status == 429 {
            return Err(UpdateError::RateLimited);
        }
        if !matches!(status, 301 | 302 | 303 | 307 | 308) {
            return Err(UpdateError::Network(format!("HTTP {status}")));
        }
        let location = query_header_string(req.0, WINHTTP_QUERY_LOCATION)
            .ok_or_else(|| UpdateError::InvalidResponse("缺少版本重定向地址".into()))?;
        let tag = parse_tag_from_location(&location)
            .ok_or_else(|| UpdateError::InvalidResponse("无法从重定向地址解析最新版本号".into()))?;
        let clean_loc = location
            .split('#')
            .next()
            .unwrap_or(&location)
            .split('?')
            .next()
            .unwrap_or(&location);
        (tag, resolve_url(download_origin, clean_loc))
    };

    let remote = Version::parse(&tag)
        .ok_or_else(|| UpdateError::InvalidResponse(format!("无法解析版本号 {tag}")))?;
    if !is_newer_stable(&remote, &current) {
        return Ok(CheckOutcome::UpToDate {
            latest_tag: tag,
            etag: None,
        });
    }

    // 确有新版本：先尝试 GitHub API 获取完整元数据（含 size/digest），受限或非 200 时自动降级 expanded_assets。
    let api_url = format!("{}/{tag}", api_tags_base.trim_end_matches('/'));
    match check_release_api(&api_url, None, current_version) {
        Ok(outcome) => return Ok(outcome),
        Err(UpdateError::NoWindowsAsset) => return Err(UpdateError::NoWindowsAsset),
        Err(_) => {}
    }

    let expanded_url = format!("{}/{tag}", expanded_assets_base.trim_end_matches('/'));
    let body = unsafe {
        let (_session, _connect, req, status) =
            open_winhttp_request(&expanded_url, "Accept: text/html\r\n", 15_000, true)?;
        if status == 403 || status == 429 {
            return Err(UpdateError::RateLimited);
        }
        if status != 200 {
            return Err(UpdateError::Network(format!("HTTP {status}")));
        }
        read_winhttp_body(req.0)?
    };
    let html = String::from_utf8_lossy(&body);
    let (download_url, sha256) = parse_expanded_assets_html(&html, &tag, download_origin)?;
    Ok(CheckOutcome::UpdateAvailable {
        info: ReleaseInfo {
            tag,
            version: remote.normalized(),
            html_url,
            body: String::new(),
            download_url,
            asset_size: 0,
            sha256,
        },
        etag: None,
    })
}

fn parse_release_list(bytes:&[u8],current:&str,etag:Option<String>)->Result<CheckOutcome,UpdateError> {
    let releases:Vec<GithubRelease>=serde_json::from_slice(bytes).map_err(|e|UpdateError::InvalidResponse(e.to_string()))?;
    let current_version=Version::parse(current).ok_or_else(||UpdateError::InvalidResponse("当前版本号格式异常".into()))?;
    let mut best:Option<(Version,ReleaseInfo)>=None;
    let mut latest:Option<Version>=None;
    for rel in releases {
        if rel.draft {continue;}
        let Some(version)=Version::parse(&rel.tag_name) else{continue;};
        if !rel.prerelease || workspace_preview_channel(&current_version) {
            if latest.as_ref().is_none_or(|v|version>*v){latest=Some(version.clone());}
        }
        let encoded=serde_json::to_vec(&rel).map_err(|e|UpdateError::InvalidResponse(e.to_string()))?;
        match parse_release_json(&encoded,current,None) {
            Ok(CheckOutcome::UpdateAvailable{info,..})=>{
                // Only versioned files from our own fork; require GitHub asset SHA-256.
                let prefix=format!("https://github.com/Chow-Alston/FocusWindow/releases/download/{}/",info.tag);
                if info.download_url.starts_with(&prefix) && info.sha256.is_some() && info.asset_size>0 &&
                    best.as_ref().is_none_or(|(v,_)|version>*v){best=Some((version,info));}
            }
            Ok(_) | Err(UpdateError::NoWindowsAsset)=>{},
            Err(e)=>return Err(e)
        }
    }
    if let Some((_,info))=best {Ok(CheckOutcome::UpdateAvailable{info,etag})}
    else {Ok(CheckOutcome::UpToDate{latest_tag:latest.map(|v|v.normalized()).unwrap_or_else(||current.to_owned()),etag})}
}
#[test]
fn workspace_preview_release_channel_handles_empty_and_versioned_assets() {
    assert!(matches!(parse_release_list(b"[]","1.4.0-preview.7",None).unwrap(),CheckOutcome::UpToDate{..}));
    let digest="a".repeat(64);
    let body=format!(r#"[{{"tag_name":"v1.4.0-preview.8","prerelease":true,"assets":[{{"name":"FocusWindow-Workspace-v1.4.0-preview.8.exe","browser_download_url":"https://github.com/Chow-Alston/FocusWindow/releases/download/v1.4.0-preview.8/FocusWindow-Workspace-v1.4.0-preview.8.exe","size":1000,"digest":"sha256:{digest}"}}]}}]"#);
    assert!(matches!(parse_release_list(body.as_bytes(),"1.4.0-preview.7",None).unwrap(),CheckOutcome::UpdateAvailable{..}));
    assert!(matches!(parse_release_list(body.as_bytes(),"1.3.0",None).unwrap(),CheckOutcome::UpToDate{..}));
    let numeric = body.replace("1.4.0-preview.8", "1.4.9999");
    assert!(matches!(parse_release_list(numeric.as_bytes(),"1.4.0-preview.17",None).unwrap(),CheckOutcome::UpdateAvailable{..}));
    assert!(matches!(parse_release_list(numeric.as_bytes(),CURRENT_VERSION,None).unwrap(),CheckOutcome::UpdateAvailable{..}));
    assert!(matches!(parse_release_list(numeric.as_bytes(),"1.3.0",None).unwrap(),CheckOutcome::UpToDate{..}));
}

pub fn check_release(
    api_url: &str,
    etag: Option<&str>,
    current_version: &str,
) -> Result<CheckOutcome, UpdateError> {
    if api_url == DEFAULT_RELEASE_PAGE {
        return check_release_api(DEFAULT_RELEASE_API,etag,current_version);
    }
    check_release_api(api_url, etag, current_version)
}

/// This gate is independent of the network parser and applies again at install.
pub fn validate_update_candidate(info:&ReleaseInfo,current_version:&str)->Result<Version,UpdateError> {
    let reject=|msg:&str|UpdateError::InvalidResponse(msg.to_owned());
    let current=Version::parse(current_version).ok_or_else(||reject("当前版本无效"))?;
    let remote=Version::parse(&info.tag).ok_or_else(||reject("发行标签无效"))?;
    if remote.prerelease.is_some() || remote<=current || info.version!=remote.normalized() || info.tag!=format!("v{}",remote.normalized()) {
        return Err(reject("拒绝旧版本、同版本、旧 Preview 渠道或不一致的版本标签"));
    }
    let expected=format!("https://github.com/Chow-Alston/FocusWindow/releases/download/{}/FocusWindow-Workspace-{}.exe",info.tag,info.tag);
    if info.download_url!=expected || info.asset_size==0 || info.sha256.as_ref().is_none_or(|s|s.len()!=64 || !s.bytes().all(|b|b.is_ascii_hexdigit())) {
        return Err(reject("拒绝来源、文件名、大小或 SHA-256 不符合发行规范的安装包"));
    }
    Ok(remote)
}

// Query the native fixed VERSIONINFO without executing the downloaded file.
#[link(name="version")]
extern "system" {
    #[link_name="GetFileVersionInfoSizeW"]
    fn version_size(path:*const u16,handle:*mut u32)->u32;
    #[link_name="GetFileVersionInfoW"]
    fn version_read(path:*const u16,handle:u32,len:u32,data:*mut c_void)->i32;
    #[link_name="VerQueryValueW"]
    fn version_query(data:*const c_void,sub:*const u16,value:*mut *mut c_void,len:*mut u32)->i32;
}
fn fixed_version_matches(words:&[u32],expected:&Version)->bool {
    if words.len()<13 || words[0]!=0xFEEF04BD || expected.prerelease.is_some(){return false;}
    let matches=|ms:u32,ls:u32| u64::from(ms>>16)==expected.major && u64::from(ms&0xffff)==expected.minor && u64::from(ls>>16)==expected.patch && ls&0xffff==0;
    matches(words[2],words[3]) && matches(words[4],words[5])
}
fn verify_native_version(path:&Path,expected:&Version)->Result<(),UpdateError>{
    use std::os::windows::ffi::OsStrExt;
    let name:Vec<u16>=path.as_os_str().encode_wide().chain(Some(0)).collect();
    let error=||UpdateError::InvalidResponse("EXE 内部 FileVersion/ProductVersion 缺失或与发行版本不一致".into());
    unsafe{
        let mut handle=0;
        let size=version_size(name.as_ptr(),&mut handle);
        if size==0 || size>4*1024*1024{return Err(error());}
        let mut data=vec![0u8;size as usize];
        if version_read(name.as_ptr(),0,size,data.as_mut_ptr().cast())==0{return Err(error());}
        let mut value:*mut c_void=null_mut();
        let mut len=0;
        let root=[92u16,0];
        if version_query(data.as_ptr().cast(),root.as_ptr(),&mut value,&mut len)==0 || value.is_null() || len<52{return Err(error());}
        let base=data.as_ptr() as usize;
        let address=value as usize;
        if address<base || address.checked_add(52).is_none_or(|end|end>base+data.len()){return Err(error());}
        let words:[u32;13]=std::array::from_fn(|i|std::ptr::read_unaligned(value.cast::<u32>().add(i)));
        if !fixed_version_matches(&words,expected){return Err(error());}
    }
    Ok(())
}
pub fn verify_staged_update(info:&ReleaseInfo,path:&Path)->Result<(),UpdateError>{
    let expected=validate_update_candidate(info,CURRENT_VERSION)?;
    let current_path=std::env::current_exe().map_err(|e|UpdateError::Io(e.to_string()))?;
    let current=Version::parse(CURRENT_VERSION).ok_or_else(||UpdateError::InvalidResponse("当前版本无效".into()))?;
    verify_native_version(&current_path,&current)?;
    validate_pe64(path)?;
    verify_native_version(path,&expected)?;
    let mut file=File::open(path).map_err(|e|UpdateError::Io(e.to_string()))?;
    let actual=file.metadata().map_err(|e|UpdateError::Io(e.to_string()))?.len();
    if actual!=info.asset_size{return Err(UpdateError::SizeMismatch{expected:info.asset_size,actual});}
    let mut hasher=Sha256::new()?;
    let mut buf=[0u8;64*1024];
    loop {let n=file.read(&mut buf).map_err(|e|UpdateError::Io(e.to_string()))?;if n==0{break;}hasher.update(&buf[..n])?;}
    let hash=hasher.finalize_hex()?;
    let expected_hash=info.sha256.as_ref().unwrap();
    if !hash.eq_ignore_ascii_case(expected_hash){return Err(UpdateError::HashMismatch{expected:expected_hash.clone(),actual:hash});}
    Ok(())
}
#[test]
fn workspace_update_rejects_downgrade_and_mismatched_binary_version(){
    fn info(v:&str)->ReleaseInfo {
        ReleaseInfo{tag:format!("v{v}"),version:v.into(),html_url:DEFAULT_RELEASE_PAGE.into(),body:String::new(),download_url:format!("https://github.com/Chow-Alston/FocusWindow/releases/download/v{v}/FocusWindow-Workspace-v{v}.exe"),asset_size:1000,sha256:Some("a".repeat(64))}
    }
    for v in ["1.4.0-preview.12","1.4.0-preview.17","1.4.17","1.4.18","1.5.0-preview.1"] {
        assert!(validate_update_candidate(&info(v),"1.4.18").is_err(),"{v}");
    }
    let good=info("1.4.19");
    assert!(validate_update_candidate(&good,"1.4.18").is_ok());
    let mut wrong=good.clone();wrong.download_url=info("1.4.0-preview.12").download_url;
    assert!(validate_update_candidate(&wrong,"1.4.18").is_err());
    wrong=good.clone();wrong.sha256=None;
    assert!(validate_update_candidate(&wrong,"1.4.18").is_err());
    let mut fixed=[0u32;13];fixed[0]=0xFEEF04BD;fixed[2]=0x00010004;fixed[3]=19<<16;fixed[4]=fixed[2];fixed[5]=fixed[3];
    let v=Version::parse("1.4.19").unwrap();
    assert!(fixed_version_matches(&fixed,&v));
    fixed[5]=12<<16;
    assert!(!fixed_version_matches(&fixed,&v));
    fixed[5]=19<<16;fixed[3]=0;
    assert!(!fixed_version_matches(&fixed,&v));
}

pub fn download_and_verify<F>(
    info: &ReleaseInfo,
    exe_dir: &Path,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<PathBuf, UpdateError>
where
    F: FnMut(u64, u64),
{
    check_dir_writable(exe_dir)?;
    let staged = exe_dir.join("FocusWindow.exe.new");
    let _ = fs::remove_file(&staged);
    let res = download_to_path(info, &staged, cancel, &mut on_progress);
    if res.is_err() {
        let _ = fs::remove_file(&staged);
    }
    res.map(|()| staged)
}

fn download_to_path<F>(
    info: &ReleaseInfo,
    dest: &Path,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<(), UpdateError>
where
    F: FnMut(u64, u64),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(UpdateError::Cancelled);
    }
    unsafe {
        let (_session, _connect, req, status) = open_winhttp_request(
            &info.download_url,
            "Accept: application/octet-stream\r\n",
            30_000,
            true,
        )?;
        if status == 403 || status == 429 {
            return Err(UpdateError::RateLimited);
        }
        if status != 200 {
            return Err(UpdateError::Network(format!("下载返回 HTTP {status}")));
        }
        let header_len = query_header_string(req.0, WINHTTP_QUERY_CONTENT_LENGTH)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let total = if info.asset_size > 0 {
            info.asset_size
        } else {
            header_len
        };
        let file = File::create(dest).map_err(|e| UpdateError::Io(e.to_string()))?;
        let mut writer = BufWriter::with_capacity(64 * 1024, file);
        let mut hasher = Sha256::new()?;
        let mut downloaded = 0u64;
        let mut last_reported = 0u64;
        let mut last_tick = Instant::now();
        let mut buf = [0u8; 32 * 1024];

        on_progress(0, total);
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(UpdateError::Cancelled);
            }
            let mut read = 0u32;
            if WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read) == 0 {
                return Err(winhttp_last_err("下载中断"));
            }
            if read == 0 {
                break;
            }
            let chunk = &buf[..read as usize];
            writer
                .write_all(chunk)
                .map_err(|e| UpdateError::Io(e.to_string()))?;
            hasher.update(chunk)?;
            downloaded += read as u64;
            if downloaded.saturating_sub(last_reported) >= PROGRESS_STEP_BYTES
                || last_tick.elapsed() >= Duration::from_millis(PROGRESS_INTERVAL_MS)
            {
                on_progress(downloaded, total);
                last_reported = downloaded;
                last_tick = Instant::now();
            }
        }
        writer.flush().map_err(|e| UpdateError::Io(e.to_string()))?;
        drop(writer);
        on_progress(downloaded, total.max(downloaded));

        if cancel.load(Ordering::Relaxed) {
            return Err(UpdateError::Cancelled);
        }
        let expected_size = if info.asset_size > 0 {
            info.asset_size
        } else {
            header_len
        };
        if expected_size > 0 && downloaded != expected_size {
            return Err(UpdateError::SizeMismatch {
                expected: expected_size,
                actual: downloaded,
            });
        }
        let actual_hash = hasher.finalize_hex()?;
        if let Some(expected) = &info.sha256 {
            if !actual_hash.eq_ignore_ascii_case(expected) {
                return Err(UpdateError::HashMismatch {
                    expected: expected.clone(),
                    actual: actual_hash,
                });
            }
        }
        validate_pe64(dest)?;
        Ok(())
    }
}

// =========================================================================
// 原地替换（MoveFileExW）与无脚本无缝重启（CreateProcessW）
// =========================================================================
pub fn old_exe_path(current_exe: &Path) -> PathBuf {
    let mut name = current_exe
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| "FocusWindow.exe".into());
    name.push(".old");
    current_exe.with_file_name(name)
}

unsafe fn move_replace(from: &Path, to: &Path) -> Result<(), u32> {
    let wf = wide(&from.to_string_lossy());
    let wt = wide(&to.to_string_lossy());
    if MoveFileExW(wf.as_ptr(), wt.as_ptr(), MOVEFILE_REPLACE_EXISTING) != 0 {
        Ok(())
    } else {
        Err(GetLastError())
    }
}

/// 将运行中 EXE 原地替换为已校验的新文件；第二步失败时立即回滚旧文件。
pub fn replace_exe_files(current_exe: &Path, new_exe: &Path) -> Result<PathBuf, UpdateError> {
    let old_exe = old_exe_path(current_exe);
    unsafe {
        if let Err(code) = move_replace(current_exe, &old_exe) {
            return Err(UpdateError::ReplaceFailed(format!(
                "无法备份当前程序 (错误码 {code})"
            )));
        }
        if let Err(code) = move_replace(new_exe, current_exe) {
            let rollback = move_replace(&old_exe, current_exe);
            let suffix = if rollback.is_ok() {
                "已自动恢复原程序"
            } else {
                "原程序恢复失败，请手动将 .old 改回 FocusWindow.exe"
            };
            return Err(UpdateError::ReplaceFailed(format!(
                "替换新版本失败 (错误码 {code})，{suffix}"
            )));
        }
    }
    Ok(old_exe)
}

pub fn rollback_exe_files(current_exe: &Path, new_exe: &Path, old_exe: &Path) {
    unsafe {
        let _ = move_replace(current_exe, new_exe);
        let _ = move_replace(old_exe, current_exe);
    }
}

pub fn launch_updated_exe(
    exe_path: &Path,
    old_pid: u32,
    reattach: &[ReattachTarget],
) -> Result<(), UpdateError> {
    let exe_str = exe_path.to_string_lossy();
    let mut cmd = format!("\"{exe_str}\" --updated-from {old_pid}");
    if !reattach.is_empty() {
        cmd.push_str(" --reattach ");
        cmd.push_str(&format_reattach_arg(reattach));
    }
    let wapp = wide(&exe_str);
    let mut wcmd = wide(&cmd);
    let wdir = exe_path
        .parent()
        .map(|p| wide(&p.to_string_lossy()));
    unsafe {
        let si = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();
        let ok = CreateProcessW(
            wapp.as_ptr(),
            wcmd.as_mut_ptr(),
            null(),
            null(),
            0,
            0,
            null(),
            wdir.as_ref().map_or(null(), |d| d.as_ptr()),
            &si,
            &mut pi,
        );
        if ok == 0 {
            return Err(UpdateError::ReplaceFailed(format!(
                "无法启动新版本进程 (错误码 {})",
                GetLastError()
            )));
        }
        if !pi.hThread.is_null() {
            CloseHandle(pi.hThread);
        }
        if !pi.hProcess.is_null() {
            CloseHandle(pi.hProcess);
        }
    }
    Ok(())
}

/// 新版进程最早期调用（在 FindWindowW 单实例检测之前）：等待旧进程退出并清理 .old 残留。
pub unsafe fn wait_old_process_and_cleanup(old_pid: u32, current_exe: &Path) {
    if old_pid != 0 && old_pid != GetCurrentProcessId() {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, old_pid);
        if !handle.is_null() {
            WaitForSingleObject(handle, 15_000);
            CloseHandle(handle);
        }
    }
    cleanup_old_exe_with_retry(current_exe, 10, Duration::from_millis(150));
}

pub fn cleanup_old_exe_with_retry(current_exe: &Path, attempts: usize, interval: Duration) {
    let old_exe = old_exe_path(current_exe);
    for i in 0..attempts {
        if !old_exe.exists() {
            return;
        }
        if fs::remove_file(&old_exe).is_ok() {
            return;
        }
        if i + 1 < attempts {
            std::thread::sleep(interval);
        }
    }
}

pub unsafe fn open_release_page(owner: HWND, url: &str) {
    let safe_url = if url.starts_with("https://") {
        url
    } else {
        DEFAULT_RELEASE_PAGE
    };
    let wurl = wide(safe_url);
    ShellExecuteW(owner, w!("open"), wurl.as_ptr(), null(), null(), SW_SHOWNORMAL);
}

// =========================================================================
// 后台线程派发（绝不阻塞 Win32 主消息循环）
// =========================================================================
pub fn spawn_check(
    host: HWND,
    tx: Sender<WorkerEvent>,
    api_url: String,
    etag: Option<String>,
    manual: bool,
) {
    let host_raw = host as usize;
    std::thread::spawn(move || {
        let result = check_release(&api_url, etag.as_deref(), CURRENT_VERSION);
        let _ = tx.send(WorkerEvent::CheckDone { manual, result });
        unsafe {
            PostMessageW(host_raw as HWND, UPDATE_EVENT, 0, 0);
        }
    });
}

// Peers are queried only for published releases. Never install a peer or
// treat an Actions artifact as a release. Unknown installed versions stay unknown.
static PEER_BUSY:AtomicBool=AtomicBool::new(false);
static PEER_CACHE:Mutex<Option<HashMap<&'static str,(Option<String>,String)>>> = Mutex::new(None);
fn peer_release(repo:&'static str)->String {
    if GITHUB.lock().is_ok_and(|s|s.blocked_until>epoch_now()){return "限流".into();}
    let cached=PEER_CACHE.lock().ok().and_then(|s|s.as_ref()?.get(repo).cloned());
    let mut headers=String::from("Accept: application/vnd.github+json\r\n");
    if let Some((_,token))=github_credential(){headers.push_str(&format!("Authorization: Bearer {token}\r\n"));}
    if let Some((Some(etag),_))=&cached {headers.push_str(&format!("If-None-Match: {etag}\r\n"));}
    let url=format!("https://api.github.com/repos/Chow-Alston/{repo}/releases?per_page=10");
    unsafe{
        let Ok((_s,_c,r,status))=open_winhttp_request(&url,&headers,15_000,false) else{return "网络失败".into();};
        gh_record_response(r.0,status);
        if status==304 {return cached.map(|(_,v)|v).unwrap_or_else(||"未变化".into());}
        if status!=200 {return format!("HTTP {status}");}
        let Ok(data)=read_winhttp_body(r.0) else{return "读取失败".into();};
        let Ok(v)=serde_json::from_slice::<serde_json::Value>(&data) else{return "格式错误".into();};
        let tag=v.as_array().and_then(|a|a.iter().find(|v|v["draft"].as_bool()==Some(false))).and_then(|v|v["tag_name"].as_str()).unwrap_or("暂无发行版").to_owned();
        let etag=query_header_string(r.0,WINHTTP_QUERY_ETAG);
        if let Ok(mut cache)=PEER_CACHE.lock(){cache.get_or_insert_with(HashMap::new).insert(repo,(etag,tag.clone()));}
        tag
    }
}
pub fn spawn_peer_check(host:HWND,tx:Sender<WorkerEvent>,manual:bool){
    if PEER_BUSY.swap(true,Ordering::AcqRel){return;}
    let host=host as usize;
    std::thread::spawn(move||{
        let summary=format!("发布版本：smooth {} · LiveContainer {}",peer_release("smooth"),peer_release("LiveContainer"));
        PEER_BUSY.store(false,Ordering::Release);
        let _=tx.send(WorkerEvent::PeerCheckDone{manual,summary});
        unsafe{PostMessageW(host as HWND,UPDATE_EVENT,0,0);}
    });
}

pub fn spawn_download(
    host: HWND,
    tx: Sender<WorkerEvent>,
    info: ReleaseInfo,
    exe_dir: PathBuf,
    cancel: Arc<AtomicBool>,
) {
    let host_raw = host as usize;
    std::thread::spawn(move || {
        let progress_tx = tx.clone();
        let result = validate_update_candidate(&info,CURRENT_VERSION).and_then(|_|{
            download_and_verify(&info, &exe_dir, &cancel, move |downloaded, total| {
                let _ = progress_tx.send(WorkerEvent::DownloadProgress { downloaded, total });
                unsafe {PostMessageW(host_raw as HWND, UPDATE_EVENT, 0, 0);}
            }).and_then(|path|{
                if let Err(e)=verify_staged_update(&info,&path){let _=fs::remove_file(&path);return Err(e);}
                Ok(path)
            })
        });
        let _ = tx.send(WorkerEvent::DownloadDone { info, result });
        unsafe {
            PostMessageW(host_raw as HWND, UPDATE_EVENT, 0, 0);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn temp_dir(tag: &str) -> PathBuf {
        let seq = WRITE_PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "focuswindow_updater_{tag}_{}_{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn minimal_pe64(extra: &[u8]) -> Vec<u8> {
        let mut buf = vec![0u8; 128];
        buf[0] = b'M';
        buf[1] = b'Z';
        buf[60..64].copy_from_slice(&64u32.to_le_bytes());
        buf[64..68].copy_from_slice(b"PE\0\0");
        buf[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        buf.extend_from_slice(extra);
        buf
    }

    #[test]
    fn semver_parsing_and_stable_comparison() {
        let v120 = Version::parse("1.2.0").unwrap();
        let v120_v = Version::parse("v1.2.0").unwrap();
        assert_eq!(v120, v120_v);
        assert_eq!(Version::parse("V1.3.2+build.9").unwrap().normalized(), "1.3.2");
        assert!(Version::parse("1.2").is_none());
        assert!(Version::parse("v1.2.3-").is_none());
        assert!(Version::parse("abc").is_none());

        let v130 = Version::parse("v1.3.0").unwrap();
        let v130_rc = Version::parse("v1.3.0-rc.1").unwrap();
        let v120_beta = Version::parse("1.2.0-beta.1").unwrap();

        assert!(is_newer_stable(&v130, &v120));
        assert!(!is_newer_stable(&v120, &v120));
        assert!(!is_newer_stable(&v120, &v130));
        assert!(!is_newer_stable(&v130_rc, &v120));
        assert!(is_newer_stable(&v120, &v120_beta));
        assert!(v130 > v130_rc);
    }

    #[test]
    fn release_json_parsing_handles_assets_digest_and_errors() {
        let valid_hash = "a".repeat(64);
        let body = format!(
            r#"{{
                "tag_name": "v1.3.0",
                "html_url": "https://github.com/Chow-Alston/FocusWindow/releases/tag/v1.3.0",
                "body": "notes",
                "assets": [
                    {{"name": "FocusWindow-macOS.dmg", "browser_download_url": "https://example.com/mac.dmg", "size": 100}},
                    {{"name": "FocusWindow.exe", "browser_download_url": "https://example.com/FocusWindow.exe", "size": 4096, "digest": "sha256:{valid_hash}"}}
                ]
            }}"#
        );
        let out = parse_release_json(body.as_bytes(), "1.2.0", Some("\"etag-1\"".into())).unwrap();
        match out {
            CheckOutcome::UpdateAvailable { info, etag } => {
                assert_eq!(info.tag, "v1.3.0");
                assert_eq!(info.version, "1.3.0");
                assert_eq!(info.asset_size, 4096);
                assert_eq!(info.sha256.as_deref(), Some(valid_hash.as_str()));
                assert_eq!(etag.as_deref(), Some("\"etag-1\""));
            }
            other => panic!("unexpected: {other:?}"),
        }

        // 同版本 -> UpToDate
        assert!(matches!(
            parse_release_json(body.as_bytes(), "1.3.0", None).unwrap(),
            CheckOutcome::UpToDate { .. }
        ));

        // 缺少 FocusWindow.exe -> NoWindowsAsset
        let no_win = r#"{"tag_name":"v1.4.0","assets":[{"name":"mac.dmg","browser_download_url":"https://x","size":1}]}"#;
        assert_eq!(
            parse_release_json(no_win.as_bytes(), "1.2.0", None),
            Err(UpdateError::NoWindowsAsset)
        );
    }

    #[test]
    fn sha256_matches_standard_vectors() {
        assert_eq!(
            sha256_bytes(b"").unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_bytes(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let mut h = Sha256::new().unwrap();
        h.update(b"ab").unwrap();
        h.update(b"c").unwrap();
        assert_eq!(
            h.finalize_hex().unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn pe64_validation_accepts_amd64_and_rejects_corrupt_or_x86() {
        let dir = temp_dir("pe64");
        let good = dir.join("good.exe");
        fs::write(&good, minimal_pe64(b"hello")).unwrap();
        assert!(validate_pe64(&good).is_ok());

        let bad_mz = dir.join("bad_mz.exe");
        fs::write(&bad_mz, b"not a pe file at all, just text padding to exceed 64 bytes........................").unwrap();
        assert!(matches!(validate_pe64(&bad_mz), Err(UpdateError::InvalidPe64(_))));

        let x86 = dir.join("x86.exe");
        let mut pe32 = minimal_pe64(&[]);
        pe32[68..70].copy_from_slice(&0x014cu16.to_le_bytes());
        fs::write(&x86, pe32).unwrap();
        assert!(matches!(validate_pe64(&x86), Err(UpdateError::InvalidPe64(_))));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reattach_triplet_strict_matching_and_arg_parsing() {
        let targets = vec![
            ReattachTarget { hwnd: 1001, pid: 42, start_time: 99999 },
            ReattachTarget { hwnd: 2002, pid: 84, start_time: 88888 },
        ];
        let encoded = format_reattach_arg(&targets);
        let parsed = parse_startup_args(vec![
            "FocusWindow.exe".into(),
            "--updated-from".into(),
            "777".into(),
            "--reattach".into(),
            encoded,
        ]);
        assert!(!parsed.startup);
        assert_eq!(parsed.updated_from, Some(777));
        assert_eq!(parsed.reattach, targets);

        assert!(parsed.reattach[0].matches(1001, 42, 99999));
        assert!(!parsed.reattach[0].matches(1001, 42, 11111));
        assert!(!parsed.reattach[0].matches(1001, 43, 99999));
        assert!(!parsed.reattach[0].matches(1002, 42, 99999));
    }

    #[test]
    fn dir_writable_check_detects_writable_and_unwritable() {
        let dir = temp_dir("writable");
        assert!(check_dir_writable(&dir).is_ok());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);

        let file_as_dir = dir.join("not_a_dir");
        fs::write(&file_as_dir, b"x").unwrap();
        assert!(matches!(
            check_dir_writable(&file_as_dir),
            Err(UpdateError::ReadOnlyDir(_))
        ));
        assert!(matches!(
            check_dir_writable(&dir.join("missing_nested\\sub")),
            Err(UpdateError::ReadOnlyDir(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_exe_files_replaces_and_rolls_back_on_second_step_failure() {
        let dir = temp_dir("replace");
        let cur = dir.join("FocusWindow.exe");
        let new_file = dir.join("FocusWindow.exe.new");
        let old_file = old_exe_path(&cur);

        // 1) Step 2 失败（.new 缺失）时必须把 .old 回滚回 FocusWindow.exe
        fs::write(&cur, b"ORIGINAL-V1").unwrap();
        let err = replace_exe_files(&cur, &new_file).unwrap_err();
        assert!(matches!(err, UpdateError::ReplaceFailed(_)));
        assert_eq!(fs::read(&cur).unwrap(), b"ORIGINAL-V1");
        assert!(!old_file.exists());

        // 2) 正常原地替换：cur -> .old，.new -> cur
        fs::write(&new_file, b"UPDATED-V2").unwrap();
        let returned_old = replace_exe_files(&cur, &new_file).unwrap();
        assert_eq!(returned_old, old_file);
        assert_eq!(fs::read(&cur).unwrap(), b"UPDATED-V2");
        assert_eq!(fs::read(&old_file).unwrap(), b"ORIGINAL-V1");
        assert!(!new_file.exists());

        cleanup_old_exe_with_retry(&cur, 3, Duration::from_millis(10));
        assert!(!old_file.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn winhttp_mock_server_check_etag_304_download_and_hash_rejection() {
        let payload = minimal_pe64(&vec![0x5Au8; 96 * 1024]);
        let good_hash = sha256_bytes(&payload).unwrap();
        let payload_len = payload.len();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let expected_ua = format!("FocusWindow/{CURRENT_VERSION}");

        let server_payload = payload.clone();
        let server_hash = good_hash.clone();
        let server_ua = expected_ua.clone();
        let server = std::thread::spawn(move || {
            for _ in 0..8 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).is_err() {
                    continue;
                }
                let path = req_line.split_whitespace().nth(1).unwrap_or("").to_owned();
                let mut if_none_match = None;
                let mut ua = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = trimmed.split_once(':') {
                        if k.eq_ignore_ascii_case("If-None-Match") {
                            if_none_match = Some(v.trim().to_owned());
                        } else if k.eq_ignore_ascii_case("User-Agent") {
                            ua = Some(v.trim().to_owned());
                        }
                    }
                }
                assert_eq!(ua.as_deref(), Some(server_ua.as_str()));

                if path == "/releases/latest" {
                    if if_none_match.as_deref() == Some("\"v130-etag\"") {
                        let resp = "HTTP/1.1 304 Not Modified\r\nETag: \"v130-etag\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = stream.write_all(resp.as_bytes());
                    } else {
                        let json = format!(
                            r#"{{"tag_name":"v1.3.0","html_url":"https://github.com/Chow-Alston/FocusWindow/releases/tag/v1.3.0","body":"ok","assets":[{{"name":"FocusWindow.exe","browser_download_url":"http://127.0.0.1:{port}/download/FocusWindow.exe","size":{payload_len},"digest":"sha256:{server_hash}"}}]}}"#
                        );
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"v130-etag\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            json.len(),
                            json
                        );
                        let _ = stream.write_all(resp.as_bytes());
                    }
                } else if path == "/rate-limit" {
                    let resp = "HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(resp.as_bytes());
                } else if path == "/download/FocusWindow.exe" {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        server_payload.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(&server_payload);
                } else if path == "/download/not-pe.exe" {
                    let bogus = vec![b'X'; 128];
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        bogus.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(&bogus);
                }
                let _ = stream.flush();
            }
        });

        let api_url = format!("http://127.0.0.1:{port}/releases/latest");
        // 1) 首次检查 -> UpdateAvailable + ETag
        let (info, etag) = match check_release(&api_url, None, "1.2.0").unwrap() {
            CheckOutcome::UpdateAvailable { info, etag } => (info, etag),
            other => panic!("expected UpdateAvailable, got {other:?}"),
        };
        assert_eq!(info.version, "1.3.0");
        assert_eq!(etag.as_deref(), Some("\"v130-etag\""));

        // 2) 带 ETag 再次检查 -> 304 NotModified
        assert_eq!(
            check_release(&api_url, etag.as_deref(), "1.2.0").unwrap(),
            CheckOutcome::NotModified
        );

        // 3) 429 限流区分
        assert_eq!(
            check_release(&format!("http://127.0.0.1:{port}/rate-limit"), None, "1.2.0"),
            Err(UpdateError::RateLimited)
        );

        // 4) 流式下载 + SHA-256 + PE64 校验通过
        let dir = temp_dir("download_ok");
        let cancel = AtomicBool::new(false);
        let mut progress_hits = 0usize;
        let mut last_bytes = 0u64;
        let staged = download_and_verify(&info, &dir, &cancel, |done, total| {
            progress_hits += 1;
            last_bytes = done;
            assert_eq!(total, payload_len as u64);
        })
        .unwrap();
        assert!(progress_hits >= 2);
        assert_eq!(last_bytes, payload_len as u64);
        assert_eq!(fs::read(&staged).unwrap(), payload);

        // 5) SHA-256 不匹配必须拒绝并立刻清理 .new 文件
        let mut bad_info = info.clone();
        bad_info.sha256 = Some("0".repeat(64));
        let err = download_and_verify(&bad_info, &dir, &cancel, |_, _| {}).unwrap_err();
        assert!(matches!(err, UpdateError::HashMismatch { .. }));
        assert!(!dir.join("FocusWindow.exe.new").exists());

        // 6) 文件大小不匹配必须拒绝并清理 .new
        let mut bad_size = info.clone();
        bad_size.asset_size = payload_len as u64 + 10;
        let err = download_and_verify(&bad_size, &dir, &cancel, |_, _| {}).unwrap_err();
        assert!(matches!(err, UpdateError::SizeMismatch { .. }));
        assert!(!dir.join("FocusWindow.exe.new").exists());

        // 7) 下载过程中通过 AtomicBool 取消必须清理 .new
        let cancel_mid = AtomicBool::new(false);
        let err = download_and_verify(&info, &dir, &cancel_mid, |done, _| {
            if done > 0 {
                cancel_mid.store(true, Ordering::Relaxed);
            }
        })
        .unwrap_err();
        assert_eq!(err, UpdateError::Cancelled);
        assert!(!dir.join("FocusWindow.exe.new").exists());

        // 8) 非 PE64 响应即使大小/哈希匹配也必须被拒绝并清理 .new
        let bogus_hash = sha256_bytes(&vec![b'X'; 128]).unwrap();
        let bad_pe = ReleaseInfo {
            download_url: format!("http://127.0.0.1:{port}/download/not-pe.exe"),
            asset_size: 128,
            sha256: Some(bogus_hash),
            ..info.clone()
        };
        let err = download_and_verify(&bad_pe, &dir, &cancel, |_, _| {}).unwrap_err();
        assert!(matches!(err, UpdateError::InvalidPe64(_)));
        assert!(!dir.join("FocusWindow.exe.new").exists());

        let _ = server.join();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn redirect_location_and_expanded_assets_html_parsing() {
        assert_eq!(
            parse_tag_from_location("https://github.com/Chow-Alston/FocusWindow/releases/tag/v1.2.0"),
            Some("v1.2.0".into())
        );
        assert_eq!(
            parse_tag_from_location("/Chow-Alston/FocusWindow/releases/tag/v1.3.0/?ref=latest#top"),
            Some("v1.3.0".into())
        );
        assert_eq!(
            parse_tag_from_location("https://github.com/Chow-Alston/FocusWindow/releases"),
            None
        );

        let mac_hash = "1".repeat(64);
        let win_hash = "a".repeat(64);

        // 多资产：macOS 在前、FocusWindow.exe 在后（含绝对 URL），精准取 FocusWindow.exe 摘要
        let html = format!(
            r#"<ul>
                <li class="Box-row">
                    <a href="/Chow-Alston/FocusWindow/releases/download/v1.3.0/FocusWindow-macOS.zip">mac</a>
                    <clipboard-copy value="sha256:{mac_hash}" aria-label="Copy to clipboard digest for FocusWindow-macOS.zip"></clipboard-copy>
                </li>
                <li class="Box-row">
                    <a href="https://github.com/Chow-Alston/FocusWindow/releases/download/v1.3.0/FocusWindow.exe">win</a>
                    <clipboard-copy value="sha256:{win_hash}" aria-label="Copy to clipboard digest for FocusWindow.exe"></clipboard-copy>
                </li>
            </ul>"#
        );
        let (url, sha) = parse_expanded_assets_html(&html, "v1.3.0", "https://github.com").unwrap();
        assert_eq!(
            url,
            "https://github.com/Chow-Alston/FocusWindow/releases/download/v1.3.0/FocusWindow.exe"
        );
        assert_eq!(sha.as_deref(), Some(win_hash.as_str()));

        // FocusWindow.exe 无 sha256 但紧随其后的 macOS 资产有 sha256：绝不串用
        let html_no_win_hash = format!(
            r#"<ul>
                <li class="Box-row">
                    <a href="/Chow-Alston/FocusWindow/releases/download/v1.3.0/FocusWindow.exe">win</a>
                </li>
                <li class="Box-row">
                    <a href="/Chow-Alston/FocusWindow/releases/download/v1.3.0/FocusWindow-macOS.zip">mac</a>
                    <clipboard-copy value="sha256:{mac_hash}"></clipboard-copy>
                </li>
            </ul>"#
        );
        let (url, sha) =
            parse_expanded_assets_html(&html_no_win_hash, "v1.3.0", "https://github.com").unwrap();
        assert_eq!(
            url,
            "https://github.com/Chow-Alston/FocusWindow/releases/download/v1.3.0/FocusWindow.exe"
        );
        assert_eq!(sha, None);

        // 仅含 .sha256 后缀文件时不得误判为 FocusWindow.exe
        let html_only_sig = r#"<ul><li><a href="/Chow-Alston/FocusWindow/releases/download/v1.3.0/FocusWindow.exe.sha256">sig</a></li></ul>"#;
        assert_eq!(
            parse_expanded_assets_html(html_only_sig, "v1.3.0", "https://github.com"),
            Err(UpdateError::NoWindowsAsset)
        );
    }

    #[test]
    fn winhttp_redirect_check_skips_api_when_up_to_date_and_falls_back_on_403() {
        use std::sync::atomic::AtomicUsize;

        let payload = minimal_pe64(&vec![0x3Cu8; 16 * 1024]);
        let win_hash = sha256_bytes(&payload).unwrap();
        let mac_hash = "f".repeat(64);
        assert_ne!(win_hash, mac_hash);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let expected_ua = format!("FocusWindow/{CURRENT_VERSION}");

        let api_hits = Arc::new(AtomicUsize::new(0));
        let expanded_hits = Arc::new(AtomicUsize::new(0));

        let server_api_hits = api_hits.clone();
        let server_expanded_hits = expanded_hits.clone();
        let server_payload = payload.clone();
        let server_win_hash = win_hash.clone();
        let server_mac_hash = mac_hash.clone();
        let server_ua = expected_ua.clone();

        // 预期请求总数：
        // 1) latest-up-to-date (302 v1.2.0) -> 1 次
        // 2) latest-prerelease (302 v1.3.0-rc.1) -> 1 次
        // 3) latest-v130 (302 v1.3.0) + api 403 + expanded_assets v1.3.0 + download -> 4 次
        // 4) latest-v140 (302 v1.4.0) + api 403 + expanded_assets v1.4.0 (无 sha256) + download -> 4 次
        let server = std::thread::spawn(move || {
            for _ in 0..10 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).is_err() {
                    continue;
                }
                let path = req_line.split_whitespace().nth(1).unwrap_or("").to_owned();
                let mut ua = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = trimmed.split_once(':') {
                        if k.eq_ignore_ascii_case("User-Agent") {
                            ua = Some(v.trim().to_owned());
                        }
                    }
                }
                assert_eq!(ua.as_deref(), Some(server_ua.as_str()));

                let resp_bytes: Vec<u8> = match path.as_str() {
                    "/latest-same" => format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/Chow-Alston/FocusWindow/releases/tag/v1.2.0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .into_bytes(),
                    "/latest-pre" => format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/Chow-Alston/FocusWindow/releases/tag/v1.3.0-rc.1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .into_bytes(),
                    "/latest-v130" => format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/Chow-Alston/FocusWindow/releases/tag/v1.3.0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .into_bytes(),
                    "/latest-v140" => format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/Chow-Alston/FocusWindow/releases/tag/v1.4.0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .into_bytes(),
                    "/releases/tags/v1.3.0" | "/releases/tags/v1.4.0" => {
                        server_api_hits.fetch_add(1, Ordering::SeqCst);
                        "HTTP/1.1 403 Forbidden\r\nX-RateLimit-Remaining: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .as_bytes()
                            .to_vec()
                    }
                    "/releases/expanded_assets/v1.3.0" => {
                        server_expanded_hits.fetch_add(1, Ordering::SeqCst);
                        let html = format!(
                            r#"<ul>
                                <li class="Box-row">
                                    <a href="/Chow-Alston/FocusWindow/releases/download/v1.3.0/FocusWindow-macOS.zip">FocusWindow-macOS.zip</a>
                                    <clipboard-copy value="sha256:{server_mac_hash}" aria-label="Copy to clipboard digest for FocusWindow-macOS.zip"></clipboard-copy>
                                </li>
                                <li class="Box-row">
                                    <a href="/Chow-Alston/FocusWindow/releases/download/v1.3.0/FocusWindow.exe">FocusWindow.exe</a>
                                    <clipboard-copy value="sha256:{server_win_hash}" aria-label="Copy to clipboard digest for FocusWindow.exe"></clipboard-copy>
                                </li>
                            </ul>"#
                        );
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            html.len(),
                            html
                        )
                        .into_bytes()
                    }
                    "/releases/expanded_assets/v1.4.0" => {
                        server_expanded_hits.fetch_add(1, Ordering::SeqCst);
                        let html = format!(
                            r#"<ul>
                                <li class="Box-row">
                                    <a href="/Chow-Alston/FocusWindow/releases/download/v1.4.0/FocusWindow.exe">FocusWindow.exe</a>
                                </li>
                                <li class="Box-row">
                                    <a href="/Chow-Alston/FocusWindow/releases/download/v1.4.0/FocusWindow-macOS.zip">FocusWindow-macOS.zip</a>
                                    <clipboard-copy value="sha256:{server_mac_hash}"></clipboard-copy>
                                </li>
                            </ul>"#
                        );
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            html.len(),
                            html
                        )
                        .into_bytes()
                    }
                    "/Chow-Alston/FocusWindow/releases/download/v1.3.0/FocusWindow.exe"
                    | "/Chow-Alston/FocusWindow/releases/download/v1.4.0/FocusWindow.exe" => {
                        let mut out = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            server_payload.len()
                        )
                        .into_bytes();
                        out.extend_from_slice(&server_payload);
                        out
                    }
                    other => panic!("unexpected mock path: {other}"),
                };
                let _ = stream.write_all(&resp_bytes);
                let _ = stream.flush();
            }
        });

        let origin = format!("http://127.0.0.1:{port}");
        let api_base = format!("{origin}/releases/tags");
        let expanded_base = format!("{origin}/releases/expanded_assets");

        // 1) 同版本 302 -> UpToDate 且未请求 API / expanded_assets
        let out = check_release_via_redirect(
            &format!("{origin}/latest-same"),
            &api_base,
            &expanded_base,
            &origin,
            "1.2.0",
        )
        .unwrap();
        assert_eq!(
            out,
            CheckOutcome::UpToDate {
                latest_tag: "v1.2.0".into(),
                etag: None,
            }
        );
        assert_eq!(api_hits.load(Ordering::SeqCst), 0);
        assert_eq!(expanded_hits.load(Ordering::SeqCst), 0);

        // 2) prerelease 302 -> UpToDate 且未请求 API
        let out = check_release_via_redirect(
            &format!("{origin}/latest-pre"),
            &api_base,
            &expanded_base,
            &origin,
            "1.2.0",
        )
        .unwrap();
        assert_eq!(
            out,
            CheckOutcome::UpToDate {
                latest_tag: "v1.3.0-rc.1".into(),
                etag: None,
            }
        );
        assert_eq!(api_hits.load(Ordering::SeqCst), 0);
        assert_eq!(expanded_hits.load(Ordering::SeqCst), 0);

        // 3) 新版本 v1.3.0 + API 403 -> 自动降级 expanded_assets，精准提取 FocusWindow.exe 的 URL 与 sha256
        let info_v130 = match check_release_via_redirect(
            &format!("{origin}/latest-v130"),
            &api_base,
            &expanded_base,
            &origin,
            "1.2.0",
        )
        .unwrap()
        {
            CheckOutcome::UpdateAvailable { info, .. } => info,
            other => panic!("expected UpdateAvailable, got {other:?}"),
        };
        assert_eq!(api_hits.load(Ordering::SeqCst), 1);
        assert_eq!(expanded_hits.load(Ordering::SeqCst), 1);
        assert_eq!(info_v130.tag, "v1.3.0");
        assert_eq!(info_v130.version, "1.3.0");
        assert_eq!(
            info_v130.html_url,
            format!("{origin}/Chow-Alston/FocusWindow/releases/tag/v1.3.0")
        );
        assert_eq!(
            info_v130.download_url,
            format!("{origin}/Chow-Alston/FocusWindow/releases/download/v1.3.0/FocusWindow.exe")
        );
        assert_eq!(info_v130.asset_size, 0);
        assert_eq!(info_v130.sha256.as_deref(), Some(win_hash.as_str()));

        let dir = temp_dir("redirect_fallback");
        let cancel = AtomicBool::new(false);
        let staged = download_and_verify(&info_v130, &dir, &cancel, |_, _| {}).unwrap();
        assert_eq!(fs::read(&staged).unwrap(), payload);

        // 4) expanded_assets 不含 FocusWindow.exe sha256 但含下载链接 -> 仍可用（sha256: None, size: 0），且不串用另一资产 sha256
        let info_v140 = match check_release_via_redirect(
            &format!("{origin}/latest-v140"),
            &api_base,
            &expanded_base,
            &origin,
            "1.2.0",
        )
        .unwrap()
        {
            CheckOutcome::UpdateAvailable { info, .. } => info,
            other => panic!("expected UpdateAvailable, got {other:?}"),
        };
        assert_eq!(api_hits.load(Ordering::SeqCst), 2);
        assert_eq!(expanded_hits.load(Ordering::SeqCst), 2);
        assert_eq!(info_v140.tag, "v1.4.0");
        assert_eq!(info_v140.asset_size, 0);
        assert_eq!(info_v140.sha256, None);
        assert_eq!(
            info_v140.download_url,
            format!("{origin}/Chow-Alston/FocusWindow/releases/download/v1.4.0/FocusWindow.exe")
        );

        let staged_v140 = download_and_verify(&info_v140, &dir, &cancel, |_, _| {}).unwrap();
        assert_eq!(fs::read(&staged_v140).unwrap(), payload);

        let _ = server.join();
        let _ = fs::remove_dir_all(&dir);
    }
}
