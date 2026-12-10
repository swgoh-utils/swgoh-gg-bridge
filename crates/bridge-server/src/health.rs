//! The check behind `bridge-server --check`, which the container's `HEALTHCHECK` runs.
//!
//! The image has no shell and no `curl`, so the binary asks its own running copy. It speaks just
//! enough HTTP/1.1 to read a status line, which keeps the check to a few milliseconds and free of
//! the async runtime and the TLS stack.

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::Duration;

use anyhow::{Context as _, bail};

/// Where a server listening on `listen` can be reached from the same machine: the address itself,
/// or the loopback address when it listens on every interface.
pub fn local_address(listen: SocketAddr) -> SocketAddr {
    let ip = match listen.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, listen.port())
}

/// Succeeds when the server listening on `listen` answers `/readyz` with `200`, which it does once
/// the static endpoints have been built from Comlink.
pub fn check(listen: SocketAddr, timeout: Duration) -> anyhow::Result<()> {
    let address = local_address(listen);
    let mut stream =
        TcpStream::connect_timeout(&address, timeout).with_context(|| format!("connecting to {address}"))?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(b"GET /readyz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;

    let mut status_line = String::new();
    BufReader::new(stream).read_line(&mut status_line).context("reading the status line")?;
    match status_line.split_whitespace().nth(1) {
        Some("200") => Ok(()),
        Some(status) => bail!("not ready: /readyz answered {status}"),
        None => bail!("not ready: /readyz gave no status line"),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;
    use std::net::TcpListener;

    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(2);

    /// Answers one request with `status_line` and reports the request it was sent.
    fn answering(status_line: &'static str) -> (SocketAddr, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let served = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 256];
            let read = stream.read(&mut request).unwrap();
            stream.write_all(format!("{status_line}\r\ncontent-length: 0\r\n\r\n").as_bytes()).unwrap();
            String::from_utf8_lossy(&request[..read]).into_owned()
        });
        (address, served)
    }

    #[test]
    fn a_ready_server_passes_and_is_asked_for_readyz() {
        let (address, served) = answering("HTTP/1.1 200 OK");
        check(address, TIMEOUT).unwrap();
        assert!(served.join().unwrap().starts_with("GET /readyz HTTP/1.1\r\n"));
    }

    #[test]
    fn a_server_that_is_still_loading_fails_with_its_status() {
        let (address, served) = answering("HTTP/1.1 503 Service Unavailable");
        let error = check(address, TIMEOUT).unwrap_err();
        assert_eq!(error.to_string(), "not ready: /readyz answered 503");
        served.join().unwrap();
    }

    #[test]
    fn nothing_listening_fails() {
        let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert!(check(free, TIMEOUT).is_err());
    }

    #[test]
    fn a_server_on_every_interface_is_reached_through_loopback() {
        assert_eq!(local_address("0.0.0.0:3200".parse().unwrap()), "127.0.0.1:3200".parse().unwrap());
        assert_eq!(local_address("[::]:3200".parse().unwrap()), "[::1]:3200".parse().unwrap());
        assert_eq!(local_address("10.1.2.3:8080".parse().unwrap()), "10.1.2.3:8080".parse().unwrap());
    }
}
