//! Refuses requests for another host name, so that a web site cannot reach the API
//! through a DNS name it points at this machine, and requests sent by pages of another
//! origin, which a browser may deliver even though it hides the answer.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::error::ApiError;

/// Where `pnpm dev` serves the UI; it passes the browser's `Origin` on.
const DEV_SERVER_PORT: u16 = 5173;

/// `port` is the one the daemon listens on.
pub(crate) async fn require_local(
    State(port): State<u16>,
    request: Request,
    next: Next,
) -> Response {
    if !is_local(request.headers()) {
        return ApiError::forbidden_host().into_response();
    }
    if !is_own_origin(request.headers(), port) {
        return ApiError::forbidden_origin().into_response();
    }
    next.run(request).await
}

/// A request without `Origin` does not come from a page of another origin.
fn is_own_origin(headers: &HeaderMap, port: u16) -> bool {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let Some(origin) = origins.next() else {
        return true;
    };
    if origins.next().is_some() {
        return false;
    }
    [port, DEV_SERVER_PORT].iter().any(|port| {
        ["127.0.0.1", "localhost"]
            .iter()
            .any(|name| origin.as_bytes() == format!("http://{name}:{port}").as_bytes())
    })
}

fn is_local(headers: &HeaderMap) -> bool {
    let mut hosts = headers.get_all(header::HOST).iter();
    let (Some(host), None) = (hosts.next(), hosts.next()) else {
        return false;
    };
    let Ok(host) = host.to_str() else {
        return false;
    };
    let (name, port) = match host.split_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    };
    let port_ok = port.is_none_or(|port| port.parse::<u16>().is_ok());
    port_ok && (name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost"))
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn local(hosts: &[&str]) -> bool {
        let mut headers = HeaderMap::new();
        for host in hosts {
            headers.append(header::HOST, HeaderValue::from_str(host).unwrap());
        }
        is_local(&headers)
    }

    #[test]
    fn only_the_loopback_names_are_accepted() {
        for host in ["127.0.0.1", "127.0.0.1:7788", "localhost", "LocalHost:5173"] {
            assert!(local(&[host]), "{host}");
        }
        for host in [
            "",
            "example.com",
            "localhost.example.com",
            "127.0.0.1.example.com:7788",
            "127.0.0.2",
            "[::1]:7788",
            "localhost:",
            "localhost:abc",
            "localhost:1:2",
            "user@localhost",
        ] {
            assert!(!local(&[host]), "{host}");
        }
        assert!(!local(&[]));
        assert!(!local(&["localhost", "localhost"]));
    }

    fn own(origins: &[&str]) -> bool {
        let mut headers = HeaderMap::new();
        for origin in origins {
            headers.append(header::ORIGIN, HeaderValue::from_str(origin).unwrap());
        }
        is_own_origin(&headers, 7788)
    }

    #[test]
    fn only_the_daemon_and_the_dev_server_are_accepted_as_origin() {
        assert!(own(&[]));
        for origin in [
            "http://127.0.0.1:7788",
            "http://localhost:7788",
            "http://127.0.0.1:5173",
            "http://localhost:5173",
        ] {
            assert!(own(&[origin]), "{origin}");
        }
        for origin in [
            "",
            "null",
            "http://example.com",
            "http://localhost",
            "http://localhost:3000",
            "http://127.0.0.1:77880",
            "https://localhost:7788",
            "http://localhost:7788/",
            "http://localhost.example.com:7788",
            "http://app.localhost:5173",
            "http://[::1]:7788",
        ] {
            assert!(!own(&[origin]), "{origin}");
        }
        assert!(!own(&["http://localhost:7788", "http://localhost:7788"]));
    }
}
