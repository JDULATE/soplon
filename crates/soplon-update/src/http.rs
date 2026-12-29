//! HTTPS GET through WinHTTP, the client built into Windows: no TLS or HTTP
//! crates, and Windows' own certificate checks and proxy settings.

use crate::Error;

/// Something that can fetch a URL. The real one is WinHTTP; tests use fakes.
pub trait Http {
    /// GETs `url` over HTTPS and returns the body, failing if it is longer
    /// than `limit` bytes or the answer is not 200.
    fn get(&self, url: &str, accept: &str, limit: u64) -> Result<Vec<u8>, Error>;
}

/// Hosts a request may go to or be redirected to.
pub fn allowed_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == "api.github.com" || host == "github.com" || host.ends_with(".githubusercontent.com")
}

/// Splits `https://host[:port]/path` into its parts. Only HTTPS is accepted.
pub fn split_url(url: &str) -> Option<(String, u16, String)> {
    let rest = url.strip_prefix("https://")?;
    let (authority, path) = match rest.find(['/', '?']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (authority, 443),
    };
    let path = if path.starts_with('?') {
        format!("/{path}")
    } else {
        path.to_owned()
    };
    Some((host.to_owned(), port, path))
}

/// The client to use for real.
#[cfg(windows)]
pub fn default_client(version: &str) -> Result<WinHttp, Error> {
    WinHttp::new(&format!("soplon/{version}"))
}

#[cfg(not(windows))]
pub fn default_client(_: &str) -> Result<Unsupported, Error> {
    Err(Error::Network("solo funciona en Windows".into()))
}

#[cfg(not(windows))]
pub struct Unsupported;

#[cfg(not(windows))]
impl Http for Unsupported {
    fn get(&self, _: &str, _: &str, _: u64) -> Result<Vec<u8>, Error> {
        Err(Error::Network("solo funciona en Windows".into()))
    }
}

#[cfg(windows)]
pub use win::WinHttp;

#[cfg(windows)]
mod win {
    use super::{Http, allowed_host, split_url};
    use crate::Error;
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::Networking::WinHttp::*;

    /// Most redirects followed (GitHub uses one, to its file servers).
    const MAX_REDIRECTS: usize = 5;
    /// Milliseconds for name lookup, connecting, sending and each receive.
    const TIMEOUT_MS: i32 = 30_000;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn last_error(what: &str) -> Error {
        // SAFETY: no arguments.
        let code = unsafe { GetLastError() };
        let why = match code {
            12002 => "se agotó el tiempo de espera".to_owned(),
            12007 => "no se encuentra el servidor (¿hay conexión a internet?)".to_owned(),
            12029 | 12030 => "no se pudo conectar (¿hay conexión a internet?)".to_owned(),
            12175 | 12045 | 12037 | 12038 | 12044 => {
                "el certificado del servidor no es válido".to_owned()
            }
            c => format!("error {c} de WinHTTP"),
        };
        Error::Network(format!("{what}: {why}"))
    }

    /// A WinHTTP handle, closed on drop.
    struct Handle(*mut c_void);

    impl Handle {
        fn new(h: *mut c_void, what: &str) -> Result<Self, Error> {
            if h.is_null() {
                Err(last_error(what))
            } else {
                Ok(Handle(h))
            }
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle came from WinHTTP and is closed once.
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }

    /// A WinHTTP session. Redirects are followed by hand, so every hop is
    /// checked to be HTTPS and on GitHub.
    pub struct WinHttp {
        session: Handle,
    }

    // SAFETY: a WinHTTP session handle can be used from any thread.
    unsafe impl Send for WinHttp {}
    unsafe impl Sync for WinHttp {}

    impl WinHttp {
        pub fn new(user_agent: &str) -> Result<Self, Error> {
            let agent = wide(user_agent);
            // SAFETY: the strings are NUL-terminated and live for the call.
            let session = Handle::new(
                unsafe {
                    WinHttpOpen(
                        agent.as_ptr(),
                        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                        std::ptr::null(),
                        std::ptr::null(),
                        0,
                    )
                },
                "no se pudo preparar la conexión",
            )?;
            // SAFETY: a live session handle.
            unsafe {
                WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS);
            }
            // TLS 1.2 or 1.3 only; older Windows 10 builds lack the 1.3 flag.
            for protocols in [
                WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3,
                WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2,
            ] {
                if set_u32(&session, WINHTTP_OPTION_SECURE_PROTOCOLS, protocols) {
                    break;
                }
            }
            Ok(WinHttp { session })
        }

        /// One request without following redirects: the status, the
        /// `Location` header and, for 200, the body.
        fn once(&self, url: &str, accept: &str, limit: u64) -> Result<Answer, Error> {
            let (host, port, path) =
                split_url(url).ok_or_else(|| Error::Redirect(url.to_owned()))?;
            if !allowed_host(&host) {
                return Err(Error::Redirect(host));
            }
            let whost = wide(&host);
            let wpath = wide(&path);
            let wget = wide("GET");
            let headers = wide(&format!(
                "Accept: {accept}\r\nX-GitHub-Api-Version: 2022-11-28\r\n"
            ));
            // SAFETY: all strings are NUL-terminated and outlive the calls;
            // handles are checked and closed by `Handle`.
            unsafe {
                let connect = Handle::new(
                    WinHttpConnect(self.session.0, whost.as_ptr(), port, 0),
                    "no se pudo conectar",
                )?;
                let request = Handle::new(
                    WinHttpOpenRequest(
                        connect.0,
                        wget.as_ptr(),
                        wpath.as_ptr(),
                        std::ptr::null(),
                        std::ptr::null(),
                        std::ptr::null(),
                        WINHTTP_FLAG_SECURE,
                    ),
                    "no se pudo preparar la petición",
                )?;
                set_u32(
                    &request,
                    WINHTTP_OPTION_DISABLE_FEATURE,
                    WINHTTP_DISABLE_REDIRECTS,
                );
                if WinHttpSendRequest(
                    request.0,
                    headers.as_ptr(),
                    u32::MAX, // NUL-terminated
                    std::ptr::null(),
                    0,
                    0,
                    0,
                ) == 0
                {
                    return Err(last_error("no se pudo enviar la petición"));
                }
                if WinHttpReceiveResponse(request.0, std::ptr::null_mut()) == 0 {
                    return Err(last_error("no llegó respuesta"));
                }
                let status = query_number(&request, WINHTTP_QUERY_STATUS_CODE)
                    .ok_or_else(|| last_error("respuesta sin código"))?;
                if (300..400).contains(&status) {
                    let location = query_string(&request, WINHTTP_QUERY_LOCATION)
                        .ok_or_else(|| Error::Answer("redirección sin destino".into()))?;
                    return Ok(Answer::Redirect(location));
                }
                if status != 200 {
                    return Err(Error::Status {
                        status,
                        url: url.to_owned(),
                    });
                }
                if let Some(len) = query_number(&request, WINHTTP_QUERY_CONTENT_LENGTH)
                    && u64::from(len) > limit
                {
                    return Err(too_big(url, limit));
                }
                let mut body = Vec::new();
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let mut read = 0u32;
                    if WinHttpReadData(
                        request.0,
                        buf.as_mut_ptr().cast(),
                        buf.len() as u32,
                        &mut read,
                    ) == 0
                    {
                        return Err(last_error("se cortó la descarga"));
                    }
                    if read == 0 {
                        break;
                    }
                    if body.len() as u64 + u64::from(read) > limit {
                        return Err(too_big(url, limit));
                    }
                    body.extend_from_slice(&buf[..read as usize]);
                }
                Ok(Answer::Body(body))
            }
        }
    }

    enum Answer {
        Body(Vec<u8>),
        Redirect(String),
    }

    fn too_big(url: &str, limit: u64) -> Error {
        Error::TooBig {
            name: url.rsplit('/').next().unwrap_or(url).to_owned(),
            limit_mb: (limit / (1024 * 1024)).max(1),
        }
    }

    impl Http for WinHttp {
        fn get(&self, url: &str, accept: &str, limit: u64) -> Result<Vec<u8>, Error> {
            let mut url = url.to_owned();
            for _ in 0..=MAX_REDIRECTS {
                match self.once(&url, accept, limit)? {
                    Answer::Body(b) => return Ok(b),
                    Answer::Redirect(next) => url = next,
                }
            }
            Err(Error::Answer("demasiadas redirecciones".into()))
        }
    }

    fn set_u32(h: &Handle, option: u32, value: u32) -> bool {
        // SAFETY: a live handle and a 4-byte buffer.
        unsafe { WinHttpSetOption(h.0, option, (&raw const value).cast(), 4) != 0 }
    }

    /// # Safety
    /// `h` must be a request whose response has been received.
    unsafe fn query_number(h: &Handle, info: u32) -> Option<u32> {
        let mut value = 0u32;
        let mut len = 4u32;
        // SAFETY: a 4-byte buffer for a number query.
        let ok = unsafe {
            WinHttpQueryHeaders(
                h.0,
                info | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                (&raw mut value).cast(),
                &mut len,
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(value)
    }

    /// # Safety
    /// `h` must be a request whose response has been received.
    unsafe fn query_string(h: &Handle, info: u32) -> Option<String> {
        let mut buf = vec![0u16; 4096];
        let mut len = (buf.len() * 2) as u32;
        // SAFETY: `len` is the buffer's size in bytes.
        let ok = unsafe {
            WinHttpQueryHeaders(
                h.0,
                info,
                std::ptr::null(),
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize / 2]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_urls() {
        assert_eq!(
            split_url("https://api.github.com/repos/a/b/releases/latest"),
            Some((
                "api.github.com".into(),
                443,
                "/repos/a/b/releases/latest".into()
            ))
        );
        assert_eq!(
            split_url("https://example.com:8443?x=1"),
            Some(("example.com".into(), 8443, "/?x=1".into()))
        );
        assert_eq!(
            split_url("https://github.com"),
            Some(("github.com".into(), 443, "/".into()))
        );
        assert_eq!(split_url("http://github.com/x"), None);
        assert_eq!(split_url("https://user@github.com/x"), None);
        assert_eq!(split_url("https:///x"), None);
    }

    #[test]
    fn only_github_hosts() {
        assert!(allowed_host("api.github.com"));
        assert!(allowed_host("GitHub.com"));
        assert!(allowed_host("objects.githubusercontent.com"));
        assert!(allowed_host("release-assets.githubusercontent.com"));
        assert!(!allowed_host("githubusercontent.com.evil.example"));
        assert!(!allowed_host("evilgithub.com"));
        assert!(!allowed_host("example.com"));
    }
}
