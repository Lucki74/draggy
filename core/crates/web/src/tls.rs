//! TLS settings shared by every outbound HTTPS client.
//! The OS trust store keeps corporate proxies and private roots working on all three platforms.

use std::sync::Arc;

use rustls::ClientConfig;
use rustls_platform_verifier::BuilderVerifierExt;

/// A rustls config that verifies through the system trust store, on the ring provider reqwest uses.
pub fn platform_config() -> Result<ClientConfig, rustls::Error> {
    // rustls 0.23.48 deprecated ring for lacking post-quantum support; switching to aws-lc-rs is separate.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Ok(ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_platform_verifier()?
        .with_no_client_auth())
}

/// Puts the platform verifier on a builder; if the OS store cannot load, reqwest's bundled roots stay.
pub fn platform_roots(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    match platform_config() {
        Ok(config) => builder.use_preconfigured_tls(config),
        Err(e) => {
            tracing::warn!(error = %e, "system trust store unavailable, using bundled roots");
            builder
        }
    }
}

/// A default client that trusts the system roots.
pub fn client() -> reqwest::Client {
    platform_roots(reqwest::Client::builder())
        .build()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_config_builds_and_client_accepts_it() {
        let config = platform_config().expect("platform verifier");
        assert!(config.alpn_protocols.is_empty());
        platform_roots(reqwest::Client::builder())
            .build()
            .expect("client with platform verifier");
    }
}
