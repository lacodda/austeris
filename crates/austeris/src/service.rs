//! Which services exist, what each owns, and where the gateway forwards them.
//!
//! This is the single place a new service is registered. Adding one means a
//! variant here, a crate, a schema and a compose entry - the checklist from
//! ADR 0001, with this file as its first line.

use std::collections::HashMap;
use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;

use sqlx::migrate::Migrator;

/// A service this binary can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, clap::ValueEnum)]
#[value(rename_all = "kebab-case")]
pub enum Service {
    /// The only public surface: routes to the others and serves the web UI.
    Gateway,
    /// People, passwords and sessions.
    Identity,
    /// Accounts, categories and the movements between them.
    Ledger,
    /// Instruments and their prices.
    Market,
    /// Documents read into the books: receipts, the folder they arrive in,
    /// exchange slips. A module: the installation can switch it off.
    Imports,
    /// Trades, positions, what they are worth and snapshots of it. A module:
    /// the installation can switch it off.
    Portfolio,
    /// Everything a person has in one currency, day by day: what the first
    /// screen reads. It owns no money - it asks the ledger and the portfolio.
    Dashboard,
}

impl Service {
    /// Every service, in registration order.
    pub const ALL: &'static [Self] = &[
        Self::Gateway,
        Self::Identity,
        Self::Ledger,
        Self::Market,
        Self::Imports,
        Self::Portfolio,
        Self::Dashboard,
    ];

    /// The service's name, as it appears in a command line and in a URL.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gateway => "gateway",
            Self::Identity => "identity",
            Self::Ledger => "ledger",
            Self::Market => "market",
            Self::Imports => "imports",
            Self::Portfolio => "portfolio",
            Self::Dashboard => "dashboard",
        }
    }

    /// The schema this service owns, or `None` when it owns none.
    ///
    /// The gateway owns none: it holds no data of its own, which is also why it
    /// starts on a machine with no database at all.
    #[must_use]
    pub fn schema(self) -> Option<&'static str> {
        match self {
            Self::Gateway => None,
            Self::Identity => Some(austeris_identity::SCHEMA),
            Self::Ledger => Some(austeris_ledger::SCHEMA),
            Self::Market => Some(austeris_market::SCHEMA),
            Self::Imports => Some(austeris_imports::SCHEMA),
            Self::Portfolio => Some(austeris_portfolio::SCHEMA),
            Self::Dashboard => Some(austeris_dashboard::SCHEMA),
        }
    }

    /// The migrations this service carries, if it owns a schema.
    #[must_use]
    pub fn migrator(self) -> Option<&'static Migrator> {
        match self {
            Self::Gateway => None,
            Self::Identity => Some(&austeris_identity::MIGRATOR),
            Self::Ledger => Some(&austeris_ledger::MIGRATOR),
            Self::Market => Some(&austeris_market::MIGRATOR),
            Self::Imports => Some(&austeris_imports::MIGRATOR),
            Self::Portfolio => Some(&austeris_portfolio::MIGRATOR),
            Self::Dashboard => Some(&austeris_dashboard::MIGRATOR),
        }
    }

    /// Services the gateway routes to, in the order they are matched.
    ///
    /// The gateway is not among them: it does not forward to itself.
    #[must_use]
    pub fn routed() -> &'static [Self] {
        &[Self::Identity, Self::Ledger, Self::Market, Self::Imports, Self::Portfolio, Self::Dashboard]
    }

    /// The variable that switches this service off, when it is a module the
    /// installation can do without: `AUSTERIS_IMPORTS=off`.
    ///
    /// Modules only. Identity and the ledger are the installation; the market
    /// was born before modules had switches, and gains one when its screens
    /// can say it is off. The dashboard is no module: it posts nothing, and
    /// the first screen is not a part of austeris one can do without.
    #[must_use]
    pub fn switch(self) -> Option<&'static str> {
        match self {
            Self::Imports => Some("AUSTERIS_IMPORTS"),
            Self::Portfolio => Some("AUSTERIS_PORTFOLIO"),
            Self::Gateway | Self::Identity | Self::Ledger | Self::Market | Self::Dashboard => None,
        }
    }

    /// Whether this installation has switched the service off.
    ///
    /// `off` or `false` switch it off; anything else, or nothing, leaves it on:
    /// a module is part of the product until someone says otherwise.
    #[must_use]
    pub fn is_switched_off(self) -> bool {
        self.switch().is_some_and(|name| is_off(std::env::var(name).ok().as_deref()))
    }

    /// The routed services this installation runs: every one not switched off.
    #[must_use]
    pub fn running() -> Vec<Self> {
        Self::routed().iter().copied().filter(|service| !service.is_switched_off()).collect()
    }

    /// The path prefix under `/api/v1` this service answers on.
    ///
    /// Usually its own name; `identity` is the exception because what a client
    /// calls is `auth`, and naming a URL after an internal service leaks the
    /// deployment's shape into a contract that has to outlive it.
    #[must_use]
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Gateway => "",
            Self::Identity => "auth",
            Self::Ledger => "ledger",
            Self::Market => "market",
            Self::Imports => "imports",
            Self::Portfolio => "portfolio",
            Self::Dashboard => "dashboard",
        }
    }
}

/// Whether a module's switch says off.
fn is_off(value: Option<&str>) -> bool {
    value.is_some_and(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "off" | "false" | "0" | "no"))
}

/// Where each routed service answers: REST for the gateway, gRPC for peers.
///
/// A table handed to the gateway rather than something each call looks up in
/// the environment, because the answer depends on how the installation runs.
/// One container per service reaches its peers by compose name; one process
/// running every service reaches them on the loopback ports it bound itself,
/// which exist only once the process is up and cannot be written down ahead of
/// time.
#[derive(Debug, Clone)]
pub struct Peers {
    endpoints: Arc<HashMap<Service, Endpoints>>,
}

#[derive(Debug)]
struct Endpoints {
    rest: String,
    grpc: String,
}

impl Peers {
    /// One container per service: the compose names, overridable per service.
    ///
    /// `AUSTERIS_IDENTITY_ADDR` and `AUSTERIS_IDENTITY_GRPC_ADDR` let a
    /// developer run one service outside compose while the rest stay in it.
    #[must_use]
    pub fn from_env() -> Self {
        let endpoints = Service::routed()
            .iter()
            .map(|&service| {
                let name = service.as_str();
                let upper = name.to_uppercase();
                let rest = std::env::var(format!("AUSTERIS_{upper}_ADDR")).unwrap_or_else(|_| format!("http://{name}:8080"));
                let grpc = std::env::var(format!("AUSTERIS_{upper}_GRPC_ADDR")).unwrap_or_else(|_| format!("http://{name}:9090"));
                (service, Endpoints { rest, grpc })
            })
            .collect();
        Self {
            endpoints: Arc::new(endpoints),
        }
    }

    /// Every service in this process, on the addresses its listeners bound.
    #[must_use]
    pub fn local(bound: impl IntoIterator<Item = (Service, SocketAddr, SocketAddr)>) -> Self {
        let endpoints = bound
            .into_iter()
            .map(|(service, rest, grpc)| {
                (
                    service,
                    Endpoints {
                        rest: format!("http://{rest}"),
                        grpc: format!("http://{grpc}"),
                    },
                )
            })
            .collect();
        Self {
            endpoints: Arc::new(endpoints),
        }
    }

    /// Where the gateway forwards this service's REST traffic.
    ///
    /// # Panics
    ///
    /// When the service is not in the table - a routed service missing from
    /// it is a wiring mistake in this binary, not a condition a request can
    /// cause.
    #[must_use]
    pub fn rest(&self, service: Service) -> &str {
        &self.endpoint(service).rest
    }

    /// Where this service's gRPC surface is reached.
    ///
    /// # Panics
    ///
    /// As [`Peers::rest`].
    #[must_use]
    pub fn grpc(&self, service: Service) -> &str {
        &self.endpoint(service).grpc
    }

    fn endpoint(&self, service: Service) -> &Endpoints {
        self.endpoints
            .get(&service)
            .unwrap_or_else(|| panic!("{service} has no address; every routed service must be given one"))
    }
}

/// The address a service serves gRPC on.
///
/// A second port, never published outside the compose network: this is the
/// surface peers use, and nothing outside is a peer. One setting for every
/// service, because each runs in its own container. A process running every
/// service ignores it and binds loopback ports of its own choosing.
#[must_use]
pub fn grpc_bind() -> String {
    std::env::var("AUSTERIS_GRPC_BIND").unwrap_or_else(|_| "0.0.0.0:9090".to_owned())
}

impl fmt::Display for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::{Peers, Service};

    #[test]
    fn every_service_is_listed_in_all() {
        // `ALL` drives `migrate` with no argument: a service missing from it
        // has its schema silently left behind at the previous version.
        for service in [
            Service::Gateway,
            Service::Identity,
            Service::Ledger,
            Service::Market,
            Service::Imports,
            Service::Portfolio,
            Service::Dashboard,
        ] {
            assert!(Service::ALL.contains(&service), "{service} is missing from Service::ALL");
        }
    }

    #[test]
    fn a_service_owning_a_schema_carries_migrations_for_it() {
        for service in Service::ALL {
            assert_eq!(
                service.schema().is_some(),
                service.migrator().is_some(),
                "{service} has a schema without migrations, or the other way round"
            );
        }
    }

    #[test]
    fn a_module_is_on_until_it_is_switched_off_in_so_many_words() {
        assert!(!super::is_off(None));
        assert!(!super::is_off(Some("")));
        assert!(!super::is_off(Some("on")));
        for off in ["off", "OFF", " false ", "0", "no"] {
            assert!(super::is_off(Some(off)), "`{off}` did not switch it off");
        }
        // Only modules have a switch: the installation without its ledger is
        // not an installation.
        assert_eq!(Service::Imports.switch(), Some("AUSTERIS_IMPORTS"));
        assert_eq!(Service::Portfolio.switch(), Some("AUSTERIS_PORTFOLIO"));
        assert_eq!(Service::Ledger.switch(), None);
    }

    #[test]
    fn every_routed_service_has_a_prefix_and_the_gateway_has_none() {
        assert!(Service::routed().iter().all(|s| !s.prefix().is_empty()));
        assert!(!Service::routed().contains(&Service::Gateway), "the gateway must not forward to itself");
        assert_eq!(Service::Gateway.prefix(), "");
    }

    /// The lines of one service in a compose file, under its two-space heading.
    fn compose_service<'a>(compose: &'a str, name: &str) -> Vec<&'a str> {
        compose
            .lines()
            .skip_while(|line| *line != format!("  {name}:"))
            .skip(1)
            .take_while(|line| line.is_empty() || line.starts_with("    ") || line.trim_start().starts_with('#'))
            .collect()
    }

    #[test]
    fn a_container_per_service_means_every_service() {
        // The dashboard was routed for three releases before the split shape
        // had a container for it: the gateway forwarded the first screen to a
        // name nothing answered on, and nothing but starting that shape could
        // say so.
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docker-compose.install.yml");
        let compose = std::fs::read_to_string(path).expect("reading the install compose file");
        let gateway = compose_service(&compose, "gateway").join("\n");
        assert!(!gateway.is_empty(), "the split shape has no gateway; the search is looking in the wrong place");

        for &service in Service::ALL {
            let block = compose_service(&compose, service.as_str()).join("\n");
            assert!(
                block.contains(&format!("command: [\"serve\", \"{service}\"]")),
                "docker-compose.install.yml runs no container for {service}, and the split shape needs one"
            );
            assert!(block.contains("profiles: [split]"), "{service} has a container outside the split shape");
            if Service::routed().contains(&service) {
                assert!(
                    gateway.contains(&format!("      {service}:\n        condition: service_healthy")),
                    "the split gateway does not wait for {service}"
                );
            }
            if let Some(switch) = service.switch() {
                assert!(
                    gateway.contains(&format!("{switch}:")),
                    "the split gateway is not told whether {service} is switched off"
                );
            }
        }
    }

    #[test]
    fn every_routed_service_has_an_address_in_either_shape() {
        let from_env = Peers::from_env();
        let loopback = std::net::SocketAddr::from(([127, 0, 0, 1], 1));
        let local = Peers::local(Service::routed().iter().map(|&s| (s, loopback, loopback)));
        for &service in Service::routed() {
            assert!(from_env.rest(service).starts_with("http://"));
            assert!(from_env.grpc(service).starts_with("http://"));
            assert_eq!(local.rest(service), "http://127.0.0.1:1");
        }
    }

    #[test]
    fn no_two_services_share_a_prefix_or_a_schema() {
        // Two services on one prefix means one of them is unreachable; two on
        // one schema means they read each other's tables (ADR 0001).
        let mut prefixes: Vec<_> = Service::routed().iter().map(|s| s.prefix()).collect();
        prefixes.sort_unstable();
        let count = prefixes.len();
        prefixes.dedup();
        assert_eq!(prefixes.len(), count, "two services answer on the same prefix");

        let mut schemas: Vec<_> = Service::ALL.iter().filter_map(|s| s.schema()).collect();
        schemas.sort_unstable();
        let count = schemas.len();
        schemas.dedup();
        assert_eq!(schemas.len(), count, "two services own the same schema");
    }
}
