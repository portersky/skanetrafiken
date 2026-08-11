/// Runtime configuration.
#[derive(Debug, Clone)]
pub struct Config {
    pub api_key: String,
}

impl Config {
    /// Load configuration from environment.
    ///
    /// Reads `SKANETRAFIK_API_KEY` (Trafiklab REST JSON). Returns an
    /// error if missing.
    pub fn load() -> Result<Self, Box<dyn std::error::Error>> {
        let api_key = std::env::var("SKANETRAFIK_API_KEY").unwrap_or_default();

        if api_key.is_empty() {
            return Err("API key not set. Set SKANETRAFIK_API_KEY.".into());
        }

        Ok(Config { api_key })
    }
}
