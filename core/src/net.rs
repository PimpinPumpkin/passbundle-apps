//! The core's one way out to the network (docs/core.md, "One way out to the
//! network"): every HTTP client in the core is made here, and each says what
//! it's for. Nothing else in the core names the HTTP library, and
//! `tools/check-network.py` fails CI if something does, so a request can't be
//! added without a purpose.
//!
//! Each client has its own settings, all of them here. They differ on
//! purpose, so there are no shared defaults. What ureq's own defaults add to
//! each: proxy settings from the environment (`ALL_PROXY`, `HTTPS_PROXY`,
//! `HTTP_PROXY`, and `NO_PROXY`), read as the client is made; at most 10
//! redirects and 10 idle connections (3 to a host, 15 seconds) where a client
//! doesn't say; and no cookies or compression, which are features the core
//! doesn't turn on.
//!
//! Builds with the test-hooks feature make every client over `recorder`,
//! which can write down and refuse everything below it. Other builds, and so
//! every release, don't have it at all.

use std::time::Duration;

use ureq::config::Config;
use ureq::tls::TlsConfig;
use ureq::typestate::{WithBody, WithoutBody};
use ureq::{Agent, RequestBuilder};

// What the rest of the core needs of the library: what's sent, what comes
// back, errors, and the certificates to trust. None of them makes a client,
// or a request without one.
#[cfg(feature = "test-trust")]
pub(crate) use ureq::tls::Certificate;
pub(crate) use ureq::tls::RootCerts;
pub(crate) use ureq::{http, Body, Error, SendBody};

#[cfg(feature = "test-hooks")]
pub mod recorder;

/// What a client is for. Making one takes a purpose, so there's none for
/// "other": a new kind of request adds its own, and whoever reviews it sees
/// what it's for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Purpose {
    /// An account's PassBundle server: the one it's on, or the one someone is
    /// signing in to, making an account on, or checking the address of. An
    /// attachment's file may come from another HTTPS address the server gives.
    AccountServer,
    /// A website's Digital Asset Links, from the website itself: whether it
    /// lets an Android app use its sign-ins.
    AssetLinks,
    /// GitHub, for a newer PassBundle on Windows and Linux: checking for one,
    /// and downloading it. The Mac's and Android's updaters are their own
    /// (Updater.swift, Updater.kt).
    Updates,
}

impl Purpose {
    /// Every purpose there is, for the tests.
    pub const ALL: [Purpose; 3] = [
        Purpose::AccountServer,
        Purpose::AssetLinks,
        Purpose::Updates,
    ];
}

/// An HTTP client. It only makes requests: the library's own client inside,
/// which could be turned into one with other settings, never leaves here.
/// Clones share their connections.
#[derive(Clone)]
pub(crate) struct Client(Agent);

impl Client {
    /// The only place the core makes one.
    #[cfg(not(feature = "test-hooks"))]
    fn new(_purpose: Purpose, config: Config) -> Client {
        Client(config.into())
    }

    /// The only place the core makes one, in test builds over the recorder.
    #[cfg(feature = "test-hooks")]
    fn new(purpose: Purpose, config: Config) -> Client {
        Client(recorder::agent(purpose, config))
    }

    pub(crate) fn get(&self, url: impl AsRef<str>) -> RequestBuilder<WithoutBody> {
        self.0.get(url.as_ref())
    }

    pub(crate) fn post(&self, url: impl AsRef<str>) -> RequestBuilder<WithBody> {
        self.0.post(url.as_ref())
    }

    pub(crate) fn put(&self, url: impl AsRef<str>) -> RequestBuilder<WithBody> {
        self.0.put(url.as_ref())
    }

    pub(crate) fn delete(&self, url: impl AsRef<str>) -> RequestBuilder<WithoutBody> {
        self.0.delete(url.as_ref())
    }
}

/// Says which client version's format the core reads, on every call.
fn client_version(
    mut request: http::Request<SendBody>,
    next: ureq::middleware::MiddlewareNext,
) -> std::result::Result<http::Response<Body>, Error> {
    request.headers_mut().insert(
        "Bitwarden-Client-Version",
        http::HeaderValue::from_static(crate::server::CLIENT_VERSION),
    );
    next.handle(request)
}

/// For an account's server (server.rs). Some of its calls set their own
/// timeouts, and an icon's and a change-password page's follow no redirects.
pub(crate) fn account_server(https_only: bool, roots: RootCerts) -> Client {
    Client::new(
        Purpose::AccountServer,
        Agent::config_builder()
            .https_only(https_only)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent(format!("PassBundle/{}", crate::version()))
            .tls_config(TlsConfig::builder().root_certs(roots).build())
            .middleware(client_version)
            .build(),
    )
}

/// For a website's asset links (asset_links.rs).
pub(crate) fn asset_links() -> Client {
    Client::new(
        Purpose::AssetLinks,
        Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(10)))
            // Not "PassBundle": a site whose file is fetched shouldn't learn
            // which password manager its visitor uses.
            .user_agent("assetlinks-fetcher")
            .tls_config(
                TlsConfig::builder()
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .build(),
    )
}

/// For the updater (updates/fetch.rs), a new one for each file it gets.
/// `loopback` is for a test's stand-in for GitHub on this computer, over
/// plain HTTP.
#[cfg(not(phone))]
pub(crate) fn updates(loopback: bool, seconds: u64) -> Client {
    Client::new(
        Purpose::Updates,
        Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            // A connection of its own for each request, redirects too: a server
            // that hangs up after answering, without saying it will, can't make
            // the next request fail on a connection that's gone.
            .max_idle_connections(0)
            .max_idle_connections_per_host(0)
            .https_only(!loopback)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_global(Some(Duration::from_secs(seconds.max(1) + 5)))
            .user_agent("PassBundle")
            .tls_config(
                TlsConfig::builder()
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .build(),
    )
}
