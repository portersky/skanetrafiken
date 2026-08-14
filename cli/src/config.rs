/// Resolve the skt-api server base URL.
///
/// Precedence: explicit `-u/--url` flag, then the `SKT_API_URL` env var,
/// then the server default. Trailing slashes are stripped.
pub fn base_url(cli_url: Option<&str>) -> String {
    let raw = cli_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| std::env::var("SKT_API_URL").ok().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| "http://127.0.0.1:8080".into());

    raw.trim_end_matches('/').to_string()
}
