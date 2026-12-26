//! Authenticated loopback URLs handed to the frontend.

use std::sync::OnceLock;

use crate::models::BridgeInfo;

/// Filled in once the HTTP server has bound its port.
#[derive(Default)]
pub struct Urls {
    bridge: OnceLock<BridgeInfo>,
}

impl Urls {
    pub fn set(&self, bridge: BridgeInfo) {
        let _ = self.bridge.set(bridge);
    }

    pub fn bridge(&self) -> Option<&BridgeInfo> {
        self.bridge.get()
    }

    fn build(&self, path: String, query: &str) -> String {
        match self.bridge.get() {
            Some(bridge) => format!("{}{path}?{query}token={}", bridge.base_url, bridge.token),
            None => String::new(),
        }
    }

    pub fn stream(&self, device_id: &str, relative_path: &str) -> String {
        self.build(format!("/media/{}/{}", urlencoding::encode(device_id), encode_path(relative_path)), "")
    }

    pub fn thumb(&self, device_id: &str, relative_path: &str) -> String {
        self.build(format!("/thumb/{}/{}", urlencoding::encode(device_id), encode_path(relative_path)), "")
    }

    pub fn local(&self, bucket: &str, relative_path: &str) -> String {
        let query = format!("bucket={bucket}&path={}&", urlencoding::encode(relative_path));
        self.build("/local/file".into(), &query)
    }
}

fn encode_path(path: &str) -> String {
    path.split('/').map(|part| urlencoding::encode(part).into_owned()).collect::<Vec<_>>().join("/")
}
