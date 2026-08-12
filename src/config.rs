/// Runtime configuration.
#[derive(Debug, Clone)]
pub struct Config {
    pub api_key_gtfs: String,
    pub api_key_rest: String,
}

impl Config {
    /// Load configuration from environment.
    ///
    /// Reads `SKANETRAFIK_API_KEY_GTFS` (GTFS-RT protobuf) and
    /// `SKANETRAFIK_API_KEY_REST` (Trafiklab REST JSON). Returns an
    /// error if either is missing.
    pub fn load() -> Result<Self, Box<dyn std::error::Error>> {
        let gtfs = std::env::var("SKANETRAFIK_API_KEY_GTFS").unwrap_or_default();
        let rest = std::env::var("SKANETRAFIK_API_KEY_REST").unwrap_or_default();

        if gtfs.is_empty() || rest.is_empty() {
            return Err("API keys not set. Set SKANETRAFIK_API_KEY_GTFS and SKANETRAFIK_API_KEY_REST.".into());
        }

        Ok(Config {
            api_key_gtfs: gtfs,
            api_key_rest: rest,
        })
    }
}
