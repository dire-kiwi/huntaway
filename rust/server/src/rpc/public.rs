//! `public.*` (apps/server/src/rpc/public.ts): what a client may ask before it has a token.

use huntaway_protocol::errors::RpcError;

use super::{Registry, fail, success};

pub fn register(r: &mut Registry) {
    r.void("public.health", None, |call| async move {
        success(&call.server.about.health)
    });
    r.void("public.openToken", None, |call| async move {
        let server = &call.server;
        let host = call.header("host").unwrap_or_default();
        if server.config.open_token
            && (!loopback_only(&server.config.host) || loopback_host_header(&host))
        {
            success(serde_json::json!({ "token": server.identity.token }))
        } else {
            fail(RpcError::not_found("route", "public.openToken"))
        }
    });
    // A phone pairing with the PIN the board shows (HE-91): a device and its token.
    r.method::<huntaway_protocol::rpc::public::Pair, _, _>(|call, p| async move {
        match call.server.hosts.devices.pair(&p.pin, &p.name) {
            Ok(paired) => success(paired),
            Err(e) => fail(e),
        }
    });
}

/// `public.openToken`'s guard: a server bound to this machine only (any 127.x address, localhost or ::1) gives the
/// token only for a loopback `Host` header, against DNS rebinding.
fn loopback_only(host: &str) -> bool {
    host.starts_with("127.") || host == "localhost" || host == "::1"
}

fn loopback_host_header(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let name = match lower.rsplit_once(':') {
        Some((name, port))
            if !name.is_empty() && !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) =>
        {
            // `[::1]:80` splits at the port's colon; a bare `[::1]` has no port.
            name.to_owned()
        }
        _ => lower.clone(),
    };
    if name == "localhost" || name == "[::1]" {
        return true;
    }
    let mut parts = name.split('.');
    parts.next() == Some("127")
        && parts.clone().count() == 3
        && parts.all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_host_headers() {
        for ok in [
            "localhost",
            "127.0.0.1:8080",
            "127.1.2.3",
            "[::1]:99",
            "LOCALHOST:1",
        ] {
            assert!(loopback_host_header(ok), "{ok}");
        }
        for no in [
            "",
            "example.com",
            "127.0.0.1.evil.com",
            "10.0.0.1:80",
            "[::2]",
        ] {
            assert!(!loopback_host_header(no), "{no}");
        }
    }
}
