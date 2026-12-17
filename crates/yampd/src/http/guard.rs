//! Host/Origin guard (D8): blocks DNS rebinding (foreign `Host`) and browser CSRF (foreign
//! `Origin`). There is no auth; any local process may call the API.

use axum::extract::Request;
use axum::http::header::{HOST, ORIGIN};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use yamp_proto::{ApiError, ErrorCode};

use super::errors::HttpError;

const LOCAL_HOSTS: &[&str] = &["localhost", "127.0.0.1", "[::1]"];

/// Middleware: rejects requests whose `Host` is not localhost, or whose `Origin` (if
/// present) is not a localhost origin.
pub async fn local_only(req: Request, next: Next) -> Response {
    let headers = req.headers();
    let host = headers.get(HOST).and_then(|h| h.to_str().ok());
    if !host.is_some_and(is_local_authority) {
        return forbidden("Host must be localhost");
    }
    if let Some(origin) = headers.get(ORIGIN) {
        let ok = origin.to_str().ok().is_some_and(is_local_origin);
        if !ok {
            return forbidden("cross-origin requests are not allowed");
        }
    }
    next.run(req).await
}

fn forbidden(msg: &str) -> Response {
    HttpError(ApiError::new(ErrorCode::Forbidden, msg)).into_response()
}

/// `host` or `host:port` with a localhost host.
fn is_local_authority(authority: &str) -> bool {
    let host = match authority.rsplit_once(':') {
        // Not the inside of `[::1]`.
        Some((h, port)) if !port.contains(']') => {
            if port.parse::<u16>().is_err() {
                return false;
            }
            h
        }
        _ => authority,
    };
    LOCAL_HOSTS.iter().any(|l| host.eq_ignore_ascii_case(l))
}

/// `http(s)://` + a localhost authority.
fn is_local_origin(origin: &str) -> bool {
    origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
        .is_some_and(is_local_authority)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorities() {
        for ok in [
            "localhost",
            "LOCALHOST:7373",
            "127.0.0.1",
            "127.0.0.1:1",
            "[::1]",
            "[::1]:7373",
        ] {
            assert!(is_local_authority(ok), "{ok}");
        }
        for bad in [
            "",
            "evil.com",
            "localhost.evil.com",
            "127.0.0.1.nip.io:7373",
            "localhost:abc",
            "localhost:",
            "::1",
            "0.0.0.0:7373",
            "evil.com:7373",
        ] {
            assert!(!is_local_authority(bad), "{bad}");
        }
    }

    #[test]
    fn origins() {
        assert!(is_local_origin("http://localhost:7373"));
        assert!(is_local_origin("https://127.0.0.1"));
        assert!(!is_local_origin("null"));
        assert!(!is_local_origin("http://evil.com"));
        assert!(!is_local_origin("localhost"));
        assert!(!is_local_origin("file://localhost"));
    }
}
