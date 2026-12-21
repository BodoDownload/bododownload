//! The client and receiver share paths. Axum supplies a placeholder for
//! dynamic IDs, while the client supplies a validated download or copy ID.
pub(crate) const PAIR: &str = "/v1/pair";
pub(crate) const STATUS: &str = "/v1/status";
pub(crate) const DOWNLOADS: &str = "/v1/downloads";
pub(crate) const SIZE: &str = "/v1/downloads/size";
pub(crate) const FIND_COPY: &str = "/v1/copies/find";
#[cfg(feature = "host")]
pub(crate) const HANDOFF: &str = "/v1/handoff";
#[cfg(feature = "host")]
pub(crate) const HANDOFF_STATUS: &str = "/v1/handoff/status";

pub(crate) fn download(id: &str) -> String {
    format!("{DOWNLOADS}/{id}")
}

pub(crate) fn copy(id: &str) -> String {
    format!("/v1/copies/{id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    // An integration test with a matched client and host would miss a route
    // rename that broke installed peers running the previous version.
    #[test]
    fn installed_peers_keep_their_v1_paths() {
        assert_eq!(PAIR, "/v1/pair");
        assert_eq!(STATUS, "/v1/status");
        assert_eq!(DOWNLOADS, "/v1/downloads");
        assert_eq!(SIZE, "/v1/downloads/size");
        assert_eq!(download("job-42"), "/v1/downloads/job-42");
        assert_eq!(FIND_COPY, "/v1/copies/find");
        assert_eq!(copy("item-1"), "/v1/copies/item-1");
        #[cfg(feature = "host")]
        {
            assert_eq!(HANDOFF, "/v1/handoff");
            assert_eq!(HANDOFF_STATUS, "/v1/handoff/status");
        }
    }
}
