//! Lightweight zero-dependency RFC 6762 mDNS responder (`projector-screen.local` + `_http._tcp.local`).

use crate::config::DEFAULT_HOSTNAME;
use crate::lock::MutexExt;
use crate::web::SharedState;
use log::{info, warn};
use screen_core::mdns::{
    build_a_response, build_service_response, match_query, MdnsMatch, DEFAULT_MDNS_TTL,
    MDNS_MULTICAST_V4, MDNS_PORT,
};
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub fn spawn_mdns_responder(state: Arc<SharedState>) {
    let _ = std::thread::Builder::new()
        .name("mdns".into())
        .stack_size(4096)
        .spawn(move || run_mdns_loop(state));
}

fn current_sta_ip(state: &SharedState) -> Option<Ipv4Addr> {
    if state.ap_mode.load(Ordering::Relaxed) || !state.wifi_up.load(Ordering::Relaxed) {
        return None;
    }
    let ip_str = state.ip_str.lock_ok().clone();
    let ip: Ipv4Addr = ip_str.parse().ok()?;
    if ip.is_unspecified() {
        None
    } else {
        Some(ip)
    }
}

fn run_mdns_loop(state: Arc<SharedState>) {
    let sock = match UdpSocket::bind(("0.0.0.0", MDNS_PORT)) {
        Ok(s) => s,
        Err(e) => {
            warn!("mDNS bind UDP :5353 failed (non-fatal): {e}");
            return;
        }
    };
    let mcast_ip = Ipv4Addr::from(MDNS_MULTICAST_V4);
    let mcast_dest = SocketAddrV4::new(mcast_ip, MDNS_PORT);
    if let Err(e) = sock.join_multicast_v4(&mcast_ip, &Ipv4Addr::UNSPECIFIED) {
        warn!("mDNS multicast join 224.0.0.251 failed (non-fatal): {e}");
        return;
    }
    let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
    info!("mDNS responder active: {DEFAULT_HOSTNAME}.local (_http._tcp.local :80)");

    let mut rx = [0u8; 512];
    let mut tx = [0u8; 512];
    let mut last_announced_ip: Option<Ipv4Addr> = None;
    let mut last_announce_at = Instant::now() - Duration::from_secs(120);

    loop {
        if let Some(ip) = current_sta_ip(&state) {
            if last_announced_ip != Some(ip)
                || last_announce_at.elapsed() >= Duration::from_secs(60)
            {
                let octets = ip.octets();
                let a_len = build_a_response(DEFAULT_HOSTNAME, octets, DEFAULT_MDNS_TTL, &mut tx);
                let _ = sock.send_to(&tx[..a_len], mcast_dest);
                let s_len = build_service_response(
                    DEFAULT_HOSTNAME,
                    80,
                    octets,
                    DEFAULT_MDNS_TTL,
                    &mut tx,
                );
                let _ = sock.send_to(&tx[..s_len], mcast_dest);
                if last_announced_ip != Some(ip) {
                    info!("mDNS announced {DEFAULT_HOSTNAME}.local -> {ip}");
                }
                last_announced_ip = Some(ip);
                last_announce_at = Instant::now();
            }
        } else {
            last_announced_ip = None;
        }

        let Ok((n, src)) = sock.recv_from(&mut rx) else {
            continue;
        };
        let Some(ip) = current_sta_ip(&state) else {
            continue;
        };
        let Some(hit) = match_query(&rx[..n], DEFAULT_HOSTNAME) else {
            continue;
        };
        let octets = ip.octets();
        match hit {
            MdnsMatch::HostA { unicast } => {
                let len = build_a_response(DEFAULT_HOSTNAME, octets, DEFAULT_MDNS_TTL, &mut tx);
                if unicast {
                    let _ = sock.send_to(&tx[..len], src);
                } else {
                    let _ = sock.send_to(&tx[..len], mcast_dest);
                }
            }
            MdnsMatch::HttpService { unicast } => {
                let len = build_service_response(
                    DEFAULT_HOSTNAME,
                    80,
                    octets,
                    DEFAULT_MDNS_TTL,
                    &mut tx,
                );
                if unicast {
                    let _ = sock.send_to(&tx[..len], src);
                } else {
                    let _ = sock.send_to(&tx[..len], mcast_dest);
                }
            }
        }
    }
}
