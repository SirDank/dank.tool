use rand::distr::weighted::WeightedIndex;
use rand::prelude::*;
use std::collections::HashSet;
use std::net::Ipv4Addr;

use super::targets::TARGET_PREFIXES;

const fn ipv4_u32(a: u8, b: u8, c: u8, d: u8) -> u32 {
    u32::from_be_bytes([a, b, c, d])
}

/// Sorted, non-overlapping IPv4 exclusion ranges covering RFC 6890 special-use blocks,
/// multicast (224.0.0.0/4), AS112, and legacy masscan DoD/opt-out /8 networks.
const EXCLUDED_RANGES: &[(u32, u32)] = &[
    (ipv4_u32(0, 0, 0, 0), ipv4_u32(0, 255, 255, 255)), // RFC 1122 "this network"
    (ipv4_u32(6, 0, 0, 0), ipv4_u32(7, 255, 255, 255)), // US DoD
    (ipv4_u32(10, 0, 0, 0), ipv4_u32(11, 255, 255, 255)), // RFC 1918 + US DoD
    (ipv4_u32(21, 0, 0, 0), ipv4_u32(22, 255, 255, 255)), // US DoD
    (ipv4_u32(26, 0, 0, 0), ipv4_u32(26, 255, 255, 255)), // US DoD
    (ipv4_u32(28, 0, 0, 0), ipv4_u32(30, 255, 255, 255)), // US DoD
    (ipv4_u32(33, 0, 0, 0), ipv4_u32(33, 255, 255, 255)), // US DoD
    (ipv4_u32(55, 0, 0, 0), ipv4_u32(55, 255, 255, 255)), // US DoD
    (ipv4_u32(100, 64, 0, 0), ipv4_u32(100, 127, 255, 255)), // RFC 6598 CGNAT
    (ipv4_u32(127, 0, 0, 0), ipv4_u32(127, 255, 255, 255)), // Loopback
    (ipv4_u32(169, 254, 0, 0), ipv4_u32(169, 254, 255, 255)), // Link-local
    (ipv4_u32(172, 16, 0, 0), ipv4_u32(172, 31, 255, 255)), // RFC 1918
    (ipv4_u32(192, 0, 0, 0), ipv4_u32(192, 0, 0, 255)), // IETF protocol
    (ipv4_u32(192, 0, 2, 0), ipv4_u32(192, 0, 2, 255)), // TEST-NET-1
    (ipv4_u32(192, 31, 196, 0), ipv4_u32(192, 31, 196, 255)), // AS112-v4
    (ipv4_u32(192, 52, 193, 0), ipv4_u32(192, 52, 193, 255)), // AMT
    (ipv4_u32(192, 88, 99, 0), ipv4_u32(192, 88, 99, 255)), // 6to4 relay (deprecated)
    (ipv4_u32(192, 168, 0, 0), ipv4_u32(192, 168, 255, 255)), // RFC 1918
    (ipv4_u32(192, 175, 48, 0), ipv4_u32(192, 175, 48, 255)), // AS112 direct delegation
    (ipv4_u32(198, 18, 0, 0), ipv4_u32(198, 19, 255, 255)), // Benchmarking
    (ipv4_u32(198, 51, 100, 0), ipv4_u32(198, 51, 100, 255)), // TEST-NET-2
    (ipv4_u32(203, 0, 113, 0), ipv4_u32(203, 0, 113, 255)), // TEST-NET-3
    (ipv4_u32(214, 0, 0, 0), ipv4_u32(215, 255, 255, 255)), // US DoD
    (ipv4_u32(224, 0, 0, 0), ipv4_u32(255, 255, 255, 255)), // Multicast + Reserved + Broadcast
];

pub fn is_excluded(ip: Ipv4Addr) -> bool {
    let val = u32::from(ip);
    let idx = EXCLUDED_RANGES.partition_point(|&(start, _)| start <= val);
    idx > 0 && val <= EXCLUDED_RANGES[idx - 1].1
}

/// Generates `count` unique, non-excluded, shuffled IPv4 addresses directly as `Ipv4Addr`.
pub fn generate_batch(count: usize, targeted: bool) -> Vec<Ipv4Addr> {
    let mut rng = rand::rng();
    let mut seen = HashSet::with_capacity(count);
    let dist = targeted.then(|| {
        WeightedIndex::new(TARGET_PREFIXES.iter().map(|&(_, w)| w))
            .expect("valid v3 target weights")
    });

    let max_attempts = count.saturating_mul(20).max(1000);
    let mut attempts = 0usize;
    while seen.len() < count && attempts < max_attempts {
        attempts += 1;
        let ip = if let Some(ref d) = dist {
            let [a, b] = TARGET_PREFIXES[d.sample(&mut rng)].0;
            Ipv4Addr::new(a, b, rng.random(), rng.random())
        } else {
            Ipv4Addr::from(rng.random::<u32>())
        };
        if !is_excluded(ip) {
            seen.insert(ip);
        }
    }
    let mut out: Vec<Ipv4Addr> = seen.into_iter().collect();
    out.shuffle(&mut rng);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusions_cover_rfc6890_multicast_as112_and_dod() {
        for addr in [
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.1.1",
            "172.16.0.1",
            "192.0.2.5",
            "192.31.196.1",
            "192.52.193.1",
            "192.168.1.1",
            "192.175.48.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "6.1.2.3",
            "214.1.2.3",
        ] {
            assert!(
                is_excluded(addr.parse().unwrap()),
                "{addr} must be excluded"
            );
        }
        assert!(!is_excluded("1.1.1.1".parse().unwrap()));
        assert!(!is_excluded("8.8.8.8".parse().unwrap()));
        assert!(!is_excluded("192.0.3.1".parse().unwrap()));
    }

    #[test]
    fn ranges_are_strictly_sorted_and_disjoint() {
        for w in EXCLUDED_RANGES.windows(2) {
            assert!(w[0].0 <= w[0].1);
            assert!(w[0].1 < w[1].0);
        }
    }

    #[test]
    fn targeted_batch_is_unique_and_valid() {
        let batch = generate_batch(200, true);
        assert_eq!(batch.len(), 200);
        assert!(batch.iter().all(|ip| !is_excluded(*ip)));
    }
}
