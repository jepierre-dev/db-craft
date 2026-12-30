//! Just enough HTTPS to download from GitHub: `GET`, redirects to known hosts and a size limit.
//! What it brings is not trusted for having arrived: packages are checked with their signature.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::ClientConfig;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

use crate::error::UpdateError;

const CONNECT_WAIT: Duration = Duration::from_secs(20);
/// Without receiving anything.
const READ_WAIT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: usize = 5;
const MAX_HEAD: usize = 32 * 1024;
const BUFFER: usize = 64 * 1024;

pub(crate) struct Http {
    tls: TlsConnector,
    /// Every host is here. Only for tests.
    route: Option<SocketAddr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Url {
    host: String,
    path: String,
}

impl Url {
    /// `None` unless it is plain HTTPS: no port, user or strange characters.
    pub fn parse(text: &str) -> Option<Self> {
        let rest = text.strip_prefix("https://")?;
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (host, path) = rest.split_at(end);
        let valid = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-');
        if host.is_empty()
            || !host.bytes().all(valid)
            || !path.bytes().all(|c| c.is_ascii_graphic())
        {
            return None;
        }
        let path = path.split('#').next().unwrap_or_default();
        let path = if path.starts_with('/') {
            path.to_string()
        } else {
            format!("/{path}")
        };
        let host = host.to_ascii_lowercase();
        Some(Self { host, path })
    }

    fn follow(&self, location: &str) -> Option<Self> {
        if location.starts_with('/') && !location.starts_with("//") {
            Self::parse(&format!("https://{}{location}", self.host))
        } else {
            Self::parse(location)
        }
    }

    fn is_github(&self) -> bool {
        matches!(self.host.as_str(), "github.com" | "api.github.com")
            || self.host.ends_with(".githubusercontent.com")
    }
}

impl Http {
    pub fn new(tls: ClientConfig, route: Option<SocketAddr>) -> Self {
        let tls = TlsConnector::from(Arc::new(tls));
        Self { tls, route }
    }

    /// The whole answer, in memory.
    pub async fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>, UpdateError> {
        let mut body = self.open(url, limit).await?;
        let mut bytes = Vec::new();
        while let Some(chunk) = body.chunk().await? {
            bytes.extend_from_slice(chunk);
        }
        Ok(bytes)
    }

    /// The answer, to be read in pieces. It is an error if it is longer than `limit`.
    pub async fn open(&self, url: &str, limit: u64) -> Result<Body, UpdateError> {
        let mut url = Url::parse(url).ok_or(UpdateError::Protocol("la dirección no es válida"))?;
        for _ in 0..=MAX_REDIRECTS {
            let (head, stream) = self.request(&url).await?;
            match head.status {
                200 => return Body::new(stream, &head, limit),
                301 | 302 | 303 | 307 | 308 => {
                    let location = head.location.unwrap_or_default();
                    let next = url.follow(&location);
                    let next = next.filter(Url::is_github);
                    url = next.ok_or_else(|| UpdateError::OtherHost(shorten(&location)))?;
                }
                status => return Err(UpdateError::Server(status, head.wait)),
            }
        }
        Err(UpdateError::Protocol("hay demasiados desvíos"))
    }

    async fn request(&self, url: &Url) -> Result<(Head, Stream), UpdateError> {
        let connect = async {
            let tcp = match self.route {
                Some(address) => TcpStream::connect(address).await?,
                None => TcpStream::connect((url.host.as_str(), 443)).await?,
            };
            let name = ServerName::try_from(url.host.clone()).map_err(std::io::Error::other)?;
            self.tls.connect(name, tcp).await
        };
        let mut tls = in_time(CONNECT_WAIT, connect).await?;
        // It says nothing about who asks: neither the version nor the system.
        let request = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: dbcraft\r\nAccept: */*\r\n\
             Accept-Encoding: identity\r\nConnection: close\r\n\r\n",
            url.path, url.host
        );
        let send = async {
            tls.write_all(request.as_bytes()).await?;
            tls.flush().await
        };
        in_time(READ_WAIT, send).await?;
        let mut stream = BufReader::with_capacity(BUFFER, tls);
        let head = Head::read(&mut stream).await?;
        Ok((head, stream))
    }
}

type Stream = BufReader<TlsStream<TcpStream>>;

async fn in_time<T>(
    limit: Duration,
    work: impl Future<Output = std::io::Result<T>>,
) -> Result<T, UpdateError> {
    match timeout(limit, work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
            Err(UpdateError::Truncated)
        }
        Ok(Err(err)) => Err(UpdateError::Network(err.to_string())),
        Err(_) => Err(UpdateError::Network("no contesta".to_string())),
    }
}

/// For a message: it may come from anybody.
fn shorten(text: &str) -> String {
    let host = text.split("://").last().unwrap_or(text);
    let host = host.split(['/', '?', '#']).next().unwrap_or_default();
    host.chars().filter(|c| !c.is_control()).take(80).collect()
}

struct Head {
    status: u16,
    location: Option<String>,
    length: Option<u64>,
    chunked: bool,
    wait: Option<Duration>,
}

impl Head {
    async fn read(stream: &mut Stream) -> Result<Self, UpdateError> {
        let mut left = MAX_HEAD;
        let first = line(stream, &mut left).await?;
        let status = first
            .strip_prefix("HTTP/1.")
            .and_then(|rest| rest.get(2..5));
        let status = status.and_then(|code| code.parse().ok());
        let mut head = Self {
            status: status.ok_or(UpdateError::Protocol("no es HTTP"))?,
            location: None,
            length: None,
            chunked: false,
            wait: None,
        };
        loop {
            let header = line(stream, &mut left).await?;
            if header.is_empty() {
                return Ok(head);
            }
            let (name, value) = header
                .split_once(':')
                .ok_or(UpdateError::Protocol("una cabecera está mal"))?;
            let value = value.trim();
            match name.to_ascii_lowercase().as_str() {
                "location" => head.location = Some(value.to_string()),
                // It could also be a date. GitHub gives seconds.
                "retry-after" => head.wait = value.parse().ok().map(Duration::from_secs),
                "content-length" => {
                    let length = value.bytes().all(|c| c.is_ascii_digit());
                    let length = length.then(|| value.parse().ok()).flatten();
                    let length = length.ok_or(UpdateError::Protocol("el tamaño está mal"))?;
                    if head.length.replace(length).is_some_and(|old| old != length) {
                        return Err(UpdateError::Protocol("hay dos tamaños"));
                    }
                }
                "transfer-encoding" => {
                    if !value.eq_ignore_ascii_case("chunked") {
                        return Err(UpdateError::Protocol("el formato es desconocido"));
                    }
                    head.chunked = true;
                }
                "content-encoding" if !value.eq_ignore_ascii_case("identity") => {
                    return Err(UpdateError::Protocol("llega comprimida"));
                }
                _ => {}
            }
        }
    }
}

async fn line(stream: &mut Stream, left: &mut usize) -> Result<String, UpdateError> {
    let mut bytes = Vec::new();
    // Without the limit, an endless line would fill the memory.
    let mut limited = stream.take(*left as u64);
    let read = in_time(READ_WAIT, limited.read_until(b'\n', &mut bytes)).await?;
    *left -= read;
    if bytes.pop() != Some(b'\n') {
        return Err(if *left == 0 {
            UpdateError::Protocol("la cabecera es demasiado larga")
        } else {
            UpdateError::Truncated
        });
    }
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    String::from_utf8(bytes).map_err(|_| UpdateError::Protocol("una cabecera está mal"))
}

pub(crate) struct Body {
    stream: Stream,
    /// What is left of the answer, or of its current piece.
    left: u64,
    chunked: bool,
    /// The line that ends each piece is still to be read.
    inside: bool,
    done: bool,
    allowed: u64,
    /// The size of the whole answer, if it is known.
    pub length: Option<u64>,
    buffer: Vec<u8>,
}

impl Body {
    fn new(stream: Stream, head: &Head, limit: u64) -> Result<Self, UpdateError> {
        let length = if head.chunked { None } else { head.length };
        if length.is_some_and(|length| length > limit) {
            return Err(UpdateError::TooLarge);
        }
        if length.is_none() && !head.chunked {
            // It could be cut anywhere without anybody noticing.
            return Err(UpdateError::Protocol("no dice su tamaño"));
        }
        Ok(Self {
            stream,
            left: length.unwrap_or(0),
            chunked: head.chunked,
            inside: false,
            done: length == Some(0),
            allowed: limit,
            length,
            buffer: vec![0; BUFFER],
        })
    }

    /// The next bytes. `None` at the end, and never before what was announced has arrived.
    pub async fn chunk(&mut self) -> Result<Option<&[u8]>, UpdateError> {
        if self.chunked && self.left == 0 && !self.done {
            self.next_piece().await?;
        }
        if self.done {
            return Ok(None);
        }
        let wanted = self.left.min(BUFFER as u64) as usize;
        let read = in_time(READ_WAIT, self.stream.read(&mut self.buffer[..wanted])).await?;
        if read == 0 {
            return Err(UpdateError::Truncated);
        }
        self.left -= read as u64;
        self.allowed = self
            .allowed
            .checked_sub(read as u64)
            .ok_or(UpdateError::TooLarge)?;
        self.done = !self.chunked && self.left == 0;
        Ok(Some(&self.buffer[..read]))
    }

    async fn next_piece(&mut self) -> Result<(), UpdateError> {
        let mut left = MAX_HEAD;
        if self.inside && !line(&mut self.stream, &mut left).await?.is_empty() {
            return Err(UpdateError::Protocol("un trozo está mal"));
        }
        let size = line(&mut self.stream, &mut left).await?;
        let size = size.split(';').next().unwrap_or_default().trim();
        let is_hex = !size.is_empty() && size.bytes().all(|c| c.is_ascii_hexdigit());
        let size = is_hex.then(|| u64::from_str_radix(size, 16).ok()).flatten();
        self.left = size.ok_or(UpdateError::Protocol("un trozo está mal"))?;
        self.inside = true;
        // What may come after the last piece is of no interest.
        self.done = self.left == 0;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_https_addresses_are_understood() {
        let url = Url::parse("https://GitHub.com/a/b?c=d#e").unwrap();
        assert_eq!(
            (url.host.as_str(), url.path.as_str()),
            ("github.com", "/a/b?c=d")
        );
        assert_eq!(Url::parse("https://github.com").unwrap().path, "/");
        for bad in [
            "http://github.com/a",
            "https://user@github.com/a",
            "https://github.com:444/a",
            "https://github.com/a b",
            "https://github.com/a\r\nX: y",
            "https:///a",
            "file:///etc/passwd",
            "",
        ] {
            assert_eq!(Url::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn redirects_only_stay_in_github() {
        let from = Url::parse("https://github.com/a").unwrap();
        let goes = |to: &str| from.follow(to).is_some_and(|url| url.is_github());
        assert!(goes("/b"));
        assert!(goes("https://release-assets.githubusercontent.com/x?sig=1"));
        for bad in [
            "https://evil.test/x",
            "https://github.com.evil.test/x",
            "https://evilgithubusercontent.com/x",
            "http://github.com/x",
            "//evil.test/x",
            "b",
            "",
        ] {
            assert!(!goes(bad), "{bad}");
        }
        assert_eq!(shorten("https://evil.test/x\u{7}"), "evil.test");
    }
}
