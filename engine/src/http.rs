//! Blocking HTTP for the worker threads. TLS goes through the system's Security framework.

use std::sync::OnceLock;
use std::time::Duration;
use ureq::tls::{TlsConfig, TlsProvider};
use ureq::Agent;

pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

impl Response {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

/// The web player's JavaScript bundle is several MB; nothing Encore fetches is larger than this.
const MAX_BODY: u64 = 64 << 20;

fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).build())
            .timeout_global(Some(Duration::from_secs(15)))
            .http_status_as_error(false)
            .build()
            .into()
    })
}

/// GET `url` with query items (percent-encoded here) and extra headers. nil on network failure; any status is returned.
pub fn get(url: &str, query: &[(&str, &str)], headers: &[(&str, &str)]) -> Option<Response> {
    let mut req = agent().get(url);
    for (k, v) in query {
        req = req.query(*k, *v);
    }
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut resp = req.call().ok()?;
    let status = resp.status().as_u16();
    let body = resp.body_mut().with_config().limit(MAX_BODY).read_to_vec().ok()?;
    Some(Response { status, body })
}

/// GET a JSON object and return the array under `key` (search APIs).
pub fn json_results(url: &str, query: &[(&str, &str)], key: &str) -> Vec<serde_json::Value> {
    get(url, query, &[])
        .and_then(|r| r.json())
        .and_then(|j| j.get(key).and_then(|v| v.as_array()).cloned())
        .unwrap_or_default()
}
