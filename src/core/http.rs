use std::sync::Once;
use std::time::Duration;

static INIT_TLS: Once = Once::new();

/// Install the `ring` rustls crypto provider once per process so `ureq` never
/// requires `aws-lc-sys` / `cmake` at build time.
pub fn ensure_tls_provider() {
    INIT_TLS.call_once(|| {
        // Intentionally select `ring` to avoid pulling `aws-lc-sys` and requiring CMake.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// Build a configured `ureq::Agent` with the `ring` TLS provider installed.
#[must_use]
pub fn build_agent(timeout: Duration, max_redirects: u32) -> ureq::Agent {
    ensure_tls_provider();
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .max_redirects(max_redirects)
        .http_status_as_error(false)
        .build()
        .into()
}
