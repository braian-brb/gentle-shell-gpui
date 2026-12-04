//! Shared HTTP client configuration for every outbound request the app makes.

/// Agent config builder that verifies TLS against the operating system's
/// certificate store, so corporate TLS-inspecting proxies whose root CA is
/// installed in the OS are trusted (the bundled webpki roots would reject them).
pub fn config() -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    ureq::Agent::config_builder().tls_config(
        ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build(),
    )
}
