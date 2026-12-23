use maxminddb::Reader;
use serde::Deserialize;
use std::net::IpAddr;
use std::path::Path;

#[derive(Debug, Default, Clone)]
pub struct GeoInfo {
    pub country: Option<String>,
    pub city: Option<String>,
    pub org: Option<String>,
    pub domain: Option<String>,
}

pub struct GeoIp {
    country: Option<Reader<Vec<u8>>>,
    asn: Option<Reader<Vec<u8>>>,
}

#[derive(Deserialize)]
struct CountryRecord {
    country: Option<CountryInner>,
}

#[derive(Deserialize)]
struct CountryInner {
    iso_code: Option<String>,
}

#[derive(Deserialize)]
struct AsnRecord {
    autonomous_system_organization: Option<String>,
}

impl GeoIp {
    /// Opens optional DB-IP Country Lite & ASN Lite MMDB files from `<data_dir>/geoip/`.
    pub fn open_dir(data_dir: &Path) -> Self {
        let dir = data_dir.join("geoip");
        Self {
            country: Reader::open_readfile(dir.join("dbip-country-lite.mmdb")).ok(),
            asn: Reader::open_readfile(dir.join("dbip-asn-lite.mmdb")).ok(),
        }
    }

    pub fn lookup(&self, ip: IpAddr) -> GeoInfo {
        let mut info = GeoInfo::default();
        if let Some(ref r) = self.country
            && let Ok(res) = r.lookup(ip)
            && let Ok(Some(rec)) = res.decode::<CountryRecord>()
        {
            info.country = rec.country.and_then(|c| c.iso_code);
        }
        if let Some(ref r) = self.asn
            && let Ok(res) = r.lookup(ip)
            && let Ok(Some(rec)) = res.decode::<AsnRecord>()
        {
            info.org = rec.autonomous_system_organization;
        }
        info
    }
}

/// Optional HTTP enrichment for `dankware.alwaysdata.net` sync when enabled in Settings.
pub async fn enrich_ipwhois(client: &reqwest::Client, ip: &str) -> GeoInfo {
    let Ok(parsed_ip) = ip.parse::<IpAddr>() else {
        return GeoInfo::default();
    };
    let url = format!("https://ipwho.is/{parsed_ip}");
    const MAX_GEO_BYTES: usize = 64 * 1024;
    let Ok(Ok(bytes)) = tokio::time::timeout(
        std::time::Duration::from_millis(2500),
        crate::infra::http::fetch_bytes_limited(client, &url, MAX_GEO_BYTES, true),
    )
    .await
    else {
        return GeoInfo::default();
    };
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return GeoInfo::default();
    };
    if val.get("success").and_then(serde_json::Value::as_bool) != Some(true) {
        return GeoInfo::default();
    }
    GeoInfo {
        country: val
            .get("country_code")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        city: val
            .get("city")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        org: val
            .pointer("/connection/org")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        domain: val
            .pointer("/connection/domain")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
    }
}
