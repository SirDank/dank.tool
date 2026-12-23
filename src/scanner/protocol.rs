use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub const MAX_SLP_BYTES: usize = 1024 * 1024;
pub const MAX_NETHERNET_BYTES: usize = 64 * 1024;
pub const JAVA_PROTO_CURRENT: i32 = 779; // 26.4.1
pub const JAVA_PROTO_LEGACY: i32 = 47; // 1.8 fallback
pub const RAKNET_MAGIC: [u8; 16] = [
    0x00, 0xff, 0xff, 0x00, 0xfe, 0xfe, 0xfe, 0xfe, 0xfd, 0xfd, 0xfd, 0xfd, 0x12, 0x34, 0x56, 0x78,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edition {
    Java,
    Bedrock,
}

impl Edition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Java => "java",
            Self::Bedrock => "bedrock",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McServer {
    pub ip: String,
    pub port: u16,
    pub edition: Edition,
    pub version: String,
    pub players_online: i64,
    pub players_max: i64,
    pub latency_ms: i64,
    pub motd: String,
    pub gamemode: Option<String>,
    pub map_name: Option<String>,
    pub country: Option<String>,
    pub city: Option<String>,
    pub org: Option<String>,
    pub domain: Option<String>,
    pub discovered_at: i64,
}

/// Strips legacy Minecraft `§` codes, ANSI CSI/OSC escape sequences, and C0/C1 control chars.
pub fn strip_motd(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '§' {
            let _ = chars.next();
            continue;
        }
        if c == '\x1b' {
            match chars.peek() {
                Some('[') => {
                    let _ = chars.next();
                    for n in chars.by_ref() {
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    let _ = chars.next();
                    while let Some(n) = chars.next() {
                        if n == '\x07' {
                            break;
                        }
                        if n == '\x1b' && chars.peek() == Some(&'\\') {
                            let _ = chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        if c == '\n' || c == '\r' || c == '\t' {
            out.push(' ');
            continue;
        }
        if !c.is_control() {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn encode_varint(value: i32, out: &mut Vec<u8>) {
    let mut v = value as u32;
    loop {
        let mut temp = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            temp |= 0x80;
        }
        out.push(temp);
        if v == 0 {
            break;
        }
    }
}

pub fn decode_varint(buf: &[u8]) -> Result<(i32, usize)> {
    let mut num_read = 0usize;
    let mut result = 0u32;
    for &b in buf {
        if num_read >= 5 {
            bail!("VarInt too large");
        }
        result |= u32::from(b & 0x7f) << (7 * num_read);
        num_read += 1;
        if (b & 0x80) == 0 {
            return Ok((result as i32, num_read));
        }
    }
    bail!("truncated VarInt")
}

pub fn build_java_handshake_and_status(host: &str, port: u16, proto: i32) -> Vec<u8> {
    let mut len_buf = [0u8; 5];
    let varint_len = |v: i32, tmp: &mut [u8; 5]| -> usize {
        let mut x = v as u32;
        let mut n = 0;
        loop {
            let mut b = (x & 0x7f) as u8;
            x >>= 7;
            if x != 0 {
                b |= 0x80;
            }
            tmp[n] = b;
            n += 1;
            if x == 0 {
                break n;
            }
        }
    };
    let body_len = varint_len(0x00, &mut len_buf)
        + varint_len(proto, &mut len_buf)
        + varint_len(host.len() as i32, &mut len_buf)
        + host.len()
        + 2
        + varint_len(1, &mut len_buf);
    let prefix_len = varint_len(body_len as i32, &mut len_buf);
    let mut frame = Vec::with_capacity(prefix_len + body_len + 2);
    frame.extend_from_slice(&len_buf[..prefix_len]);
    encode_varint(0x00, &mut frame); // Handshake
    encode_varint(proto, &mut frame);
    encode_varint(host.len() as i32, &mut frame);
    frame.extend_from_slice(host.as_bytes());
    frame.extend_from_slice(&port.to_be_bytes());
    encode_varint(1, &mut frame); // Next state: status
    frame.extend_from_slice(&[0x01, 0x00]); // Status request
    frame
}

fn flatten_description(val: &Value, depth: u8, out: &mut String) {
    if depth > 16 || out.len() > 4096 {
        return;
    }
    match val {
        Value::String(s) => out.push_str(s),
        Value::Array(arr) => {
            for item in arr {
                flatten_description(item, depth + 1, out);
            }
        }
        Value::Object(map) => {
            if let Some(t) = map.get("text").and_then(Value::as_str) {
                out.push_str(t);
            } else if let Some(tr) = map.get("translate").and_then(Value::as_str) {
                out.push_str(tr);
            }
            if let Some(extra) = map.get("extra").and_then(Value::as_array) {
                for item in extra {
                    flatten_description(item, depth + 1, out);
                }
            }
        }
        _ => {}
    }
}

pub fn parse_java_json(ip: &str, port: u16, json_str: &str, latency_ms: i64) -> Option<McServer> {
    let data: Value = serde_json::from_str(json_str).ok()?;
    if !data.is_object() {
        return None;
    }
    let version = data.get("version")?.get("name")?.as_str()?.to_string();
    let players = data.get("players")?;
    let online = players.get("online")?.as_i64().unwrap_or(0);
    let max = players.get("max")?.as_i64().unwrap_or(0);
    let mut motd_raw = String::new();
    if let Some(desc) = data.get("description") {
        flatten_description(desc, 0, &mut motd_raw);
    }
    Some(McServer {
        ip: ip.into(),
        port,
        edition: Edition::Java,
        version: strip_motd(&version),
        players_online: online,
        players_max: max,
        latency_ms,
        motd: strip_motd(&motd_raw),
        gamemode: None,
        map_name: None,
        country: None,
        city: None,
        org: None,
        domain: None,
        discovered_at: chrono::Utc::now().timestamp_millis(),
    })
}

enum JavaProbeOutcome {
    Found(Box<McServer>),
    ConnectFailed,
    ProtocolFailed,
}

async fn ping_java_once(
    ip: Ipv4Addr,
    port: u16,
    proto: i32,
    connect_timeout: Duration,
    read_timeout: Duration,
) -> JavaProbeOutcome {
    let start = Instant::now();
    let addr = SocketAddrV4::new(ip, port);
    let mut stream = match tokio::time::timeout(connect_timeout, TcpStream::connect(addr)).await {
        Ok(Ok(s)) => s,
        _ => return JavaProbeOutcome::ConnectFailed,
    };
    let _ = stream.set_nodelay(true);
    let sock_ref = socket2::SockRef::from(&stream);
    let _ = sock_ref.set_linger(Some(Duration::ZERO));

    let ip_str = ip.to_string();
    let req = build_java_handshake_and_status(&ip_str, port, proto);
    match tokio::time::timeout(read_timeout, stream.write_all(&req)).await {
        Ok(Ok(())) => {}
        _ => return JavaProbeOutcome::ConnectFailed,
    }

    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
    loop {
        if buf.len() > MAX_SLP_BYTES {
            return JavaProbeOutcome::ProtocolFailed;
        }
        let n = match tokio::time::timeout(read_timeout, stream.read(&mut chunk)).await {
            Ok(Ok(n)) if n > 0 => n,
            _ => return JavaProbeOutcome::ProtocolFailed,
        };
        buf.extend_from_slice(&chunk[..n]);
        if let Ok((pkt_len, len_off)) = decode_varint(&buf) {
            if pkt_len <= 0 || pkt_len as usize > MAX_SLP_BYTES {
                return JavaProbeOutcome::ProtocolFailed;
            }
            let Some(pkt_end) = len_off.checked_add(pkt_len as usize) else {
                return JavaProbeOutcome::ProtocolFailed;
            };
            if buf.len() >= pkt_end {
                let Ok((pkt_id, id_off)) = decode_varint(&buf[len_off..]) else {
                    return JavaProbeOutcome::ProtocolFailed;
                };
                if pkt_id != 0x00 {
                    return JavaProbeOutcome::ProtocolFailed;
                }
                let Some(json_start) = len_off.checked_add(id_off) else {
                    return JavaProbeOutcome::ProtocolFailed;
                };
                let Ok((json_len, jlen_off)) = decode_varint(&buf[json_start..]) else {
                    return JavaProbeOutcome::ProtocolFailed;
                };
                if json_len < 0 || json_len as usize > MAX_SLP_BYTES {
                    return JavaProbeOutcome::ProtocolFailed;
                }
                let Some(s) = json_start.checked_add(jlen_off) else {
                    return JavaProbeOutcome::ProtocolFailed;
                };
                let Some(e) = s.checked_add(json_len as usize) else {
                    return JavaProbeOutcome::ProtocolFailed;
                };
                if e > buf.len() {
                    return JavaProbeOutcome::ProtocolFailed;
                }
                let Ok(json_str) = std::str::from_utf8(&buf[s..e]) else {
                    return JavaProbeOutcome::ProtocolFailed;
                };
                return match parse_java_json(
                    &ip_str,
                    port,
                    json_str,
                    start.elapsed().as_millis() as i64,
                ) {
                    Some(srv) => JavaProbeOutcome::Found(Box::new(srv)),
                    None => JavaProbeOutcome::ProtocolFailed,
                };
            }
        }
    }
}

/// Single-connect Java SLP probe sending protocol 779 (26.4.1), falling back to 47 on protocol failure.
/// Skips the legacy fallback if the initial TCP connect failed or timed out.
pub async fn ping_java(
    ip: Ipv4Addr,
    port: u16,
    connect_timeout: Duration,
    read_timeout: Duration,
) -> Option<McServer> {
    match ping_java_once(ip, port, JAVA_PROTO_CURRENT, connect_timeout, read_timeout).await {
        JavaProbeOutcome::Found(s) => Some(*s),
        JavaProbeOutcome::ConnectFailed => None,
        JavaProbeOutcome::ProtocolFailed => {
            match ping_java_once(ip, port, JAVA_PROTO_LEGACY, connect_timeout, read_timeout).await {
                JavaProbeOutcome::Found(s) => Some(*s),
                _ => None,
            }
        }
    }
}

/// Builds a 33-byte BIG-endian RakNet Unconnected Ping (`0x01`).
pub fn build_raknet_ping(elapsed_ms: u64, client_guid: u64) -> [u8; 33] {
    let mut pkt = [0u8; 33];
    pkt[0] = 0x01;
    pkt[1..9].copy_from_slice(&elapsed_ms.to_be_bytes());
    pkt[9..25].copy_from_slice(&RAKNET_MAGIC);
    pkt[25..33].copy_from_slice(&client_guid.to_be_bytes());
    pkt
}

/// Parses a BIG-endian RakNet Unconnected Pong (`0x1C`).
/// Tolerates length-less 33-byte CloudburstMC null-advertisement pongs; checks magic & field 9 == 1.
pub fn parse_raknet_pong(ip: &str, port: u16, buf: &[u8], now_ms: u64) -> Option<McServer> {
    if buf.len() < 33 || buf[0] != 0x1c || buf[17..33] != RAKNET_MAGIC {
        return None;
    }
    let echoed_ms = u64::from_be_bytes(buf[1..9].try_into().ok()?);
    let latency = now_ms.saturating_sub(echoed_ms) as i64;

    if buf.len() == 33 {
        return Some(McServer {
            ip: ip.into(),
            port,
            edition: Edition::Bedrock,
            version: "unknown".into(),
            players_online: 0,
            players_max: 0,
            latency_ms: latency,
            motd: String::new(),
            gamemode: None,
            map_name: None,
            country: None,
            city: None,
            org: None,
            domain: None,
            discovered_at: chrono::Utc::now().timestamp_millis(),
        });
    }
    if buf.len() < 35 {
        return None;
    }
    let str_len = u16::from_be_bytes(buf[33..35].try_into().ok()?) as usize;
    if buf.len() < 35 + str_len {
        return None;
    }
    let payload = std::str::from_utf8(&buf[35..35 + str_len]).ok()?;
    let parts: Vec<&str> = payload.split(';').collect();
    if parts.is_empty() || !(parts[0] == "MCPE" || parts[0] == "MCEE") {
        return None;
    }
    // Round-2 spec: require field 9 == "1" when present to filter spoofed/invalid replies.
    if parts.len() > 9 && !parts[9].is_empty() && parts[9] != "1" {
        return None;
    }
    Some(McServer {
        ip: ip.into(),
        port,
        edition: Edition::Bedrock,
        version: strip_motd(parts.get(3).copied().unwrap_or("unknown")),
        players_online: parts.get(4).and_then(|s| s.parse().ok()).unwrap_or(0),
        players_max: parts.get(5).and_then(|s| s.parse().ok()).unwrap_or(0),
        latency_ms: latency,
        motd: strip_motd(parts.get(1).copied().unwrap_or("")),
        map_name: parts.get(7).map(|s| strip_motd(s)),
        gamemode: parts.get(8).map(|s| strip_motd(s)),
        country: None,
        city: None,
        org: None,
        domain: None,
        discovered_at: chrono::Utc::now().timestamp_millis(),
    })
}

/// Probes Bedrock 26.50+/26.71.1+ NetherNet TCP `GET http://<ip>:<port>/v1/join` (plaintext HTTP).
pub async fn probe_nethernet(
    client: &reqwest::Client,
    ip: Ipv4Addr,
    port: u16,
) -> Option<McServer> {
    let start = Instant::now();
    let url = format!("http://{ip}:{port}/v1/join");
    let mut resp = tokio::time::timeout(Duration::from_millis(1500), client.get(&url).send())
        .await
        .ok()?
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if resp
        .content_length()
        .is_some_and(|l| l > MAX_NETHERNET_BYTES as u64)
    {
        return None;
    }
    let mut raw = Vec::with_capacity(1024);
    let read_fut = async {
        while let Some(chunk) = resp.chunk().await.ok()? {
            if raw.len().saturating_add(chunk.len()) > MAX_NETHERNET_BYTES {
                return None;
            }
            raw.extend_from_slice(&chunk);
        }
        Some(())
    };
    tokio::time::timeout(Duration::from_millis(1500), read_fut)
        .await
        .ok()??;
    let body = std::str::from_utf8(&raw).ok()?;
    if body.trim().is_empty() {
        return None; // HTTP 200 Content-Length: 0 ("Waiting for Minecraft services...")
    }
    let data: Value = serde_json::from_str(body).ok()?;
    if !data.is_object() {
        return None;
    }
    let motd = data.get("name").and_then(Value::as_str).unwrap_or("");
    let version = data
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    Some(McServer {
        ip: ip.to_string(),
        port,
        edition: Edition::Bedrock,
        version: strip_motd(version),
        players_online: data.get("players").and_then(Value::as_i64).unwrap_or(0),
        players_max: data.get("maxPlayers").and_then(Value::as_i64).unwrap_or(0),
        latency_ms: start.elapsed().as_millis() as i64,
        motd: strip_motd(motd),
        map_name: data.get("level").and_then(Value::as_str).map(strip_motd),
        gamemode: data.get("gameType").map(|v| match v {
            Value::String(s) => strip_motd(s),
            other => other.to_string(),
        }),
        country: None,
        city: None,
        org: None,
        domain: None,
        discovered_at: chrono::Utc::now().timestamp_millis(),
    })
}

/// Disables both `SIO_UDP_CONNRESET` (0x9800000C) and `SIO_UDP_NETRESET` (0x9800000F)
/// on a shared Windows UDP socket using a 4-byte `BOOL = 0` via `WSAIoctl`.
#[cfg(windows)]
pub fn disable_udp_resets(sock: &std::net::UdpSocket) {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{SIO_UDP_CONNRESET, WSAIoctl};
    const SIO_UDP_NETRESET: u32 = 0x9800_000F;

    for ioctl in [SIO_UDP_CONNRESET, SIO_UDP_NETRESET] {
        let mut enable: i32 = 0;
        let mut bytes_returned: u32 = 0;
        // SAFETY: `sock` is a valid live UDP socket and `enable` / `bytes_returned` point to valid 4-byte stack locals.
        unsafe {
            let _ = WSAIoctl(
                sock.as_raw_socket() as usize,
                ioctl,
                (&mut enable as *mut i32).cast(),
                std::mem::size_of::<i32>() as u32,
                std::ptr::null_mut(),
                0,
                &mut bytes_returned,
                std::ptr::null_mut(),
                None,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varint_round_trip_and_overflow_guard() {
        for v in [0, 1, 47, 127, 128, 779, 65535, -1] {
            let mut b = Vec::new();
            encode_varint(v, &mut b);
            let (out, n) = decode_varint(&b).unwrap();
            assert_eq!(out, v);
            assert_eq!(n, b.len());
        }
        assert!(decode_varint(&[0x80; 6]).is_err());
        assert!(decode_varint(&[0x80]).is_err());
    }

    #[test]
    fn motd_strips_section_ansi_osc_and_controls() {
        let hostile = "§aHello \x1b[31mRed\x1b[0m \x1b]52;c;ZXZpbA==\x07\x00World\nLine2";
        assert_eq!(strip_motd(hostile), "Hello Red World Line2");
    }

    #[test]
    fn raknet_pong_valid_33b_and_field9_guard() {
        let mut pong = Vec::from([0x1c]);
        pong.extend_from_slice(&100u64.to_be_bytes());
        pong.extend_from_slice(&999u64.to_be_bytes());
        pong.extend_from_slice(&RAKNET_MAGIC);

        // 33-byte CloudburstMC null-ad tolerance.
        let s33 = parse_raknet_pong("1.2.3.4", 19132, &pong, 145).unwrap();
        assert_eq!(s33.latency_ms, 45);

        // Full MCPE payload with field 9 == "1".
        let ad = "MCPE;Test Server;776;1.21.60;5;20;999;BedrockWorld;Survival;1;19132;19133;";
        pong.extend_from_slice(&(ad.len() as u16).to_be_bytes());
        pong.extend_from_slice(ad.as_bytes());
        let s = parse_raknet_pong("1.2.3.4", 19132, &pong, 130).unwrap();
        assert_eq!(s.motd, "Test Server");
        assert_eq!(s.players_online, 5);
        assert_eq!(s.latency_ms, 30);

        // Reject bad field 9.
        let mut bad = pong[..33].to_vec();
        let bad_ad = "MCPE;Bad;776;1.21.60;5;20;999;W;S;2;19132;19133;";
        bad.extend_from_slice(&(bad_ad.len() as u16).to_be_bytes());
        bad.extend_from_slice(bad_ad.as_bytes());
        assert!(parse_raknet_pong("1.2.3.4", 19132, &bad, 130).is_none());
    }

    #[tokio::test]
    async fn java_slp_loopback_mock() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut junk = [0u8; 256];
            let _ = sock.read(&mut junk).await;
            let json = r#"{"version":{"name":"26.4.1","protocol":779},"players":{"online":7,"max":20},"description":{"text":"§bMock ","extra":[{"text":"Server"}]}}"#;
            let mut payload = Vec::new();
            encode_varint(0x00, &mut payload);
            encode_varint(json.len() as i32, &mut payload);
            payload.extend_from_slice(json.as_bytes());
            let mut frame = Vec::new();
            encode_varint(payload.len() as i32, &mut frame);
            frame.extend_from_slice(&payload);
            let _ = sock.write_all(&frame).await;
        });

        let server = ping_java(
            Ipv4Addr::LOCALHOST,
            port,
            Duration::from_secs(2),
            Duration::from_secs(2),
        )
        .await
        .expect("mock Java server should respond");
        assert_eq!(server.version, "26.4.1");
        assert_eq!(server.players_online, 7);
        assert_eq!(server.motd, "Mock Server");
    }
}
