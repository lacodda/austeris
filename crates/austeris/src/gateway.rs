//! The gateway: the only surface austeris exposes to a network.
//!
//! It answers its own health probes and forwards `/api/v1/{prefix}/...` to the
//! service that owns that prefix. Services listen on the private compose
//! network only, so the routing table here is also the access-control list: a
//! path with no entry cannot be reached at all.

// `USER_HEADER` is defined in `common`, beside the extractor that reads it:
// this is the only writer and every service is a reader, and the two agreeing
// by coincidence is a bug waiting for someone to edit one of them.
use austeris_common::{AppError, AppResult, Code, USER_HEADER, health};
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use crate::service::{Peers, Service};

/// What forwarding needs: one client, reused across requests.
///
/// A client per request would open a new connection every time and leak file
/// descriptors under load; reqwest's client is a pool and is meant to be shared.
#[derive(Clone)]
struct Upstream {
    client: reqwest::Client,
    service: Service,
    peers: Peers,
}

/// Builds the gateway's router, forwarding to the services at `peers`.
pub fn router(peers: &Peers) -> Router {
    let client = austeris_common::http::client();

    let mut api = Router::new().route("/modules", axum::routing::get(modules)).route(
        "/installation",
        axum::routing::get(installation).with_state(Everyone {
            client: client.clone(),
            peers: peers.clone(),
        }),
    );
    for service in Service::routed() {
        // A module switched off answers that it is, rather than the 404 of a
        // path nobody owns or the 502 of a service that is down: a screen
        // asking it says "this installation has this switched off".
        if service.is_switched_off() {
            let off = *service;
            let answer = move || async move { switched_off(off) };
            let routes: Router = Router::new()
                .route("/", axum::routing::any(answer))
                .route("/{*rest}", axum::routing::any(answer));
            api = api.nest(&format!("/{}", service.prefix()), routes);
            continue;
        }
        let upstream = Upstream {
            client: client.clone(),
            service: *service,
            peers: peers.clone(),
        };
        // Wildcard routes rather than a nested fallback: a `fallback` inside a
        // `nest` is only reached when the outer router has no answer, and the
        // outer one always does - its own 404.
        //
        // Each service's routes carry their own upstream, so `with_state` is
        // applied per subtree and every one of them is a plain `Router` by the
        // time it is merged.
        let routes: Router = Router::new()
            .route("/", axum::routing::any(forward))
            .route("/{*rest}", axum::routing::any(forward))
            .with_state(upstream);
        api = api.nest(&format!("/{}", service.prefix()), routes);
    }

    Router::new()
        .merge(health::routes::<()>(None))
        // The spec and its viewer sit outside the session check on purpose: a
        // reader has to see what to call before they can sign in, and the shape
        // of this API is public in the repository anyway. It describes the
        // surface, never the data behind it.
        .merge(utoipa_swagger_ui::SwaggerUi::new("/docs").url("/openapi.json", crate::openapi::document()))
        .nest("/api/v1", api)
        // Everything else is the web interface, which owns its own paths - or
        // a 404, under `/api`, where a path nobody owns is a client mistake.
        .fallback(crate::web::serve)
        // Applied last so it wraps everything, health probes included: an
        // orchestrator polls at a fixed low rate, and a probe that could bypass
        // the limit would be a way around it.
        .layer(axum::middleware::from_fn_with_state(
            crate::ratelimit::Limiter::default(),
            crate::ratelimit::limit,
        ))
}

/// What `/api/v1/installation` asks, and whom.
#[derive(Clone)]
struct Everyone {
    client: reqwest::Client,
    peers: Peers,
}

/// How long a service has to say that it is ready. One that takes longer is
/// not answering anybody else either.
const READY_WITHIN: std::time::Duration = std::time::Duration::from_secs(3);

/// This installation: its version, and whether each of its services can serve.
#[derive(Debug, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct Installation {
    /// The austeris that is running.
    pub version: String,
    /// Every service it runs - a module switched off is not among them.
    pub services: Vec<ServiceReady>,
}

/// One service of the installation.
#[derive(Debug, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct ServiceReady {
    /// Its name, as in the compose file.
    pub name: String,
    /// Whether it answers and has its part of the database ready. Why not is in
    /// its log and in `austeris doctor`, not here: anybody may ask this.
    pub ready: bool,
}

/// Which austeris this is, and whether every part of it can serve.
///
/// Outside the session check, like the modules: it describes the installation,
/// never anyone's books. `/readyz` is about this process alone, and stays so -
/// a gateway taken down because the ledger is would say even less.
#[utoipa::path(
    get,
    path = "/api/v1/installation",
    tag = "installation",
    responses((status = 200, description = "The version, and each service with whether it is ready", body = Installation)),
)]
async fn installation(State(everyone): State<Everyone>) -> axum::Json<Installation> {
    // All at once: one that hangs costs its own three seconds, not everyone's.
    let asked: Vec<_> = Service::running()
        .into_iter()
        .map(|service| {
            let asking = everyone
                .client
                .get(format!("{}/readyz", everyone.peers.rest(service)))
                .timeout(READY_WITHIN)
                .send();
            (service, tokio::spawn(asking))
        })
        .collect();
    let mut services = Vec::with_capacity(asked.len());
    for (service, answer) in asked {
        services.push(ServiceReady {
            name: service.as_str().to_owned(),
            ready: matches!(answer.await, Ok(Ok(response)) if response.status().is_success()),
        });
    }
    axum::Json(Installation {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        services,
    })
}

/// The gateway's own share of the document: what it answers itself.
#[derive(utoipa::OpenApi)]
#[openapi(
    paths(modules, installation),
    components(schemas(Modules, Module, Installation, ServiceReady)),
    tags((name = "installation", description = "This installation: its version, its services, its modules"))
)]
pub struct ApiDoc;

/// The installation's modules, and which of them run.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
struct Modules {
    /// Each module this build has, by name, and whether it is on.
    modules: Vec<Module>,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
struct Module {
    /// Its name, as in its paths: `/api/v1/imports/...`.
    #[schema(value_type = String)]
    name: &'static str,
    /// Whether this installation runs it.
    on: bool,
}

/// Which modules this installation runs - for a screen to show only what is
/// there. Outside the session check, like the spec: it describes the
/// installation, never anyone's books.
#[utoipa::path(
    get,
    path = "/api/v1/modules",
    tag = "installation",
    responses((status = 200, description = "Every module this build has, and whether it is on", body = Modules)),
)]
async fn modules() -> axum::Json<Modules> {
    axum::Json(Modules {
        modules: Service::routed()
            .iter()
            .filter(|service| service.switch().is_some())
            .map(|service| Module {
                name: service.as_str(),
                on: !service.is_switched_off(),
            })
            .collect(),
    })
}

/// What a switched-off module answers every request with.
fn switched_off(service: Service) -> AppError {
    AppError::not_found(
        Code::ModuleSwitchedOff,
        anyhow::anyhow!("{service} is switched off on this installation ({}=off)", service.switch().unwrap_or_default()),
    )
    .with_params(serde_json::json!({ "module": service.as_str() }))
}

/// The path a service is asked for, from what is left of the public one once
/// `nest` has taken the prefix off.
///
/// The prefix itself - `/api/v1/dashboard` - arrives as `/`, and is the
/// service's bare prefix, `/dashboard`, not `/dashboard/`: a router matches the
/// two as different paths, and the slash made the one a 404.
fn upstream_path(path: &str) -> &str {
    match path.strip_prefix('/') {
        Some(rest) if rest.is_empty() || rest.starts_with('?') => rest,
        _ => path,
    }
}

/// Passes a request to the service that owns its prefix, and its answer back.
async fn forward(State(upstream): State<Upstream>, request: Request) -> AppResult<Response> {
    let (parts, body) = request.into_parts();

    // `nest` strips the prefix, so what arrives here is the path as the service
    // knows it. The service's own routes carry the prefix back (`/auth/login`),
    // which keeps a service's paths readable in its own crate.
    let path = upstream_path(parts.uri.path_and_query().map_or("/", |p| p.as_str()));
    let url = format!("{}/{}{path}", upstream.peers.rest(upstream.service), upstream.service.prefix());
    let url: reqwest::Url = url
        .parse()
        .map_err(|error| AppError::internal(anyhow::anyhow!("{} has an unusable address: {error}", upstream.service)))?;

    let body = axum::body::to_bytes(body, MAX_BODY_BYTES).await.map_err(|_| {
        AppError::refused(
            StatusCode::PAYLOAD_TOO_LARGE,
            Code::RequestTooLarge,
            anyhow::anyhow!("the request body is too large"),
        )
        .with_params(serde_json::json!({ "limit_mb": MAX_BODY_BYTES / (1024 * 1024) }))
    })?;

    let mut outgoing = upstream.client.request(parts.method.clone(), url).body(body);
    for (name, value) in &parts.headers {
        // Hop-by-hop headers describe this connection, not the request; passing
        // them on makes the upstream answer for a connection it is not part of.
        if is_hop_by_hop(name.as_str()) {
            continue;
        }
        // The identity header is the gateway's word, not the caller's. One
        // arriving from outside is dropped here, before anything downstream
        // could believe it.
        if name.as_str().eq_ignore_ascii_case(USER_HEADER) {
            continue;
        }
        outgoing = outgoing.header(name, value);
    }

    // identity is asked about its own sessions over REST, so it is not asked
    // about them over gRPC first - that would be a second round trip to learn
    // what the call itself is about to establish, and signing in would need a
    // session to sign in with.
    if upstream.service != Service::Identity {
        // A session is required, not merely passed on when present. Everything
        // behind this gateway is one person's finances; an installation on a
        // home network must not serve them to whoever asks.
        let Some(user_id) = caller(&upstream.peers, &parts).await else {
            return Err(AppError::refused(
                StatusCode::UNAUTHORIZED,
                Code::AuthSignedOut,
                anyhow::anyhow!("not signed in"),
            ));
        };
        outgoing = outgoing.header(USER_HEADER, user_id);
    }

    let outgoing = outgoing.build().map_err(AppError::internal)?;
    let response = upstream.client.execute(outgoing).await.map_err(|error| {
        // A service that is down is this deployment's problem, not the
        // caller's mistake - and the caller can usefully retry.
        tracing::error!(service = upstream.service.as_str(), %error, "forwarding failed");
        AppError::refused(
            StatusCode::BAD_GATEWAY,
            Code::ModuleNotAnswering,
            anyhow::anyhow!("{} is not answering", upstream.service),
        )
        .with_params(serde_json::json!({ "module": upstream.service.as_str() }))
    })?;

    let mut builder = Response::builder().status(response.status());
    for (name, value) in response.headers() {
        if is_hop_by_hop(name.as_str()) {
            continue;
        }
        builder = builder.header(name, value);
    }

    let bytes = response.bytes().await.map_err(AppError::internal)?;
    builder.body(Body::from(bytes)).map_err(AppError::internal)
}

/// Asks identity who the session cookie belongs to, if there is one.
///
/// `None` covers every way of not knowing: no cookie, an invalid session, or an
/// identity service that cannot be reached. The caller is refused in all three
/// - an installation that cannot check who is asking must not answer.
async fn caller(peers: &Peers, parts: &axum::http::request::Parts) -> Option<String> {
    let token = session_cookie(parts)?;

    let mut client = austeris_proto::identity::v1::identity_service_client::IdentityServiceClient::connect(peers.grpc(Service::Identity).to_owned())
        .await
        .inspect_err(|error| tracing::error!(%error, "could not reach identity to validate a session"))
        .ok()?;

    let response = client
        .validate_session(austeris_proto::identity::v1::ValidateSessionRequest { token })
        .await
        .inspect_err(|error| tracing::error!(%error, "validating a session failed"))
        .ok()?
        .into_inner();

    // Empty means unknown, expired or deactivated - three cases nobody
    // downstream has any business telling apart.
    (!response.user_id.is_empty()).then_some(response.user_id)
}

/// Pulls the session token out of the request's cookies.
fn session_cookie(parts: &axum::http::request::Parts) -> Option<String> {
    let header = parts.headers.get(axum::http::header::COOKIE)?.to_str().ok()?;
    header.split(';').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        (name.trim() == austeris_identity::session::COOKIE).then(|| value.trim().to_owned())
    })
}

/// The largest request the gateway will carry: a file being attached to an
/// entry, the largest thing anyone sends.
///
/// A bound rather than none: an unbounded body is a way to exhaust a Raspberry
/// Pi's memory from outside. The ledger's own, so the two cannot drift apart
/// and leave a file the ledger would keep refused on the way to it.
const MAX_BODY_BYTES: usize = austeris_ledger::attachment::BODY_LIMIT;

/// Whether a header describes the connection rather than the request.
///
/// Listed per RFC 9110 §7.6.1. `Host` is separate: reqwest sets it for the
/// upstream, and copying the client's would send the service the gateway's
/// public name.
fn is_hop_by_hop(name: &str) -> bool {
    const HOP_BY_HOP: &[&str] = &[
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
        "host",
        // Set by reqwest from the body it is actually sending; a copied one can
        // disagree with it and truncate the request.
        "content-length",
    ];
    HOP_BY_HOP.contains(&name.to_ascii_lowercase().as_str())
}

/// What a path nobody serves is answered with.
pub(crate) fn not_found() -> Response {
    AppError::not_found(Code::RequestNoSuchEndpoint, anyhow::anyhow!("no such endpoint")).into_response()
}

/// Whether a URI names a path the gateway will forward.
///
/// Used by the tests below and nowhere else: the routing itself is `nest`'s job.
#[cfg(test)]
fn is_routed(uri: &axum::http::Uri) -> bool {
    Service::routed()
        .iter()
        .any(|service| uri.path().starts_with(&format!("/api/v1/{}/", service.prefix())))
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::{Request, StatusCode, Uri};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use super::{is_hop_by_hop, is_routed, router, upstream_path};
    use crate::service::Peers;

    async fn get(path: &str) -> (StatusCode, String) {
        get_from(&Peers::from_env(), path).await
    }

    async fn get_from(peers: &Peers, path: &str) -> (StatusCode, String) {
        // The rate limiter reads the peer address, which `oneshot` does not
        // supply on its own - the real server does it through
        // `into_make_service_with_connect_info`.
        let mut request = Request::builder().uri(path).body(Body::empty()).unwrap();
        request.extensions_mut().insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));

        let response = router(peers).oneshot(request).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    #[test]
    fn a_services_bare_prefix_is_forwarded_without_a_slash_after_it() {
        assert_eq!(upstream_path("/"), "");
        assert_eq!(upstream_path("/?from=2026-01-01"), "?from=2026-01-01");
        assert_eq!(upstream_path("/currency"), "/currency");
        assert_eq!(upstream_path("/worth?from=2026-01-01"), "/worth?from=2026-01-01");
    }

    #[tokio::test]
    async fn healthz_reports_ok() {
        let (status, body) = get("/healthz").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, r#"{"status":"ok"}"#);
    }

    #[tokio::test]
    async fn readyz_answers_without_a_database_of_its_own() {
        let (status, _) = get("/readyz").await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn an_unrouted_path_is_not_reachable() {
        // `credit` is a module the plan has but the binary does not: a path
        // with no service behind it must 404 rather than be proxied nowhere.
        let (status, _) = get("/api/v1/credit/loans").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn the_spec_and_its_viewer_are_reachable_without_signing_in() {
        // A reader has to see what to call before they have anything to call
        // it with. The spec describes the surface, never the data behind it.
        let (status, body) = get("/openapi.json").await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            body.contains("/api/v1/auth/login"),
            "the spec is empty or wrong: {}",
            &body[..body.len().min(200)]
        );

        let (status, _) = get("/docs/").await;
        assert_eq!(status, StatusCode::OK, "the viewer is not being served");
    }

    #[tokio::test]
    async fn the_modules_are_listed_with_whether_each_runs() {
        let (status, body) = get("/api/v1/modules").await;
        assert_eq!(status, StatusCode::OK);
        let json: serde_json::Value = serde_json::from_str(&body).expect("json");
        let imports = json["modules"]
            .as_array()
            .and_then(|modules| modules.iter().find(|module| module["name"] == "imports"))
            .expect("imports is listed");
        assert!(imports["on"].is_boolean());
        // The installation itself is not a module anyone switches off.
        assert!(
            json["modules"]
                .as_array()
                .is_some_and(|modules| modules.iter().all(|module| module["name"] != "ledger"))
        );
    }

    #[tokio::test]
    async fn a_service_that_does_not_answer_is_said_not_to_be_ready() {
        // Nothing listens where these tests' services are supposed to be, and
        // the installation still says what it is.
        let nowhere = SocketAddr::from(([127, 0, 0, 1], 1));
        let peers = Peers::local(crate::service::Service::routed().iter().map(|&service| (service, nowhere, nowhere)));
        let (status, body) = get_from(&peers, "/api/v1/installation").await;
        assert_eq!(status, StatusCode::OK);
        let installation: super::Installation = serde_json::from_str(&body).expect("json");
        assert_eq!(installation.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(installation.services.len(), crate::service::Service::running().len());
        assert!(installation.services.iter().all(|service| !service.ready), "{body}");
    }

    #[test]
    fn a_switched_off_module_says_so_in_a_code_a_screen_can_read() {
        use axum::response::IntoResponse;
        let response = super::switched_off(crate::service::Service::Imports).into_response();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_service_behind_the_gateway_is_not_served_without_a_session() {
        // Everything behind here is one person's finances. Before this check
        // existed, `market` answered anyone on the network - found by running
        // it, not by a test.
        let (status, _) = get("/api/v1/market/instruments").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn signing_in_does_not_itself_need_a_session() {
        // identity is exempt, or there would be no way to obtain the session
        // every other path demands. It is not running here, so 502 is the
        // proof the request was forwarded rather than refused.
        let (status, _) = get("/api/v1/auth/login").await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
    }

    #[tokio::test]
    async fn a_routed_path_reaches_the_proxy_rather_than_the_fallback() {
        // identity is not running here, so the answer is 502 - which is the
        // point: a 404 would mean the request never left the gateway.
        let (status, _) = get("/api/v1/auth/me").await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
    }

    #[test]
    fn routing_covers_every_service_prefix_and_nothing_else() {
        assert!(is_routed(&Uri::from_static("/api/v1/auth/login")));
        assert!(is_routed(&Uri::from_static("/api/v1/ledger/accounts")));
        assert!(is_routed(&Uri::from_static("/api/v1/imports/documents")));
        assert!(is_routed(&Uri::from_static("/api/v1/portfolio/positions")));
        assert!(!is_routed(&Uri::from_static("/api/v1/credit/loans")));
        // The prefix must be a whole segment: a service called `auth` must not
        // capture `/api/v1/authority/...`.
        assert!(!is_routed(&Uri::from_static("/api/v1/authority/x")));
    }

    #[test]
    fn connection_headers_are_not_passed_on() {
        assert!(is_hop_by_hop("Connection"));
        assert!(is_hop_by_hop("transfer-encoding"));
        // Content-Length is set from the body actually being sent; a copied one
        // can disagree with it and truncate the request.
        assert!(is_hop_by_hop("Content-Length"));
        // Host would tell the service the gateway's public name.
        assert!(is_hop_by_hop("host"));

        assert!(!is_hop_by_hop("cookie"), "the session cookie must survive the hop");
        assert!(!is_hop_by_hop("content-type"));
        assert!(!is_hop_by_hop("authorization"));
    }
}
