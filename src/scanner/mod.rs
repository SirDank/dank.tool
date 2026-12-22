pub mod db;
pub mod geoip;
pub mod ipgen;
pub mod protocol;
mod targets;

use anyhow::Result;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::sync::{Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

use crate::scanner::db::ServerDb;
use geoip::{GeoIp, enrich_ipwhois};
use protocol::{
    Edition, McServer, build_raknet_ping, parse_raknet_pong, ping_java, probe_nethernet,
};

#[derive(Debug, Clone)]
pub struct ScanConfig {
    pub edition: Edition,
    pub targeted: bool,
    pub count: usize,
    pub concurrency: usize,
    pub use_geoip: bool,
    pub data_dir: PathBuf,
}

#[derive(Debug, Clone)]
pub struct ScanProgress {
    pub total: usize,
    pub scanned: usize,
    pub found: usize,
    pub pps: f64,
}

pub enum ScanEvent {
    Progress(ScanProgress),
    Found(Box<McServer>),
    Done(ScanProgress),
}

/// Runs a pure-`tokio` Java or Bedrock scan with optional DB-IP Lite GeoIP enrichment and SQLite persistence.
pub async fn run_scan(
    cfg: ScanConfig,
    client: reqwest::Client,
    cancel: CancellationToken,
    tx: mpsc::Sender<ScanEvent>,
) -> Result<()> {
    let port = match cfg.edition {
        Edition::Java => 25565,
        Edition::Bedrock => 19132,
    };
    let ips = ipgen::generate_batch(cfg.count, cfg.targeted);
    let total = ips.len();
    let scanned = Arc::new(AtomicU64::new(0));
    let found = Arc::new(AtomicU64::new(0));
    let started = Instant::now();
    let geo = Arc::new(GeoIp::open_dir(&cfg.data_dir));
    let db_path = cfg.data_dir.join("minecraft_servers.db");

    let (db_tx, mut db_rx) = mpsc::channel::<McServer>(512);
    let db_task = tokio::task::spawn_blocking(move || -> Result<()> {
        let mut db = ServerDb::open(&db_path)?;
        let mut batch = Vec::with_capacity(250);
        while let Some(srv) = db_rx.blocking_recv() {
            batch.push(srv);
            if batch.len() >= 250 {
                db.batch_upsert(&batch)?;
                batch.clear();
            }
        }
        if !batch.is_empty() {
            db.batch_upsert(&batch)?;
        }
        db.checkpoint();
        Ok(())
    });

    match cfg.edition {
        Edition::Java => {
            let sem = Arc::new(Semaphore::new(cfg.concurrency.clamp(1, 2000)));
            let mut handles = Vec::with_capacity(total.min(4096));
            for ip in ips {
                if cancel.is_cancelled() {
                    break;
                }
                let Ok(permit) = sem.clone().acquire_owned().await else {
                    break;
                };
                let (client_c, geo_c, scanned_c, found_c, tx_c, db_tx_c, cancel_c) = (
                    client.clone(),
                    geo.clone(),
                    scanned.clone(),
                    found.clone(),
                    tx.clone(),
                    db_tx.clone(),
                    cancel.clone(),
                );
                let use_geoip = cfg.use_geoip;
                handles.push(tokio::spawn(async move {
                    let _permit = permit;
                    if cancel_c.is_cancelled() {
                        return;
                    }
                    if let Some(mut srv) = ping_java(
                        ip,
                        port,
                        Duration::from_millis(1500),
                        Duration::from_millis(3000),
                    )
                    .await
                    {
                        enrich_server(&client_c, &geo_c, &mut srv, use_geoip).await;
                        sync_to_community(&client_c, &srv);
                        found_c.fetch_add(1, Ordering::Relaxed);
                        let _ = db_tx_c.try_send(srv.clone());
                        let _ = tx_c.try_send(ScanEvent::Found(Box::new(srv)));
                    }
                    let sc = scanned_c.fetch_add(1, Ordering::Relaxed) + 1;
                    if sc.is_multiple_of(25) || sc as usize == total {
                        let elapsed = started.elapsed().as_secs_f64().max(0.001);
                        let _ = tx_c.try_send(ScanEvent::Progress(ScanProgress {
                            total,
                            scanned: sc as usize,
                            found: found_c.load(Ordering::Relaxed) as usize,
                            pps: sc as f64 / elapsed,
                        }));
                    }
                }));
                if handles.len() >= 4096 {
                    for h in handles.drain(..) {
                        let _ = h.await;
                    }
                }
            }
            for h in handles {
                let _ = h.await;
            }
        }
        Edition::Bedrock => {
            // Shared UDP socket + NetherNet plaintext HTTP fallback (NOT gated on 33B pong).
            let std_sock = std::net::UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0))?;
            std_sock.set_nonblocking(true)?;
            let sock_ref = socket2::SockRef::from(&std_sock);
            let _ = sock_ref.set_recv_buffer_size(4 * 1024 * 1024);
            #[cfg(windows)]
            protocol::disable_udp_resets(&std_sock);
            let sock = Arc::new(UdpSocket::from_std(std_sock)?);

            let sock_rx = sock.clone();
            let cancel_rx = cancel.clone();
            let (found_rx, geo_rx, tx_rx, db_rx_tx, client_rx) = (
                found.clone(),
                geo.clone(),
                tx.clone(),
                db_tx.clone(),
                client.clone(),
            );
            let use_geoip = cfg.use_geoip;
            let epoch = started;

            let recv_task = tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                loop {
                    tokio::select! {
                        _ = cancel_rx.cancelled() => break,
                        res = sock_rx.recv_from(&mut buf) => {
                            match res {
                                Ok((n, SocketAddr::V4(src))) => {
                                    let now_ms = epoch.elapsed().as_millis() as u64;
                                    if let Some(mut srv) = parse_raknet_pong(&src.ip().to_string(), src.port(), &buf[..n], now_ms) {
                                        enrich_server(&client_rx, &geo_rx, &mut srv, use_geoip).await;
                                        sync_to_community(&client_rx, &srv);
                                        found_rx.fetch_add(1, Ordering::Relaxed);
                                        let _ = db_rx_tx.try_send(srv.clone());
                                        let _ = tx_rx.try_send(ScanEvent::Found(Box::new(srv)));
                                    }
                                }
                                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => continue,
                                Ok((_, SocketAddr::V6(_))) | Err(_) => continue,
                            }
                        }
                    }
                }
            });

            // Enforce >= 1s per-IP RakNet interval (RakLib bans >200 pkt/tick).
            let mut last_ping: HashMap<Ipv4Addr, Instant> = HashMap::new();
            let sem = Arc::new(Semaphore::new(cfg.concurrency.clamp(1, 512)));
            let mut nn_handles = Vec::new();
            let guid = rand::random::<u64>();

            for (i, ip) in ips.into_iter().enumerate() {
                if cancel.is_cancelled() {
                    break;
                }
                if let Some(prev) = last_ping.get(&ip)
                    && prev.elapsed() < Duration::from_secs(1)
                {
                    tokio::time::sleep(Duration::from_secs(1) - prev.elapsed()).await;
                }
                last_ping.insert(ip, Instant::now());
                let pkt = build_raknet_ping(epoch.elapsed().as_millis() as u64, guid);
                let _ = sock.send_to(&pkt, SocketAddrV4::new(ip, port)).await;

                // Always probe NetherNet plaintext HTTP /v1/join in parallel.
                if let Ok(permit) = sem.clone().acquire_owned().await {
                    let (client_c, geo_c, found_c, tx_c, db_tx_c, cancel_c) = (
                        client.clone(),
                        geo.clone(),
                        found.clone(),
                        tx.clone(),
                        db_tx.clone(),
                        cancel.clone(),
                    );
                    let use_geoip = cfg.use_geoip;
                    nn_handles.push(tokio::spawn(async move {
                        let _permit = permit;
                        if cancel_c.is_cancelled() {
                            return;
                        }
                        if let Some(mut srv) = probe_nethernet(&client_c, ip, port).await {
                            enrich_server(&client_c, &geo_c, &mut srv, use_geoip).await;
                            sync_to_community(&client_c, &srv);
                            found_c.fetch_add(1, Ordering::Relaxed);
                            let _ = db_tx_c.try_send(srv.clone());
                            let _ = tx_c.try_send(ScanEvent::Found(Box::new(srv)));
                        }
                    }));
                    if nn_handles.len() >= 1024 {
                        for h in nn_handles.drain(..) {
                            let _ = h.await;
                        }
                    }
                }

                let sc = scanned.fetch_add(1, Ordering::Relaxed) + 1;
                if sc.is_multiple_of(25) || i + 1 == total {
                    let elapsed = started.elapsed().as_secs_f64().max(0.001);
                    let _ = tx.try_send(ScanEvent::Progress(ScanProgress {
                        total,
                        scanned: sc as usize,
                        found: found.load(Ordering::Relaxed) as usize,
                        pps: sc as f64 / elapsed,
                    }));
                }
                tokio::time::sleep(Duration::from_micros(500)).await; // ~2,000 PPS cap
            }
            for h in nn_handles {
                let _ = h.await;
            }
            tokio::time::sleep(Duration::from_millis(1200)).await;
            cancel.cancel();
            let _ = recv_task.await;
        }
    }

    drop(db_tx);
    let _ = db_task.await;

    let elapsed = started.elapsed().as_secs_f64().max(0.001);
    let sc = scanned.load(Ordering::Relaxed) as usize;
    let _ = tx
        .send(ScanEvent::Done(ScanProgress {
            total,
            scanned: sc,
            found: found.load(Ordering::Relaxed) as usize,
            pps: sc as f64 / elapsed,
        }))
        .await;
    Ok(())
}

async fn enrich_server(client: &reqwest::Client, geo: &GeoIp, srv: &mut McServer, use_geoip: bool) {
    if !use_geoip {
        return;
    }
    if let Ok(ip) = srv.ip.parse::<IpAddr>() {
        let info = geo.lookup(ip);
        srv.country = info.country.or(srv.country.take());
        srv.org = info.org.or(srv.org.take());
    }
    let full = enrich_ipwhois(client, &srv.ip).await;
    srv.country = full.country.or(srv.country.take());
    srv.city = full.city.or(srv.city.take());
    srv.org = full.org.or(srv.org.take());
    srv.domain = full.domain.or(srv.domain.take());
}

fn sync_to_community(client: &reqwest::Client, srv: &McServer) {
    let client = client.clone();
    let url = format!(
        "https://dankware.alwaysdata.net/minecraft/{}-server-list",
        srv.edition.as_str()
    );
    let payload = serde_json::json!({
        "server_ip": srv.ip,
        "city": srv.city.as_deref().unwrap_or(""),
        "org": srv.org.as_deref().unwrap_or(""),
        "domain": srv.domain.as_deref().unwrap_or(""),
    });
    tokio::spawn(async move {
        let _ = tokio::time::timeout(
            Duration::from_secs(4),
            client.post(&url).json(&payload).send(),
        )
        .await;
    });
}
