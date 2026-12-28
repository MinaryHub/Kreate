//! Built-in HTTP/HTTPS client, using the platform's certificate verifier.
//!
//! Replaces spawning external `curl` processes across asset libraries,
//! updater, Ollama, Sketchfab, Objaverse, YouTube captions, and Gradio Space
//! generation — so network features work on minimal Linux installs, Windows
//! sandboxes, and Android without external CLI binaries or console-window
//! overhead, while reusing keep-alive TLS connections.

use std::io::{BufReader, Read, Write};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::Agent;

/// Default User-Agent header identifying Kreate.
pub fn user_agent() -> String {
    format!(
        "Kreate/{} (+https://github.com/MinaryHub/Kreate)",
        crate::version::VERSION
    )
}

fn tls_config() -> TlsConfig {
    TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::PlatformVerifier)
        .build()
}

/// Shared connection-pooled agent for standard API calls (60 s global budget).
pub fn api_agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            .tls_config(tls_config())
            .user_agent(user_agent())
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .into()
    })
}

/// Shared agent for non-throwing HTTP status inspection (e.g. 401/403/429).
pub fn status_agent(timeout: Duration) -> Agent {
    Agent::config_builder()
        .tls_config(tls_config())
        .user_agent(user_agent())
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(timeout))
        .build()
        .into()
}

/// Shared connection-pooled agent for large file downloads (10 min budget).
pub fn download_agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            .tls_config(tls_config())
            .user_agent(user_agent())
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_global(Some(Duration::from_secs(600)))
            .build()
            .into()
    })
}

/// Agent for long-running streaming responses (Gradio SSE).
pub fn stream_agent(connect_timeout: Duration, recv_timeout: Duration) -> Agent {
    Agent::config_builder()
        .tls_config(tls_config())
        .user_agent(user_agent())
        .timeout_connect(Some(connect_timeout))
        .timeout_per_read(Some(recv_timeout))
        .build()
        .into()
}

/// Fetches `url` as UTF-8 text (up to `max_bytes`), returning a clean error message.
pub fn get_text(url: &str, timeout: Duration, max_bytes: u64) -> Result<String, String> {
    let bytes = get_bytes_with_headers(url, &[], timeout, max_bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// One page of a list that comes in several, and where the next is: what
/// its answer says of itself, as `Link: <…>; rel="next"`.
pub fn get_page(
    url: &str,
    timeout: Duration,
    max_bytes: u64,
) -> Result<(String, Option<String>), String> {
    let mut resp = api_agent().get(url);
    resp = resp.config().timeout_global(Some(timeout)).build();
    let mut resp = resp.call().map_err(|e| format_error(url, e))?;
    let link = resp.headers().get("link").and_then(|v| v.to_str().ok());
    let next = link.and_then(next_of);
    let bytes = read_capped(resp.body_mut().as_reader(), max_bytes)?;
    Ok((String::from_utf8_lossy(&bytes).into_owned(), next))
}

/// The address a `Link` header gives the next page.
fn next_of(link: &str) -> Option<String> {
    link.split(',').find_map(|one| {
        let (address, says) = one.split_once('>')?;
        let next = says.split(';').any(|s| s.trim() == "rel=\"next\"");
        next.then(|| Some(address.trim().strip_prefix('<')?.to_string()))?
    })
}

/// Fetches `url` as raw bytes with optional headers and size cap.
pub fn get_bytes_with_headers(
    url: &str,
    headers: &[(&str, &str)],
    timeout: Duration,
    max_bytes: u64,
) -> Result<Vec<u8>, String> {
    let agent: Agent = Agent::config_builder()
        .tls_config(tls_config())
        .user_agent(user_agent())
        .timeout_connect(Some(Duration::from_secs(15).min(timeout)))
        .timeout_global(Some(timeout))
        .build()
        .into();
    let mut req = agent.get(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut resp = req.call().map_err(|e| format_error(url, e))?;
    read_capped(resp.body_mut().as_reader(), max_bytes)
}

/// Fetches `url` returning `(status_code, body_text)` without treating 4xx/5xx as transport errors.
pub fn get_status_and_text(
    url: &str,
    headers: &[(&str, &str)],
    timeout: Duration,
    max_bytes: u64,
) -> Result<(u16, String), String> {
    let agent = status_agent(timeout);
    let mut req = agent.get(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut resp = req.call().map_err(|e| format_error(url, e))?;
    let code = resp.status().as_u16();
    let bytes = read_capped(resp.body_mut().as_reader(), max_bytes)?;
    Ok((code, String::from_utf8_lossy(&bytes).into_owned()))
}

/// Sends a POST request with raw body and optional headers, returning UTF-8 text.
pub fn post_text(
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
    max_bytes: u64,
) -> Result<String, String> {
    let agent: Agent = Agent::config_builder()
        .tls_config(tls_config())
        .user_agent(user_agent())
        .timeout_connect(Some(Duration::from_secs(15).min(timeout)))
        .timeout_global(Some(timeout))
        .build()
        .into();
    let mut req = agent.post(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut resp = req.send(body).map_err(|e| format_error(url, e))?;
    let bytes = read_capped(resp.body_mut().as_reader(), max_bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Sends a POST request returning `(status_code, body_text)` even for 4xx/5xx
/// responses so API clients can parse structured error messages from the body.
pub fn post_text_with_status(
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
    max_bytes: u64,
) -> Result<(u16, String), String> {
    let agent: Agent = Agent::config_builder()
        .tls_config(tls_config())
        .user_agent(user_agent())
        .timeout_connect(Some(Duration::from_secs(15).min(timeout)))
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .into();
    let mut req = agent.post(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut resp = req.send(body).map_err(|e| format_error(url, e))?;
    let code = resp.status().as_u16();
    let bytes = read_capped(resp.body_mut().as_reader(), max_bytes)?;
    Ok((code, String::from_utf8_lossy(&bytes).into_owned()))
}

/// A service's answer, to be read as it is written.
pub struct Reply {
    pub status: u16,
    /// How many seconds a busy service asks to be left alone for.
    pub retry_after: Option<u64>,
    pub body: Box<dyn Read + Send + Sync>,
}

/// Puts a question to a service that writes its answer as it goes. Whatever
/// its status: an error comes with a body that says what is wrong.
///
/// The connection is kept for the next question, which in a task of many
/// steps comes seconds later: a new one costs three trips there and back.
pub fn post_for_stream(
    url: &str,
    headers: &[(&'static str, String)],
    body: &[u8],
) -> Result<Reply, String> {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    let agent = AGENT.get_or_init(|| {
        Agent::config_builder()
            .tls_config(tls_config())
            .user_agent(user_agent())
            .http_status_as_error(false)
            .max_idle_age(Duration::from_secs(60))
            .timeout_connect(Some(Duration::from_secs(20)))
            // Between reads, not for the whole: a long answer is written for
            // longer than any one wait should be, and one thought over can be
            // silent for minutes.
            .timeout_per_read(Some(Duration::from_secs(600)))
            .build()
            .into()
    });
    let mut req = agent.post(url).header("Content-Type", "application/json");
    for (k, v) in headers {
        req = req.header(*k, v);
    }
    let resp = req.send(body).map_err(|e| format_error(url, e))?;
    let status = resp.status().as_u16();
    let retry_after = resp.headers().get("retry-after");
    let retry_after = retry_after.and_then(|v| v.to_str().ok()?.trim().parse().ok());
    let (_, body) = resp.into_parts();
    Ok(Reply {
        status,
        retry_after,
        body: Box::new(body.into_reader()),
    })
}

/// Sends a GET request and returns a streaming buffered reader over the response body.
pub fn get_stream(
    url: &str,
    headers: &[(&str, &str)],
    connect_timeout: Duration,
    read_timeout: Duration,
) -> Result<BufReader<Box<dyn Read + Send + Sync>>, String> {
    let agent = stream_agent(connect_timeout, read_timeout);
    let mut req = agent.get(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = req.call().map_err(|e| format_error(url, e))?;
    let (_, body) = resp.into_parts();
    Ok(BufReader::new(Box::new(body.into_reader())))
}

/// Uploads a single file as `multipart/form-data` under field `field_name`.
pub fn post_multipart_file(
    url: &str,
    headers: &[(&str, &str)],
    field_name: &str,
    path: &Path,
    timeout: Duration,
    max_bytes: u64,
) -> Result<String, String> {
    let file_bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().replace(['"', '\r', '\n'], "_"))
        .unwrap_or_else(|| "upload.bin".into());
    let boundary = format!(
        "----KreateBoundary{:016x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x517cc1b727220a95)
    );
    let mut payload = Vec::with_capacity(file_bytes.len() + 256);
    let _ = write!(
        payload,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{field_name}\"; filename=\"{file_name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    );
    payload.extend_from_slice(&file_bytes);
    let _ = write!(payload, "\r\n--{boundary}--\r\n");

    let content_type = format!("multipart/form-data; boundary={boundary}");
    let mut all_headers: Vec<(&str, &str)> = headers.to_vec();
    all_headers.push(("Content-Type", &content_type));
    post_text(url, &all_headers, &payload, timeout, max_bytes)
}

/// Streams `url` atomically into `dest` via a `.part` sibling file, enforcing `max_bytes`.
pub fn download_to_file(url: &str, dest: &Path, max_bytes: u64) -> Result<(), String> {
    download_to_file_with_headers(url, &[], dest, max_bytes)
}

/// Streams `url` with custom headers atomically into `dest` via a `.part` sibling file.
pub fn download_to_file_with_headers(
    url: &str,
    headers: &[(&str, &str)],
    dest: &Path,
    max_bytes: u64,
) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    static PART_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = PART_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut partial_name = dest
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("download"))
        .to_os_string();
    partial_name.push(format!(".{}.{}.part", std::process::id(), seq));
    let partial = dest.with_file_name(partial_name);
    let write_res = (|| -> Result<(), String> {
        let mut req = download_agent().get(url);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let mut resp = req.call().map_err(|e| format_error(url, e))?;
        let mut out = std::fs::File::create(&partial)
            .map_err(|e| format!("creating {}: {e}", partial.display()))?;
        let mut limited = resp.body_mut().as_reader().take(max_bytes + 1);
        let written =
            std::io::copy(&mut limited, &mut out).map_err(|e| format!("downloading {url}: {e}"))?;
        if written > max_bytes {
            return Err(format!("response from {url} exceeded {max_bytes} bytes"));
        }
        out.flush()
            .map_err(|e| format!("flushing {}: {e}", partial.display()))
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    std::fs::rename(&partial, dest).map_err(|e| {
        let _ = std::fs::remove_file(&partial);
        format!("finalizing {}: {e}", dest.display())
    })
}

/// Fetches a file of `size` bytes into `dest`, however long that takes, going
/// on from what an earlier try left there. `heard` is told how much of it is
/// there as it comes, and ends it by saying false: what is there stays.
pub fn fetch_large(
    url: &str,
    dest: &Path,
    size: u64,
    heard: &mut dyn FnMut(u64) -> bool,
) -> Result<(), String> {
    let mut there = std::fs::metadata(dest).map_or(0, |m| m.len());
    if there == size {
        return Ok(());
    }
    if there > size {
        there = 0;
    }
    static AGENT: OnceLock<Agent> = OnceLock::new();
    let agent = AGENT.get_or_init(|| {
        // Between reads, not for the whole: a slow line is no broken one.
        stream_agent(Duration::from_secs(20), Duration::from_secs(60))
    });
    // As it is: a squeezed one has no middle to go on from.
    let mut req = agent.get(url).header("Accept-Encoding", "identity");
    if there > 0 {
        req = req.header("Range", format!("bytes={there}-"));
    }
    let resp = req.call().map_err(|e| format_error(url, e))?;
    // Whoever does not know how to go on sends all of it again.
    if resp.status().as_u16() != 206 {
        there = 0;
    }
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(there > 0)
        .write(true)
        .truncate(there == 0)
        .open(dest)
        .map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
    let (_, body) = resp.into_parts();
    let mut body = body.into_reader();
    let mut piece = vec![0; 256 * 1024];
    loop {
        let n = match body.read(&mut piece) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("downloading {url}: {e}")),
        };
        if n == 0 {
            break;
        }
        there += n as u64;
        if there > size {
            return Err(format!("{url} is longer than it should be"));
        }
        out.write_all(&piece[..n])
            .map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
        if !heard(there) {
            return Err("stopped".into());
        }
    }
    if there < size {
        return Err(format!("{url} ended early"));
    }
    Ok(())
}

fn read_capped(reader: impl Read, max_bytes: u64) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    reader
        .take(max_bytes + 1)
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    if out.len() as u64 > max_bytes {
        return Err(format!("response exceeded {max_bytes} bytes"));
    }
    Ok(out)
}

fn format_error(url: &str, err: ureq::Error) -> String {
    match err {
        ureq::Error::StatusCode(code) => format!("HTTP {code} fetching {url}"),
        other => format!("could not fetch {url}: {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_says_where_its_next_page_is() {
        let two = r#"<https://a.example/list?at=0>; rel="first", <https://a.example/list?at=2>; rel="next""#;
        assert_eq!(next_of(two).as_deref(), Some("https://a.example/list?at=2"));
        assert_eq!(next_of(r#"<https://a.example/list>; rel="prev""#), None);
        assert_eq!(next_of("nothing of the kind"), None);
    }
}
