//! The one way austeris makes an HTTP client.
//!
//! Some calls leave the machine - a price source is an HTTPS endpoint on the
//! internet, and `austeris add` may be pointed at an installation behind a TLS
//! terminator - so every client speaks TLS, through the one cryptography
//! library the binary carries. `clippy.toml` refuses the other ways of making
//! a client, so what every call shares is said here and nowhere else.

use std::time::Duration;

/// How long an address may take to accept a connection.
///
/// A machine that is off answers nothing at all, and without this the system
/// keeps knocking for minutes. How long the answer itself may take is the
/// caller's to say: an import is slower than a price.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// A client for plain HTTP and HTTPS alike.
///
/// # Panics
///
/// When the machine's TLS cannot be set up at all, as [`reqwest::Client::new`]
/// does.
#[must_use]
#[allow(clippy::disallowed_methods, reason = "this is the one place a client is built")]
pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .expect("setting up TLS for outgoing calls")
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_client_speaks_tls_with_nobody_setting_it_up_first() {
        // reqwest panics right here when the build has no cryptography
        // provider to fall back to.
        let _client = super::client();
    }
}
