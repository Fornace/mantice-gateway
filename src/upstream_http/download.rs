//! Resolve once and connect only to an address from the validated DNS reply.
use super::*;
use std::net::{IpAddr, ToSocketAddrs};

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !matches!(a, 0 | 10 | 127 | 224..=255)
                && !matches!(
                    (a, b),
                    (100, 64..=127) | (169, 254) | (172, 16..=31) | (192, 168) | (198, 18..=19)
                )
                && !matches!((a, b, c), (192, 0, 0 | 2) | (198, 51, 100) | (203, 0, 113))
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            // Global unicast only; reject transition/tunnel ranges as well.
            (0x2000..=0x3fff).contains(&a)
                && a != 0x2002
                && !(a == 0x2001 && (b < 0x200 || b == 0xdb8))
        }
    }
}

fn resolve(url: &str, allow_local: bool) -> Result<Option<CString>, Error> {
    let invalid = || Error::InvalidRequest("invalid plugin download authority".into());
    let (scheme, rest) = url.split_once("://").ok_or_else(invalid)?;
    let default_port = match scheme {
        "https" => 443,
        "http" => 80,
        _ => return Err(invalid()),
    };
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    let (host, port) = if let Some(ip) = authority.strip_prefix('[') {
        let (host, tail) = ip.split_once(']').ok_or_else(invalid)?;
        host.parse::<std::net::Ipv6Addr>().map_err(|_| invalid())?;
        (
            host,
            if tail.is_empty() {
                None
            } else {
                Some(tail.strip_prefix(':').ok_or_else(invalid)?)
            },
        )
    } else {
        let (host, port) = authority
            .split_once(':')
            .map_or((authority, None), |(h, p)| (h, Some(p)));
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        {
            return Err(invalid());
        }
        (host, port)
    };
    let port = port
        .map_or(Ok(default_port), str::parse::<u16>)
        .map_err(|_| invalid())?;
    if port == 0 {
        return Err(invalid());
    }
    if allow_local {
        return Ok(None);
    }
    let addresses: Vec<_> = (host, port)
        .to_socket_addrs()
        .map_err(|_| Error::InvalidRequest("plugin download hostname did not resolve".into()))?
        .collect();
    if addresses.is_empty() || addresses.iter().any(|addr| !public(addr.ip())) {
        return Err(Error::InvalidRequest(
            "plugin download requires public addresses".into(),
        ));
    }
    let ip = match addresses[0].ip() {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => format!("[{ip}]"),
    };
    // Wildcard the source host and port; curl preserves original TLS SNI and Host.
    Ok(Some(
        CString::new(format!("::{ip}:{port}")).map_err(|_| invalid())?,
    ))
}

pub(super) fn target(url: &str) -> Result<Option<CString>, Error> {
    resolve(
        url,
        std::env::var("MANTICE_ALLOW_LOCAL_PLUGIN_REPOS").as_deref() == Ok("1"),
    )
}

pub(super) unsafe fn configure(handle: *mut Curl, rules: &HeaderList) -> Result<(), Error> {
    const CONNECT_TO: c_int = 10243;
    const PROXY: c_int = 10004;
    const FRESH_CONNECT: c_int = 74;
    const FORBID_REUSE: c_int = 75;
    // Do not allow environment proxies or a cached socket to bypass the pin.
    unsafe {
        if curl_easy_setopt(handle, CONNECT_TO, rules.0) != CURLE_OK
            || curl_easy_setopt(handle, PROXY, c"".as_ptr()) != CURLE_OK
            || curl_easy_setopt(handle, FRESH_CONNECT, 1 as c_long) != CURLE_OK
            || curl_easy_setopt(handle, FORBID_REUSE, 1 as c_long) != CURLE_OK
        {
            return Err(Error::InvalidRequest(
                "could not enforce plugin download address policy".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_public_targets_unless_local_downloads_are_enabled() {
        for host in [
            "localhost",
            "127.0.0.1",
            "10.0.0.1",
            "172.31.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "[::1]",
            "[::ffff:127.0.0.1]",
            "[fd00::1]",
            "[fe80::1]",
        ] {
            let url = format!("http://{host}:8080/artifact");
            assert!(resolve(&url, false).is_err(), "allowed {host}");
            assert!(matches!(resolve(&url, true), Ok(None)));
        }
        assert_eq!(
            resolve("https://1.1.1.1/", false)
                .unwrap()
                .unwrap()
                .to_str()
                .unwrap(),
            "::1.1.1.1:443"
        );
    }
}
