use crate::database::repositories::TaskRepository;
use crate::export::sha256_bytes;
use crate::tasks::AppError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[cfg(any(test, not(target_os = "windows")))]
use std::io::Read;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
#[cfg(any(test, not(target_os = "windows")))]
use std::sync::Mutex;
use std::time::Duration;
use uuid::Uuid;

pub const SCOPE_OPENID: &str = "openid";
pub const SCOPE_EMAIL: &str = "email";
pub const SCOPE_CALENDAR_LIST_RO: &str =
    "https://www.googleapis.com/auth/calendar.calendarlist.readonly";
pub const SCOPE_EVENTS_OWNED_RO: &str =
    "https://www.googleapis.com/auth/calendar.events.owned.readonly";
pub const SCOPE_EVENTS_OWNED_RW: &str = "https://www.googleapis.com/auth/calendar.events.owned";
pub const SCOPE_CALENDAR_APP_CREATED: &str = "https://www.googleapis.com/auth/calendar.app.created";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthClientConfig {
    pub client_id: String,
    #[serde(default)]
    pub client_secret: Option<String>,
}

impl OAuthClientConfig {
    pub fn validate(mut self) -> Result<Self, AppError> {
        self.client_id = self.client_id.trim().to_owned();
        self.client_secret = self
            .client_secret
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if self.client_id.is_empty() || self.client_id.chars().count() > 256 {
            return Err(AppError::new(
                "validation",
                "请填写有效的 Google Desktop OAuth Client ID",
            ));
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoogleAccount {
    pub account_id: String,
    pub google_sub: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub credential_ref: String,
    pub granted_scopes: Vec<String>,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at_ms: i64,
    pub scope: String,
}

#[derive(Debug, Clone)]
pub struct OAuthEndpoints {
    pub auth_url: String,
    pub token_url: String,
    pub userinfo_url: String,
}

impl Default for OAuthEndpoints {
    fn default() -> Self {
        Self {
            auth_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token_url: "https://oauth2.googleapis.com/token".into(),
            userinfo_url: "https://openidconnect.googleapis.com/v1/userinfo".into(),
        }
    }
}

pub trait CredentialStore: Send + Sync {
    fn save(&self, key: &str, secret: &str) -> Result<(), AppError>;
    fn load(&self, key: &str) -> Result<Option<String>, AppError>;
    fn delete(&self, key: &str) -> Result<(), AppError>;
}

#[cfg(any(test, not(target_os = "windows")))]
#[derive(Default)]
pub struct InMemoryCredentialStore {
    inner: Mutex<BTreeMap<String, String>>,
}

#[cfg(any(test, not(target_os = "windows")))]
impl CredentialStore for InMemoryCredentialStore {
    fn save(&self, key: &str, secret: &str) -> Result<(), AppError> {
        self.inner
            .lock()
            .map_err(|_| AppError::new("credential_store", "凭据存储锁定失败"))?
            .insert(key.to_owned(), secret.to_owned());
        Ok(())
    }

    fn load(&self, key: &str) -> Result<Option<String>, AppError> {
        Ok(self
            .inner
            .lock()
            .map_err(|_| AppError::new("credential_store", "凭据存储锁定失败"))?
            .get(key)
            .cloned())
    }

    fn delete(&self, key: &str) -> Result<(), AppError> {
        self.inner
            .lock()
            .map_err(|_| AppError::new("credential_store", "凭据存储锁定失败"))?
            .remove(key);
        Ok(())
    }
}

#[cfg(target_os = "windows")]
pub struct WindowsCredentialStore;

#[cfg(target_os = "windows")]
mod win_cred {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    const CRED_TYPE_GENERIC: u32 = 1;
    const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;
    const ERROR_NOT_FOUND: i32 = 1168;

    #[repr(C)]
    struct CredentialW {
        flags: u32,
        cred_type: u32,
        target_name: *mut u16,
        comment: *mut u16,
        last_written: u64,
        credential_blob_size: u32,
        credential_blob: *mut u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut u8,
        target_alias: *mut u16,
        user_name: *mut u16,
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn CredWriteW(credential: *const CredentialW, flags: u32) -> i32;
        fn CredReadW(
            target_name: *const u16,
            cred_type: u32,
            flags: u32,
            credential: *mut *mut CredentialW,
        ) -> i32;
        fn CredDeleteW(target_name: *const u16, cred_type: u32, flags: u32) -> i32;
        fn CredFree(buffer: *mut std::ffi::c_void);
    }

    fn wide_target(key: &str) -> Vec<u16> {
        let full = format!("FocusCalendar:{key}");
        OsStr::new(&full)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    impl CredentialStore for WindowsCredentialStore {
        fn save(&self, key: &str, secret: &str) -> Result<(), AppError> {
            let mut target = wide_target(key);
            let mut user: Vec<u16> = OsStr::new("FocusCalendar")
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let mut blob = secret.as_bytes().to_vec();
            let cred = CredentialW {
                flags: 0,
                cred_type: CRED_TYPE_GENERIC,
                target_name: target.as_mut_ptr(),
                comment: ptr::null_mut(),
                last_written: 0,
                credential_blob_size: u32::try_from(blob.len())
                    .map_err(|_| AppError::new("credential_store", "凭据数据过大"))?,
                credential_blob: blob.as_mut_ptr(),
                persist: CRED_PERSIST_LOCAL_MACHINE,
                attribute_count: 0,
                attributes: ptr::null_mut(),
                target_alias: ptr::null_mut(),
                user_name: user.as_mut_ptr(),
            };
            let ok = unsafe { CredWriteW(&cred, 0) };
            if ok == 0 {
                return Err(AppError::new(
                    "credential_store",
                    format!("写入系统凭据失败：{}", std::io::Error::last_os_error()),
                ));
            }
            Ok(())
        }

        fn load(&self, key: &str) -> Result<Option<String>, AppError> {
            let target = wide_target(key);
            let mut ptr_cred: *mut CredentialW = ptr::null_mut();
            let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr_cred) };
            if ok == 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(ERROR_NOT_FOUND) {
                    return Ok(None);
                }
                return Err(AppError::new(
                    "credential_store",
                    format!("读取系统凭据失败：{err}"),
                ));
            }
            let result = unsafe {
                let cred = &*ptr_cred;
                let slice = std::slice::from_raw_parts(
                    cred.credential_blob,
                    cred.credential_blob_size as usize,
                );
                let text = String::from_utf8(slice.to_vec())
                    .map_err(|e| AppError::new("credential_store", e.to_string()));
                CredFree(ptr_cred.cast());
                text
            }?;
            Ok(Some(result))
        }

        fn delete(&self, key: &str) -> Result<(), AppError> {
            let target = wide_target(key);
            let ok = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
            if ok == 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() != Some(ERROR_NOT_FOUND) {
                    return Err(AppError::new(
                        "credential_store",
                        format!("删除系统凭据失败：{err}"),
                    ));
                }
            }
            Ok(())
        }
    }
}

pub fn default_credential_store() -> Box<dyn CredentialStore> {
    #[cfg(target_os = "windows")]
    {
        Box::new(WindowsCredentialStore)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Box::new(InMemoryCredentialStore::default())
    }
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

pub trait HttpTransport: Send + Sync {
    fn post_form(&self, url: &str, params: &[(&str, &str)]) -> Result<HttpResponse, AppError>;
    fn get_bearer(&self, url: &str, bearer_token: &str) -> Result<HttpResponse, AppError>;
    fn post_json_bearer(
        &self,
        url: &str,
        bearer_token: &str,
        json_body: &str,
    ) -> Result<HttpResponse, AppError>;
    fn patch_json_bearer(
        &self,
        url: &str,
        bearer_token: &str,
        if_match: Option<&str>,
        json_body: &str,
    ) -> Result<HttpResponse, AppError>;
    fn delete_bearer(
        &self,
        url: &str,
        bearer_token: &str,
        if_match: Option<&str>,
    ) -> Result<HttpResponse, AppError>;
}

#[cfg(any(test, not(target_os = "windows")))]
pub struct PlainHttpTransport;

#[cfg(any(test, not(target_os = "windows")))]
impl HttpTransport for PlainHttpTransport {
    fn post_form(&self, url: &str, params: &[(&str, &str)]) -> Result<HttpResponse, AppError> {
        let body = encode_form(params);
        let headers = [
            ("Content-Type", "application/x-www-form-urlencoded"),
            ("Accept", "application/json"),
        ];
        plain_http_request("POST", url, &headers, Some(&body))
    }

    fn get_bearer(&self, url: &str, bearer_token: &str) -> Result<HttpResponse, AppError> {
        let auth = format!("Bearer {bearer_token}");
        let headers = [
            ("Authorization", auth.as_str()),
            ("Accept", "application/json"),
        ];
        plain_http_request("GET", url, &headers, None)
    }

    fn post_json_bearer(
        &self,
        url: &str,
        bearer_token: &str,
        json_body: &str,
    ) -> Result<HttpResponse, AppError> {
        let auth = format!("Bearer {bearer_token}");
        let headers = [
            ("Authorization", auth.as_str()),
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
        ];
        plain_http_request("POST", url, &headers, Some(json_body))
    }

    fn patch_json_bearer(
        &self,
        url: &str,
        bearer_token: &str,
        if_match: Option<&str>,
        json_body: &str,
    ) -> Result<HttpResponse, AppError> {
        let auth = format!("Bearer {bearer_token}");
        let mut headers = vec![
            ("Authorization", auth.as_str()),
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
        ];
        if let Some(etag) = if_match {
            headers.push(("If-Match", etag));
        }
        plain_http_request("PATCH", url, &headers, Some(json_body))
    }

    fn delete_bearer(
        &self,
        url: &str,
        bearer_token: &str,
        if_match: Option<&str>,
    ) -> Result<HttpResponse, AppError> {
        let auth = format!("Bearer {bearer_token}");
        let mut headers = vec![
            ("Authorization", auth.as_str()),
            ("Accept", "application/json"),
        ];
        if let Some(etag) = if_match {
            headers.push(("If-Match", etag));
        }
        plain_http_request("DELETE", url, &headers, None)
    }
}

#[cfg(any(test, not(target_os = "windows")))]
fn plain_http_request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Result<HttpResponse, AppError> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| AppError::new("network", "纯 HTTP 传输仅支持 http:// 测试端点"))?;
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let mut stream = TcpStream::connect(host_port)
        .map_err(|e| AppError::new("network", format!("连接失败：{e}")))?;
    stream.set_read_timeout(Some(Duration::from_secs(15))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(15))).ok();
    let payload = body.unwrap_or("");
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if body.is_some() {
        req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    req.push_str("\r\n");
    req.push_str(payload);
    stream
        .write_all(req.as_bytes())
        .map_err(|e| AppError::new("network", format!("发送请求失败：{e}")))?;
    let mut raw = String::new();
    stream
        .read_to_string(&mut raw)
        .map_err(|e| AppError::new("network", format!("读取响应失败：{e}")))?;
    let (head, resp_body) = raw
        .split_once("\r\n\r\n")
        .ok_or_else(|| AppError::new("network", "HTTP 响应格式无效"))?;
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| AppError::new("network", "HTTP 状态码无效"))?;
    Ok(HttpResponse {
        status,
        body: resp_body.to_owned(),
    })
}

#[cfg(target_os = "windows")]
pub struct WinHttpTransport;

#[cfg(target_os = "windows")]
mod win_http {
    use super::*;
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
    const WINHTTP_ADDREQ_FLAG_ADD: u32 = 0x2000_0000;

    #[link(name = "winhttp")]
    unsafe extern "system" {
        fn WinHttpOpen(
            agent: *const u16,
            access_type: u32,
            proxy: *const u16,
            bypass: *const u16,
            flags: u32,
        ) -> *mut c_void;
        fn WinHttpConnect(
            session: *mut c_void,
            server: *const u16,
            port: u16,
            reserved: u32,
        ) -> *mut c_void;
        fn WinHttpOpenRequest(
            connect: *mut c_void,
            verb: *const u16,
            object_name: *const u16,
            version: *const u16,
            referrer: *const u16,
            accept_types: *const *const u16,
            flags: u32,
        ) -> *mut c_void;
        fn WinHttpAddRequestHeaders(
            request: *mut c_void,
            headers: *const u16,
            headers_len: u32,
            modifiers: u32,
        ) -> i32;
        fn WinHttpSendRequest(
            request: *mut c_void,
            headers: *const u16,
            headers_len: u32,
            optional: *const c_void,
            optional_len: u32,
            total_len: u32,
            context: usize,
        ) -> i32;
        fn WinHttpReceiveResponse(request: *mut c_void, reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(
            request: *mut c_void,
            info_level: u32,
            name: *const u16,
            buffer: *mut c_void,
            buffer_len: *mut u32,
            index: *mut u32,
        ) -> i32;
        fn WinHttpQueryDataAvailable(request: *mut c_void, available: *mut u32) -> i32;
        fn WinHttpReadData(
            request: *mut c_void,
            buffer: *mut c_void,
            to_read: u32,
            read: *mut u32,
        ) -> i32;
        fn WinHttpCloseHandle(handle: *mut c_void) -> i32;
    }

    struct HandleGuard(*mut c_void);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn to_wide(text: &str) -> Vec<u16> {
        OsStr::new(text)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn parse_url(url: &str) -> Result<(bool, String, u16, String), AppError> {
        let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = url.strip_prefix("http://") {
            (false, r)
        } else {
            return Err(AppError::new("validation", "仅支持 http/https URL"));
        };
        let (authority, path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, "/"),
        };
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) => (
                h.to_owned(),
                p.parse::<u16>()
                    .map_err(|_| AppError::new("validation", "URL 端口无效"))?,
            ),
            None => (authority.to_owned(), if secure { 443 } else { 80 }),
        };
        Ok((secure, host, port, path.to_owned()))
    }

    pub(crate) fn send_bytes(
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<(u16, Vec<u8>), AppError> {
        let (secure, host, port, path) = parse_url(url)?;
        let agent = to_wide(concat!("FocusCalendar/", env!("CARGO_PKG_VERSION")));
        let session = HandleGuard(unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                ptr::null(),
                ptr::null(),
                0,
            )
        });
        if session.0.is_null() {
            return Err(AppError::new("network", "初始化 WinHTTP 失败"));
        }
        let host_w = to_wide(&host);
        let conn = HandleGuard(unsafe { WinHttpConnect(session.0, host_w.as_ptr(), port, 0) });
        if conn.0.is_null() {
            return Err(AppError::new("network", "建立网络连接失败"));
        }
        let verb_w = to_wide(method);
        let path_w = to_wide(&path);
        let req = HandleGuard(unsafe {
            WinHttpOpenRequest(
                conn.0,
                verb_w.as_ptr(),
                path_w.as_ptr(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                if secure { WINHTTP_FLAG_SECURE } else { 0 },
            )
        });
        if req.0.is_null() {
            return Err(AppError::new("network", "创建 HTTP 请求失败"));
        }
        for (k, v) in headers {
            let line = to_wide(&format!("{k}: {v}\r\n"));
            unsafe {
                WinHttpAddRequestHeaders(
                    req.0,
                    line.as_ptr(),
                    (line.len() - 1) as u32,
                    WINHTTP_ADDREQ_FLAG_ADD,
                );
            }
        }
        let bytes = body.map(str::as_bytes).unwrap_or(&[]);
        let sent = unsafe {
            WinHttpSendRequest(
                req.0,
                ptr::null(),
                0,
                if bytes.is_empty() {
                    ptr::null()
                } else {
                    bytes.as_ptr().cast()
                },
                bytes.len() as u32,
                bytes.len() as u32,
                0,
            )
        };
        if sent == 0 || unsafe { WinHttpReceiveResponse(req.0, ptr::null_mut()) } == 0 {
            return Err(AppError::new(
                "network",
                format!("网络请求失败：{}", std::io::Error::last_os_error()),
            ));
        }
        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let mut idx: u32 = 0;
        unsafe {
            WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                ptr::null(),
                (&mut status as *mut u32).cast(),
                &mut status_len,
                &mut idx,
            );
        }
        let mut response_bytes = Vec::new();
        loop {
            let mut avail: u32 = 0;
            if unsafe { WinHttpQueryDataAvailable(req.0, &mut avail) } == 0 || avail == 0 {
                break;
            }
            let mut chunk = vec![0u8; avail as usize];
            let mut read: u32 = 0;
            if unsafe { WinHttpReadData(req.0, chunk.as_mut_ptr().cast(), avail, &mut read) } == 0
                || read == 0
            {
                break;
            }
            chunk.truncate(read as usize);
            response_bytes.extend_from_slice(&chunk);
        }
        Ok((status as u16, response_bytes))
    }

    fn send(
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<HttpResponse, AppError> {
        let (status, response_bytes) = send_bytes(method, url, headers, body)?;
        let body = String::from_utf8(response_bytes)
            .map_err(|e| AppError::new("network", format!("响应编码无效：{e}")))?;
        Ok(HttpResponse { status, body })
    }

    impl HttpTransport for WinHttpTransport {
        fn post_form(&self, url: &str, params: &[(&str, &str)]) -> Result<HttpResponse, AppError> {
            let body = encode_form(params);
            let headers = [
                ("Content-Type", "application/x-www-form-urlencoded"),
                ("Accept", "application/json"),
            ];
            send("POST", url, &headers, Some(&body))
        }

        fn get_bearer(&self, url: &str, bearer_token: &str) -> Result<HttpResponse, AppError> {
            let auth = format!("Bearer {bearer_token}");
            let headers = [
                ("Authorization", auth.as_str()),
                ("Accept", "application/json"),
            ];
            send("GET", url, &headers, None)
        }

        fn post_json_bearer(
            &self,
            url: &str,
            bearer_token: &str,
            json_body: &str,
        ) -> Result<HttpResponse, AppError> {
            let auth = format!("Bearer {bearer_token}");
            let headers = [
                ("Authorization", auth.as_str()),
                ("Content-Type", "application/json"),
                ("Accept", "application/json"),
            ];
            send("POST", url, &headers, Some(json_body))
        }

        fn patch_json_bearer(
            &self,
            url: &str,
            bearer_token: &str,
            if_match: Option<&str>,
            json_body: &str,
        ) -> Result<HttpResponse, AppError> {
            let auth = format!("Bearer {bearer_token}");
            let mut headers = vec![
                ("Authorization", auth.as_str()),
                ("Content-Type", "application/json"),
                ("Accept", "application/json"),
            ];
            if let Some(etag) = if_match {
                headers.push(("If-Match", etag));
            }
            send("PATCH", url, &headers, Some(json_body))
        }

        fn delete_bearer(
            &self,
            url: &str,
            bearer_token: &str,
            if_match: Option<&str>,
        ) -> Result<HttpResponse, AppError> {
            let auth = format!("Bearer {bearer_token}");
            let mut headers = vec![
                ("Authorization", auth.as_str()),
                ("Accept", "application/json"),
            ];
            if let Some(etag) = if_match {
                headers.push(("If-Match", etag));
            }
            send("DELETE", url, &headers, None)
        }
    }
}

#[cfg(target_os = "windows")]
pub fn winhttp_get_bytes(url: &str, headers: &[(&str, &str)]) -> Result<(u16, Vec<u8>), AppError> {
    win_http::send_bytes("GET", url, headers, None)
}

pub fn default_http_transport() -> Box<dyn HttpTransport> {
    #[cfg(target_os = "windows")]
    {
        Box::new(WinHttpTransport)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Box::new(PlainHttpTransport)
    }
}

pub fn base64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < input.len() {
            out.push(TABLE[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] as char);
        }
        if i + 2 < input.len() {
            out.push(TABLE[(b2 & 0x3F) as usize] as char);
        }
        i += 3;
    }
    out
}

pub fn generate_pkce_verifier() -> String {
    let mut bytes = [0u8; 32];
    bytes[..16].copy_from_slice(Uuid::new_v4().as_bytes());
    bytes[16..].copy_from_slice(Uuid::new_v4().as_bytes());
    base64url_encode(&bytes)
}

pub fn pkce_s256_challenge(verifier: &str) -> String {
    base64url_encode(&sha256_bytes(verifier.as_bytes()))
}

pub fn generate_state() -> String {
    base64url_encode(Uuid::new_v4().as_bytes())
}

pub(crate) fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn encode_form(params: &[(&str, &str)]) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

pub fn requested_scopes(write_access: bool, records_sync: bool) -> String {
    let mut parts = vec![SCOPE_OPENID, SCOPE_EMAIL, SCOPE_CALENDAR_LIST_RO];
    if write_access {
        parts.push(SCOPE_EVENTS_OWNED_RW);
    } else {
        parts.push(SCOPE_EVENTS_OWNED_RO);
    }
    if records_sync {
        parts.push(SCOPE_CALENDAR_APP_CREATED);
    }
    parts.join(" ")
}

pub fn build_authorization_url(
    config: &OAuthClientConfig,
    endpoints: &OAuthEndpoints,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
    write_access: bool,
    records_sync: bool,
) -> String {
    let scope = requested_scopes(write_access, records_sync);
    let query = encode_form(&[
        ("client_id", &config.client_id),
        ("redirect_uri", redirect_uri),
        ("response_type", "code"),
        ("scope", &scope),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("state", state),
        ("code_challenge", code_challenge),
        ("code_challenge_method", "S256"),
    ]);
    format!("{}?{query}", endpoints.auth_url)
}

pub fn start_loopback_listener() -> Result<(TcpListener, String), AppError> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| AppError::new("oauth_loopback", format!("无法绑定本地回调端口：{e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| AppError::new("oauth_loopback", e.to_string()))?
        .port();
    Ok((listener, format!("http://127.0.0.1:{port}/callback")))
}

pub fn wait_for_loopback_callback(
    listener: TcpListener,
    expected_state: &str,
    timeout: Duration,
) -> Result<String, AppError> {
    listener
        .set_nonblocking(true)
        .map_err(|e| AppError::new("oauth_loopback", e.to_string()))?;
    let deadline = std::time::Instant::now() + timeout;
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if std::time::Instant::now() >= deadline {
                    return Err(AppError::new("oauth_timeout", "等待浏览器授权超时，请重试"));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(AppError::new("oauth_loopback", e.to_string())),
        }
    };
    stream.set_nonblocking(false).ok();
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let mut reader = BufReader::new(&stream);
    let mut request_line = String::new();
    reader
        .read_line(&mut request_line)
        .map_err(|e| AppError::new("oauth_loopback", e.to_string()))?;
    let path = request_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| AppError::new("oauth_loopback", "回调请求无效"))?;
    let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
    let mut params = BTreeMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        if let Some((k, v)) = pair.split_once('=') {
            params.insert(percent_decode(k), percent_decode(v));
        }
    }
    let write_html = |stream: &mut TcpStream, title: &str, body: &str| {
        let html = format!(
            "<!doctype html><meta charset=\"utf-8\"><title>{title}</title><body style=\"font-family:sans-serif;padding:32px\"><h2>{title}</h2><p>{body}</p></body>"
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
            html.len()
        );
        let _ = stream.write_all(resp.as_bytes());
        let _ = stream.flush();
    };
    if let Some(err) = params.get("error") {
        write_html(
            &mut stream,
            "授权已取消",
            "你可以关闭此页面并返回 Focus Calendar。",
        );
        return Err(AppError::new(
            "oauth_cancelled",
            format!("Google 授权未完成：{err}"),
        ));
    }
    if params.get("state").map(String::as_str) != Some(expected_state) {
        write_html(
            &mut stream,
            "授权校验失败",
            "状态参数不匹配，请回到应用重新发起授权。",
        );
        return Err(AppError::new(
            "oauth_state_mismatch",
            "OAuth state 校验失败",
        ));
    }
    let code = params
        .remove("code")
        .filter(|c| !c.is_empty())
        .ok_or_else(|| AppError::new("oauth_loopback", "回调缺少授权码"))?;
    write_html(
        &mut stream,
        "授权成功",
        "Focus Calendar 已收到授权结果，你可以关闭此标签页并返回应用。",
    );
    Ok(code)
}

pub fn open_system_browser(url: &str) -> Result<(), AppError> {
    if !url.starts_with("https://") && !url.starts_with("http://127.0.0.1") {
        return Err(AppError::new("validation", "不允许打开不受信任的授权地址"));
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn()
            .map_err(|e| AppError::new("browser", format!("无法打开系统浏览器：{e}")))?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .spawn()
            .map_err(|e| AppError::new("browser", format!("无法打开系统浏览器：{e}")))?;
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map_err(|e| AppError::new("browser", format!("无法打开系统浏览器：{e}")))?;
        Ok(())
    }
}

#[derive(Deserialize)]
struct TokenEndpointResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
    scope: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Deserialize)]
struct UserinfoResponse {
    sub: Option<String>,
    email: Option<String>,
    name: Option<String>,
}

pub struct OAuthExchangeInput<'a> {
    pub code: &'a str,
    pub redirect_uri: &'a str,
    pub code_verifier: &'a str,
}

pub fn complete_oauth_exchange(
    repo: &mut TaskRepository,
    creds: &dyn CredentialStore,
    http: &dyn HttpTransport,
    config: &OAuthClientConfig,
    endpoints: &OAuthEndpoints,
    exchange: OAuthExchangeInput<'_>,
) -> Result<GoogleAccount, AppError> {
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("client_id", config.client_id.as_str()),
        ("code", exchange.code),
        ("redirect_uri", exchange.redirect_uri),
        ("code_verifier", exchange.code_verifier),
    ];
    if let Some(secret) = config.client_secret.as_deref() {
        form.push(("client_secret", secret));
    }
    let resp = http.post_form(&endpoints.token_url, &form)?;
    let parsed: TokenEndpointResponse = serde_json::from_str(&resp.body)
        .map_err(|e| AppError::new("oauth_token", format!("解析令牌响应失败：{e}")))?;
    if resp.status >= 400 || parsed.error.is_some() {
        let code_name = parsed.error.as_deref().unwrap_or("token_error");
        let desc = parsed.error_description.as_deref().unwrap_or("");
        return Err(AppError::new(
            "oauth_token",
            format!("令牌交换失败（{code_name}）：{desc}"),
        ));
    }
    let access_token = parsed
        .access_token
        .ok_or_else(|| AppError::new("oauth_token", "令牌响应缺少 access_token"))?;
    let scope = parsed.scope.unwrap_or_default();
    let expires_in = parsed.expires_in.unwrap_or(3600).max(60);
    let expires_at_ms = chrono::Utc::now().timestamp_millis() + expires_in * 1000;

    let ui_resp = http.get_bearer(&endpoints.userinfo_url, &access_token)?;
    if ui_resp.status >= 400 {
        return Err(AppError::new(
            "oauth_userinfo",
            "无法验证 Google 账号主体标识",
        ));
    }
    let userinfo: UserinfoResponse = serde_json::from_str(&ui_resp.body)
        .map_err(|e| AppError::new("oauth_userinfo", format!("解析用户信息失败：{e}")))?;
    let sub = userinfo
        .sub
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| AppError::new("oauth_userinfo", "缺少稳定的 Google sub 主体标识"))?;

    let account = repo.upsert_account(
        &sub,
        userinfo.email.as_deref(),
        userinfo.name.as_deref(),
        &scope,
    )?;

    // Preserve previous refresh_token if Google omits it on re-consent.
    let existing_refresh = creds
        .load(&account.credential_ref)?
        .and_then(|raw| serde_json::from_str::<StoredTokens>(&raw).ok())
        .and_then(|t| t.refresh_token);
    let tokens = StoredTokens {
        access_token,
        refresh_token: parsed.refresh_token.or(existing_refresh),
        expires_at_ms,
        scope,
    };
    let secret_json = serde_json::to_string(&tokens)
        .map_err(|e| AppError::new("serialization", e.to_string()))?;
    creds.save(&account.credential_ref, &secret_json)?;
    Ok(account)
}

pub fn ensure_valid_access_token(
    repo: &mut TaskRepository,
    creds: &dyn CredentialStore,
    http: &dyn HttpTransport,
    endpoints: &OAuthEndpoints,
    account_id: &str,
    now_ms: i64,
) -> Result<String, AppError> {
    let account = repo.account_by_id(account_id)?;
    if account.status == "signed_out" {
        return Err(AppError::new("reauth_required", "账号已退出，请重新登录"));
    }
    let raw = creds.load(&account.credential_ref)?.ok_or_else(|| {
        let _ = repo.set_account_status(account_id, "reauth_required");
        AppError::new("reauth_required", "系统凭据缺失，请重新授权 Google 账号")
    })?;
    let tokens: StoredTokens = serde_json::from_str(&raw).map_err(|_| {
        let _ = repo.set_account_status(account_id, "reauth_required");
        AppError::new("reauth_required", "系统凭据损坏，请重新授权 Google 账号")
    })?;
    // Refresh 60s before expiry.
    if tokens.expires_at_ms > now_ms + 60_000 {
        return Ok(tokens.access_token);
    }
    let Some(refresh_token) = tokens.refresh_token.as_deref() else {
        creds.delete(&account.credential_ref)?;
        repo.set_account_status(account_id, "reauth_required")?;
        return Err(AppError::new(
            "reauth_required",
            "缺少刷新令牌，请重新授权 Google 账号；本地任务与待同步队列已保留",
        ));
    };
    let config = repo.oauth_client_config()?.validate()?;
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("client_id", config.client_id.as_str()),
        ("refresh_token", refresh_token),
    ];
    if let Some(secret) = config.client_secret.as_deref() {
        form.push(("client_secret", secret));
    }
    let resp = http.post_form(&endpoints.token_url, &form)?;
    let parsed: TokenEndpointResponse = serde_json::from_str(&resp.body)
        .map_err(|e| AppError::new("oauth_token", format!("解析刷新响应失败：{e}")))?;
    if resp.status == 401 || resp.status == 400 || parsed.error.as_deref() == Some("invalid_grant")
    {
        creds.delete(&account.credential_ref)?;
        repo.set_account_status(account_id, "reauth_required")?;
        return Err(AppError::new(
            "reauth_required",
            "Google 授权已失效或被撤销，请重新登录；本地任务与专注记录不受影响",
        ));
    }
    if resp.status >= 400 {
        return Err(AppError::new(
            "network",
            format!("刷新令牌暂时失败（HTTP {}），稍后重试", resp.status),
        ));
    }
    let new_access = parsed
        .access_token
        .ok_or_else(|| AppError::new("oauth_token", "刷新响应缺少 access_token"))?;
    let expires_in = parsed.expires_in.unwrap_or(3600).max(60);
    let updated = StoredTokens {
        access_token: new_access.clone(),
        refresh_token: parsed.refresh_token.or(Some(refresh_token.to_owned())),
        expires_at_ms: now_ms + expires_in * 1000,
        scope: parsed.scope.unwrap_or(tokens.scope),
    };
    let secret_json = serde_json::to_string(&updated)
        .map_err(|e| AppError::new("serialization", e.to_string()))?;
    creds.save(&account.credential_ref, &secret_json)?;
    repo.set_account_status(account_id, "connected")?;
    Ok(new_access)
}

pub fn sign_out_account(
    repo: &mut TaskRepository,
    creds: &dyn CredentialStore,
    account_id: &str,
) -> Result<GoogleAccount, AppError> {
    let account = repo.account_by_id(account_id)?;
    creds.delete(&account.credential_ref)?;
    repo.set_account_status(account_id, "signed_out")
}
