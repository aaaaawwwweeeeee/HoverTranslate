//! 基于 WinHTTP 的最小 HTTPS 客户端。
//!
//! 安全约束：
//! - 只允许 `https://`，不提供关闭 TLS 证书校验的开关；
//! - 拒绝内嵌用户名密码的 URL；
//! - 关闭自动重定向（跨主机重定向不得携带原 API Key）；
//! - 响应体有硬性大小上限，超过立即中止；
//! - 任何错误信息都不包含 API Key 或完整请求头。

use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Networking::WinHttp::{
    WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
    WINHTTP_QUERY_CONTENT_TYPE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    ERROR_WINHTTP_TIMEOUT,
};

use crate::platform::raii::{Hinternet, WinHttpHandle};
use crate::util::wide;

const USER_AGENT: &str = "HoverTranslate/1.0 (Windows; portable)";

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub timeout_ms: u32,
}

#[derive(Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

#[derive(Debug)]
pub enum HttpError {
    InvalidUrl(String),
    Network(String),
    Timeout,
    Cancelled,
    TooLarge,
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HttpError::InvalidUrl(m) => write!(f, "地址无效：{}", m),
            HttpError::Network(m) => write!(f, "网络错误：{}", m),
            HttpError::Timeout => write!(f, "请求超时"),
            HttpError::Cancelled => write!(f, "请求已取消"),
            HttpError::TooLarge => write!(f, "响应内容超过大小上限"),
        }
    }
}

struct ParsedUrl {
    host: String,
    port: u16,
    path: String,
}

/// 严格解析 https URL，拒绝内嵌凭据与异常端口
fn parse_https_url(url: &str) -> Result<ParsedUrl, HttpError> {
    let url = url.trim();
    if url.len() > 2048 {
        return Err(HttpError::InvalidUrl("长度异常".into()));
    }
    let rest = match url.strip_prefix("https://") {
        Some(r) => r,
        None => return Err(HttpError::InvalidUrl("只允许 https:// 地址".into())),
    };
    if rest.is_empty() {
        return Err(HttpError::InvalidUrl("缺少主机名".into()));
    }
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.contains('@') {
        return Err(HttpError::InvalidUrl("不允许在地址中内嵌账号密码".into()));
    }
    if authority.is_empty() || authority.len() > 253 {
        return Err(HttpError::InvalidUrl("主机名异常".into()));
    }
    if authority.chars().any(|c| c.is_whitespace() || c == '\\') {
        return Err(HttpError::InvalidUrl("主机名包含非法字符".into()));
    }

    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        // IPv6 字面量
        match stripped.find(']') {
            Some(end) => {
                let host = &stripped[..end];
                let tail = &stripped[end + 1..];
                let port = if let Some(p) = tail.strip_prefix(':') {
                    p.parse::<u16>()
                        .map_err(|_| HttpError::InvalidUrl("端口异常".into()))?
                } else if tail.is_empty() {
                    443
                } else {
                    return Err(HttpError::InvalidUrl("主机名异常".into()));
                };
                (host.to_string(), port)
            }
            None => return Err(HttpError::InvalidUrl("IPv6 地址格式错误".into())),
        }
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => {
                let port = p
                    .parse::<u16>()
                    .map_err(|_| HttpError::InvalidUrl("端口异常".into()))?;
                (h.to_string(), port)
            }
            None => (authority.to_string(), 443),
        }
    };

    if host.is_empty() {
        return Err(HttpError::InvalidUrl("缺少主机名".into()));
    }
    if port != 443 {
        return Err(HttpError::InvalidUrl("只允许 443 端口".into()));
    }

    let path = if path.is_empty() {
        "/".to_string()
    } else {
        path.to_string()
    };
    if path.len() > 2048 || path.chars().any(|c| c.is_control()) {
        return Err(HttpError::InvalidUrl("路径异常".into()));
    }

    Ok(ParsedUrl { host, port, path })
}

fn last_error_text() -> String {
    let code = unsafe { GetLastError() };
    format!("WinHTTP 错误 {}", code.0)
}

/// 执行一次 HTTPS 请求。`max_body` 为响应体上限（字节）。
pub fn request(
    req: &HttpRequest,
    max_body: usize,
    cancelled: &AtomicBool,
) -> Result<HttpResponse, HttpError> {
    let parsed = parse_https_url(&req.url)?;

    let agent = wide(USER_AGENT);
    // 使用系统已配置的代理（不做 WPAD 自动发现，避免首次解析长时间阻塞）
    let session = unsafe {
        WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    };
    let session = WinHttpHandle::new(session)
        .ok_or_else(|| HttpError::Network(format!("无法创建会话（{}）", last_error_text())))?;

    let timeout = req.timeout_ms.clamp(2000, 60_000) as i32;
    unsafe {
        let _ = WinHttpSetTimeouts(session.raw(), timeout, timeout, timeout, timeout);
    }

    let host = wide(&parsed.host);
    let connect = unsafe { WinHttpConnect(session.raw(), PCWSTR(host.as_ptr()), parsed.port, 0) };
    let connect = WinHttpHandle::new(connect)
        .ok_or_else(|| HttpError::Network(format!("无法连接主机（{}）", last_error_text())))?;

    let verb = wide(req.method);
    let path = wide(&parsed.path);
    let request = unsafe {
        WinHttpOpenRequest(
            connect.raw(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    };
    let request = WinHttpHandle::new(request)
        .ok_or_else(|| HttpError::Network(format!("无法创建请求（{}）", last_error_text())))?;

    // 关闭自动重定向
    let redirect_policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_le_bytes();
    unsafe {
        let _ = WinHttpSetOption(
            Some(request.raw() as *const core::ffi::c_void),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&redirect_policy),
        );
    }

    if cancelled.load(Ordering::Acquire) {
        return Err(HttpError::Cancelled);
    }

    // 请求头
    let mut header_text = String::new();
    for (k, v) in &req.headers {
        if k.is_empty() || v.is_empty() || k.contains(['\r', '\n']) || v.contains(['\r', '\n']) {
            return Err(HttpError::InvalidUrl("请求头包含非法字符".into()));
        }
        header_text.push_str(k);
        header_text.push_str(": ");
        header_text.push_str(v);
        header_text.push_str("\r\n");
    }
    // 注意：WinHttpSendRequest 的 dwHeadersLength 以字符数计，不能包含结尾 NUL
    let headers_wide: Option<Vec<u16>> = if header_text.is_empty() {
        None
    } else {
        let mut buf = wide(&header_text);
        buf.pop();
        Some(buf)
    };
    let headers_slice: Option<&[u16]> = headers_wide.as_deref();

    let body_len = req.body.as_ref().map(|b| b.len()).unwrap_or(0) as u32;
    let body_ptr = req
        .body
        .as_ref()
        .map(|b| b.as_ptr() as *const core::ffi::c_void)
        .unwrap_or(std::ptr::null());

    let send_result = unsafe {
        WinHttpSendRequest(
            request.raw(),
            headers_slice,
            if body_len == 0 { None } else { Some(body_ptr) },
            body_len,
            body_len,
            0,
        )
    };
    if let Err(e) = send_result {
        return Err(map_winhttp_error(e));
    }

    if let Err(e) = unsafe { WinHttpReceiveResponse(request.raw(), std::ptr::null_mut()) } {
        return Err(map_winhttp_error(e));
    }

    // 状态码
    let mut status: u32 = 0;
    let mut status_len: u32 = 4;
    let status_ok = unsafe {
        WinHttpQueryHeaders(
            request.raw(),
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut core::ffi::c_void),
            &mut status_len,
            std::ptr::null_mut(),
        )
    };
    if status_ok.is_err() {
        return Err(HttpError::Network("无法读取响应状态码".into()));
    }

    let content_type = query_header_string(request.raw(), WINHTTP_QUERY_CONTENT_TYPE);

    // 分块读取
    let mut body: Vec<u8> = Vec::with_capacity(8 * 1024);
    let mut chunk = vec![0u8; 8 * 1024];
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Err(HttpError::Cancelled);
        }
        let mut read: u32 = 0;
        let res = unsafe {
            WinHttpReadData(
                request.raw(),
                chunk.as_mut_ptr() as *mut core::ffi::c_void,
                chunk.len() as u32,
                &mut read,
            )
        };
        if let Err(e) = res {
            return Err(map_winhttp_error(e));
        }
        if read == 0 {
            break;
        }
        if body.len() + read as usize > max_body {
            return Err(HttpError::TooLarge);
        }
        body.extend_from_slice(&chunk[..read as usize]);
    }

    // 关闭句柄顺序由 RAII 保证：request -> connect -> session
    drop(request);
    drop(connect);
    drop(session);

    Ok(HttpResponse {
        status: status as u16,
        content_type,
        body,
    })
}

fn query_header_string(handle: Hinternet, level: u32) -> String {
    let mut buf = [0u16; 256];
    let mut len = (buf.len() * 2) as u32;
    let res = unsafe {
        WinHttpQueryHeaders(
            handle,
            level,
            PCWSTR::null(),
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if res.is_err() {
        return String::new();
    }
    let chars = (len as usize / 2).min(buf.len());
    crate::util::from_wide_fixed(&buf[..chars])
}

fn map_winhttp_error(err: windows::core::Error) -> HttpError {
    let code = unsafe { GetLastError() };
    if code.0 == ERROR_WINHTTP_TIMEOUT {
        return HttpError::Timeout;
    }
    HttpError::Network(format!("{} (0x{:08X})", code.0, err.code().0 as u32))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_plain_http() {
        assert!(parse_https_url("http://example.com/").is_err());
    }

    #[test]
    fn reject_credentials() {
        assert!(parse_https_url("https://user:pass@example.com/").is_err());
    }

    #[test]
    fn reject_odd_port() {
        assert!(parse_https_url("https://example.com:8443/").is_err());
    }

    #[test]
    fn accept_normal() {
        let p = parse_https_url("https://api.example.com/v2/translate").unwrap();
        assert_eq!(p.host, "api.example.com");
        assert_eq!(p.port, 443);
        assert_eq!(p.path, "/v2/translate");
    }

    #[test]
    fn accept_no_path() {
        let p = parse_https_url("https://example.com").unwrap();
        assert_eq!(p.path, "/");
    }
}
