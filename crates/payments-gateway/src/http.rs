use crate::{
    committee::{RemoteCommittee, THRESHOLD},
    coordinator::{Admission, Coordinator, PaymentReceipt},
    crawl_limits::CrawlLimits,
    display_hex,
    registry::key,
    settlement::EvmMerkleSettlement,
    x402::{self, Authorization, Challenge, Payload, PaymentResponse, Resource},
    Error, Result,
};
use axum::{
    body::to_bytes,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Request, State},
    http::{header::RETRY_AFTER, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use commonware_codec::{Copying, Decode, Encode};
use commonware_cryptography::{ed25519::PrivateKey, Sha256, Signer};
use payments_client::{Map, Namespace, SignedRequest};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256 as TokenHash};
use std::{
    collections::BTreeMap,
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::{
    sync::{Mutex, RwLock},
    task::JoinSet,
};

const HEALTH_TTL: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub struct App {
    coordinator: Arc<Mutex<Coordinator>>,
    state_refresh: Arc<Mutex<()>>,
    remote_committee: Option<Arc<RemoteCommittee>>,
    committee_health: Arc<Mutex<Option<(Instant, usize)>>>,
    admissions: Arc<RwLock<()>>,
    origin: String,
    public_origin: Option<String>,
    control_token: Option<[u8; 32]>,
    crawl_limits: Arc<CrawlLimits>,
    trust_crawl_proxy: bool,
    auto_close: Option<Duration>,
    sim: Arc<Simulator>,
    withdrawal_signers: Arc<BTreeMap<String, EvmMerkleSettlement>>,
    upstreams: Option<Arc<crate::proxy::Upstreams>>,
}

struct Simulator {
    keys: BTreeMap<String, PrivateKey>,
    agent_locks: BTreeMap<String, Mutex<()>>,
    namespace: Namespace,
    run_lock: Mutex<()>,
}

impl App {
    pub fn new(
        coordinator: Coordinator,
        origin: String,
        keys: BTreeMap<String, PrivateKey>,
        namespace: &[u8],
    ) -> Result<Self> {
        let url =
            reqwest::Url::parse(&origin).map_err(|_| Error::Invalid("invalid gateway origin"))?;
        if url.scheme() != "http"
            || !matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"))
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(Error::Invalid("use a local HTTP origin for the demo"));
        }
        for (id, signer) in &keys {
            let agent = coordinator
                .registry()
                .agents
                .get(id)
                .ok_or(Error::Invalid("unknown simulator key"))?;
            if signer.public_key() != key(&agent.public_key)? {
                return Err(Error::Invalid("simulator key does not match registry"));
            }
        }
        let agent_locks = keys.keys().map(|id| (id.clone(), Mutex::new(()))).collect();
        Ok(Self {
            remote_committee: coordinator.remote_committee(),
            coordinator: Arc::new(Mutex::new(coordinator)),
            state_refresh: Arc::default(),
            committee_health: Arc::default(),
            admissions: Arc::default(),
            origin: origin.trim_end_matches('/').into(),
            public_origin: None,
            control_token: None,
            crawl_limits: Arc::new(CrawlLimits::new(20_000)),
            trust_crawl_proxy: false,
            auto_close: None,
            sim: Arc::new(Simulator {
                keys,
                agent_locks,
                namespace: Namespace::new(namespace),
                run_lock: Mutex::new(()),
            }),
            withdrawal_signers: Arc::default(),
            upstreams: None,
        })
    }

    pub async fn watch_forced_exits(&self, interval: Duration) {
        let mut ticker = tokio::time::interval(interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            if let Err(error) = self.check_forced_exits().await {
                eprintln!("forced-exit watcher: {error}");
            }
        }
    }

    /// Settles on a timer so accepted payments do not wait for a manual close.
    pub async fn auto_settle(&self, interval: Duration) {
        let mut ticker = tokio::time::interval(interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await;
        loop {
            ticker.tick().await;
            if let Err(error) = self.settle_due().await {
                eprintln!("auto-settle: {error}");
            }
        }
    }

    pub async fn settle_due(&self) -> Result<()> {
        let _fence = self.admissions.write().await;
        self.coordinator.lock().await.settle_due().await
    }

    async fn check_forced_exits(&self) -> Result<()> {
        let poll = self.coordinator.lock().await.forced_exit_poll();
        let Some(poll) = poll else { return Ok(()) };
        let mut reads = JoinSet::new();
        for payer in poll.payers {
            let settlement = Arc::clone(&poll.settlement);
            reads.spawn(async move { settlement.forced_withdraw_requested(payer).await });
        }
        let mut read_error = None;
        while let Some(result) = reads.join_next().await {
            match result.map_err(|_| Error::Conflict("forced-exit poll task failed"))? {
                Ok(true) => {
                    let _fence = self.admissions.write().await;
                    return self
                        .coordinator
                        .lock()
                        .await
                        .close_for_forced_exit(poll.epoch)
                        .await;
                }
                Ok(false) => (),
                Err(error) => read_error = Some(error),
            }
        }
        read_error.map_or(Ok(()), Err)
    }

    async fn check_first_payment_forced_exit(&self, auth: &Authorization) -> Result<()> {
        let check = self.coordinator.lock().await.first_payment_exit_check(auth);
        if let Some((settlement, payer)) = check {
            if let Some(funding) = settlement.payer_escrow(payer).await? {
                if funding.forced_at != 0 {
                    return Err(Error::Conflict("payer has a forced withdrawal pending"));
                }
                let amount = auth
                    .accepted
                    .amount
                    .parse::<u64>()
                    .map_err(|_| Error::Invalid("invalid payment amount"))?;
                if amount > funding.balance.saturating_sub(funding.soft_amount) {
                    return Err(Error::Conflict("insufficient payer escrow"));
                }
            }
        }
        Ok(())
    }

    pub fn with_withdrawal_signers(
        mut self,
        signers: BTreeMap<String, EvmMerkleSettlement>,
    ) -> Self {
        self.withdrawal_signers = Arc::new(signers);
        self
    }

    pub fn with_upstreams(mut self, upstreams: crate::proxy::Upstreams) -> Self {
        self.upstreams = Some(Arc::new(upstreams));
        self
    }

    pub fn with_public_origin(mut self, origin: &str) -> Result<Self> {
        let url =
            reqwest::Url::parse(origin).map_err(|_| Error::Invalid("invalid public origin"))?;
        if url.scheme() != "https"
            || url.host_str().is_none()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(Error::Invalid("public origin must be a bare HTTPS origin"));
        }
        self.public_origin = Some(url.origin().ascii_serialization());
        Ok(self)
    }

    pub fn with_control_token(mut self, token: &str) -> Result<Self> {
        if !(32..=256).contains(&token.len())
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(Error::Invalid(
                "control token must be 32–256 URL-safe characters",
            ));
        }
        self.control_token = Some(TokenHash::digest(token).into());
        Ok(self)
    }

    pub fn with_public_crawl_spend_cap(mut self, cap: u64) -> Self {
        self.crawl_limits = Arc::new(CrawlLimits::new(cap));
        self
    }

    pub fn with_auto_close(mut self, interval: Duration) -> Self {
        self.auto_close = Some(interval);
        self
    }

    pub fn with_trusted_crawl_proxy(mut self) -> Self {
        self.trust_crawl_proxy = true;
        self
    }
}

pub fn router(app: App) -> Router {
    Router::new()
        .route("/api/simulate", post(simulate))
        .route("/api/epochs/close", post(close_epoch))
        .route("/api/challenge/simulate", post(simulate_challenge))
        .route("/api/challenge/attest", post(attest_challenge))
        .route("/api/payers/{agent}/withdraw", post(withdraw))
        .route("/api/epochs/{epoch}/claim", post(claim))
        .route("/api/epochs/{epoch}/claim-batch", post(claim_batch))
        .route_layer(middleware::from_fn_with_state(
            app.clone(),
            require_control_header,
        ))
        .route("/", get(index))
        .route("/dashboard", get(dashboard))
        .route("/docs", get(docs))
        .route("/assets/explorer.js", get(explorer_script))
        .route(
            "/api/crawl",
            post(interactive_crawl).layer(middleware::from_fn_with_state(
                app.clone(),
                limit_public_crawl,
            )),
        )
        .route("/crawl/{publisher}/{*page}", get(crawl))
        .route("/api/state", get(state))
        .route("/healthz", get(healthz))
        .route("/api/da/context", get(da_context))
        .route("/api/da/{epoch}", get(da_by_epoch))
        .route("/api/da/by-hash/{hash}", get(da_by_hash))
        .layer(DefaultBodyLimit::max(2_048))
        .with_state(app)
}

async fn healthz(State(app): State<App>) -> impl IntoResponse {
    let Some(committee) = app.remote_committee.as_ref() else {
        return (
            StatusCode::OK,
            Json(json!({"ok":true,"committee_mode":"local"})),
        );
    };
    let mut cached = app.committee_health.lock().await;
    let healthy = match *cached {
        Some((checked_at, healthy)) if checked_at.elapsed() < HEALTH_TTL => healthy,
        _ => {
            let healthy = committee.healthy_validators().await;
            *cached = Some((Instant::now(), healthy));
            healthy
        }
    };
    let ok = healthy >= THRESHOLD;
    let status = if ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        Json(
            json!({"ok":ok,"committee_mode":"remote","healthy_validators":healthy,"threshold":THRESHOLD}),
        ),
    )
}

async fn da_context(State(app): State<App>) -> impl IntoResponse {
    Json(app.coordinator.lock().await.clearing_context())
}

async fn da_by_epoch(State(app): State<App>, Path(epoch): Path<u64>) -> Result<impl IntoResponse> {
    Ok(Json(app.coordinator.lock().await.da_bundle(epoch)?))
}

async fn da_by_hash(State(app): State<App>, Path(hash): Path<String>) -> Result<impl IntoResponse> {
    Ok(Json(
        app.coordinator
            .lock()
            .await
            .da_bundle_by_hash(crate::da::decode_hash(&hash)?)?,
    ))
}

fn has_control_header(headers: &HeaderMap, token: Option<[u8; 32]>) -> bool {
    let mut headers = headers.get_all("x-bajillion-control").iter();
    headers.next().is_some_and(|value| match token {
        Some(expected) => {
            let candidate: [u8; 32] = TokenHash::digest(value.as_bytes()).into();
            bool::from(candidate.ct_eq(&expected))
        }
        None => value == "1",
    }) && headers.next().is_none()
}

fn is_public_crawl(app: &App, headers: &HeaderMap) -> bool {
    app.control_token.is_none() || !has_control_header(headers, app.control_token)
}

async fn limit_public_crawl(State(app): State<App>, request: Request, next: Next) -> Response {
    if is_public_crawl(&app, request.headers()) {
        let forwarded = app
            .trust_crawl_proxy
            .then(|| {
                request
                    .headers()
                    .get_all("x-forwarded-for")
                    .iter()
                    .next_back()
                    .and_then(|header| header.to_str().ok())
                    .and_then(|value| value.rsplit(',').next())
                    .and_then(|ip| ip.trim().parse::<IpAddr>().ok())
            })
            .flatten();
        let peer = request
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map(|addr| addr.0.ip());
        if let Err(error) = app
            .crawl_limits
            .request(forwarded.or(peer).map(|ip| ip.to_canonical()))
        {
            return error.into_response();
        }
    }
    next.run(request).await
}

async fn require_control_header(State(app): State<App>, request: Request, next: Next) -> Response {
    if !has_control_header(request.headers(), app.control_token) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":if app.control_token.is_some() {
                "demo controls require a valid control token"
            } else {
                "demo controls require X-Bajillion-Control: 1"
            }})),
        )
            .into_response();
    }
    next.run(request).await
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, detail) = match self {
            Self::Invalid(_) => (StatusCode::BAD_REQUEST, self.to_string()),
            Self::NotFound(_) => (StatusCode::NOT_FOUND, self.to_string()),
            Self::Conflict(_) => (StatusCode::CONFLICT, self.to_string()),
            Self::RateLimited {
                reason,
                retry_after,
            } => {
                return (
                    StatusCode::TOO_MANY_REQUESTS,
                    [(RETRY_AFTER, retry_after.to_string())],
                    Json(json!({"error":reason})),
                )
                    .into_response()
            }
            Self::Settlement(_) => (StatusCode::BAD_GATEWAY, self.to_string()),
            _ => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not persist or encode response".into(),
            ),
        };
        (status, Json(json!({"error":detail}))).into_response()
    }
}

async fn index() -> Html<&'static str> {
    Html(include_str!("../static/landing.html"))
}

async fn dashboard() -> Html<&'static str> {
    Html(include_str!("../static/index.html"))
}

async fn docs() -> Html<&'static str> {
    Html(include_str!("../static/docs.html"))
}

async fn explorer_script() -> impl IntoResponse {
    (
        [("content-type", "text/javascript; charset=utf-8")],
        include_str!("../static/explorer.js"),
    )
}

async fn crawl(
    State(app): State<App>,
    Path((publisher, page)): Path<(String, String)>,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    headers: HeaderMap,
) -> Result<Response> {
    let upstream = app
        .upstreams
        .as_ref()
        .filter(|upstreams| upstreams.contains(&publisher));
    let raw_page = uri.path().splitn(4, '/').nth(3).unwrap_or_default();
    let valid_page = if upstream.is_some() {
        let escaped = raw_page.to_ascii_lowercase();
        !escaped.contains("%2f")
            && page.split('/').all(|segment| {
                !segment.is_empty()
                    && segment != "."
                    && segment != ".."
                    && !segment.contains('\\')
                    && !segment.chars().any(char::is_control)
            })
    } else {
        valid_slug(&page)
    };
    if !valid_slug(&publisher) || !valid_page {
        return Err(Error::Invalid("invalid crawl path"));
    }
    let path = uri
        .path_and_query()
        .ok_or(Error::Invalid("missing crawl path"))?
        .as_str();
    let coordinator = app.coordinator.lock().await;
    let publisher_info = coordinator
        .registry()
        .publishers
        .get(&publisher)
        .ok_or(Error::NotFound("publisher"))?;
    let article = if upstream.is_some() {
        String::new()
    } else {
        article(&publisher_info.name, &publisher, &page)
    };
    if headers.get_all(x402::SIGNATURE).iter().count() > 1 {
        return Err(Error::Invalid("multiple payment signature headers"));
    }
    match headers.get(x402::SIGNATURE) {
        None => {
            let challenge = crawl_quote(&app, &coordinator, &publisher, path, upstream.is_some())?;
            with_header(
                (
                    StatusCode::PAYMENT_REQUIRED,
                    Json(json!({"error":"payment required"})),
                )
                    .into_response(),
                x402::REQUIRED,
                &x402::encode(&challenge)?,
            )
        }
        Some(encoded) => {
            let auth = x402::decode(
                encoded
                    .to_str()
                    .map_err(|_| Error::Invalid("invalid payment signature header"))?,
            )?;
            drop(coordinator);
            let record = tokio::spawn(admit(
                app.clone(),
                publisher.clone(),
                path.to_owned(),
                article,
                auth,
                false,
            ))
            .await
            .map_err(|_| Error::Conflict("payment admission task unavailable"))??;
            paid_page(&app, &publisher, raw_page, uri.query(), record).await
        }
    }
}

fn crawl_quote(
    app: &App,
    coordinator: &Coordinator,
    publisher: &str,
    path: &str,
    proxy: bool,
) -> Result<Challenge> {
    Ok(Challenge {
        x402_version: 2,
        resource: Resource {
            url: format!(
                "{}{}",
                app.public_origin.as_deref().unwrap_or(&app.origin),
                path
            ),
            mime_type: if proxy {
                "application/octet-stream"
            } else {
                "text/html"
            }
            .into(),
        },
        accepts: vec![coordinator.quote(publisher, path)?],
    })
}

async fn paid_page(
    app: &App,
    publisher: &str,
    page: &str,
    query: Option<&str>,
    record: crate::journal::Accepted,
) -> Result<Response> {
    let response = if let Some(upstream) = app.upstreams.as_ref().filter(|u| u.contains(publisher))
    {
        upstream.get(publisher, &format!("/{page}"), query).await
    } else {
        Html(record.page).into_response()
    };
    with_header(response, x402::RESPONSE, &record.payment_response)
}

async fn admit(
    app: App,
    publisher: String,
    path: String,
    article: String,
    auth: Authorization,
    public: bool,
) -> Result<crate::journal::Accepted> {
    app.check_first_payment_forced_exit(&auth).await?;
    let _admissions = app.admissions.read().await;
    loop {
        let admission = {
            let mut coordinator = app.coordinator.lock().await;
            if public
                && coordinator.public_crawl_capacity(&auth.payload.agent_id)?
                    < auth
                        .accepted
                        .amount
                        .parse::<u64>()
                        .map_err(|_| Error::Invalid("bad quote amount"))?
            {
                return Err(Error::RateLimited {
                    reason: "This crawler's public allowance is reserved; choose another crawler.",
                    retry_after: 86_400,
                });
            }
            coordinator.reserve(&publisher, &path, &article, auth.clone())?
        };
        match admission {
            Admission::Replay(record) => return Ok(*record),
            Admission::Pending(mut ready) => {
                let _ = ready.changed().await;
            }
            Admission::Reserved(reservation) => {
                let key = auth.payload.idempotency_key.clone();
                let (key, started, result) =
                    tokio::task::spawn_blocking(move || reservation.dispatch())
                        .await
                        .unwrap_or_else(|_| {
                            (
                                key,
                                Instant::now(),
                                Err(std::io::Error::other("payment lane dispatch unavailable")
                                    .into()),
                            )
                        });
                return app.coordinator.lock().await.publish(&key, started, result);
            }
        }
    }
}

fn with_header(mut response: Response, name: &'static str, value: &str) -> Result<Response> {
    response.headers_mut().insert(
        name,
        HeaderValue::from_str(value)
            .map_err(|_| Error::Invalid("could not encode payment header"))?,
    );
    response
        .headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-store"));
    Ok(response)
}

fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn sample_article(publisher: &str) -> (&'static str, &'static str) {
    match publisher {
        "city-desk" => ("A new timetable for the river line", "The city is testing more frequent weekday trains on the river line. Published data compares 15-minute headways with last year's 22-minute median."),
        "field-notes" => ("Survey tracks the spring bird migration", "Volunteers logged 1,284 sightings across eight wetland sites in April. Counts are provisional pending independent review of audio identifications."),
        "market-wire" => ("Regional growers revise harvest forecast", "Growers estimate a 6% increase in wholesale apple supply after a mild winter. The outlook excludes two counties awaiting June crop reports."),
        "science-review" => ("A longer record of coastal temperatures", "Researchers combine archival ship logs with modern sensors to reconstruct seasonal trends. Their public dataset separates measurements from interpolated values."),
        "tech-brief" => ("Library releases its digital archive index", "The public index catalogs 30,000 documents by publication date and neighborhood. Original scans remain available through the city's open records collection."),
        _ => ("Publisher report", "This sample article is served only after the crawler's authorization is recorded."),
    }
}

fn article(name: &str, publisher: &str, page: &str) -> String {
    let (title, copy) = sample_article(publisher);
    let name = name
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>{title}</title><article><header><p>{name} | {page}</p><h1>{title}</h1></header><p>{copy}</p></article></html>")
}

async fn state(State(app): State<App>) -> impl IntoResponse {
    if let Ok(flight) = app.state_refresh.clone().try_lock_owned() {
        let reader = app.coordinator.lock().await.stale_state_reader();
        if let Some(reader) = reader {
            let app = app.clone();
            let _ = tokio::spawn(async move {
                let _flight = flight;
                let snapshot = reader.read().await;
                let mut timing = None;
                if snapshot.needs_forced_exit_timing() {
                    if let Some(signer) = app.withdrawal_signers.values().next() {
                        timing = signer.forced_exit_timing().await.ok();
                    }
                }
                app.coordinator.lock().await.refresh_state(snapshot, timing);
            })
            .await;
        }
    }
    let mut state = app.coordinator.lock().await.state();
    state["control_token_required"] = json!(app.control_token.is_some());
    state["auto_close_secs"] = json!(app.auto_close.map(|interval| interval.as_secs()));
    if let Some(publishers) = state["publishers"].as_array_mut() {
        for publisher in publishers {
            let proxy = publisher["id"].as_str().is_some_and(|id| {
                app.upstreams
                    .as_ref()
                    .is_some_and(|upstreams| upstreams.contains(id))
            });
            publisher["deliveryMode"] = json!(if proxy { "proxy" } else { "mock" });
        }
    }
    state["withdrawal_demo_enabled"] = json!(!app.withdrawal_signers.is_empty());
    Json(state)
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Withdrawal {
    Soft { amount: u64 },
    Claim,
    RequestForced,
    ExecuteForced,
}

async fn withdraw(
    State(app): State<App>,
    Path(agent): Path<String>,
    Json(request): Json<Withdrawal>,
) -> Result<impl IntoResponse> {
    let signer = app
        .withdrawal_signers
        .get(&agent)
        .ok_or(Error::NotFound("withdrawal demo signer"))?;
    let fence = app.admissions.write().await;
    let mut coordinator = app.coordinator.lock().await;
    let requested = matches!(request, Withdrawal::RequestForced);
    let hash = match request {
        Withdrawal::Soft { amount } => {
            signer
                .request_soft_withdraw(coordinator.soft_withdraw_amount(&agent, amount).await?)
                .await?
        }
        Withdrawal::Claim => signer.claim_withdrawal().await?,
        Withdrawal::RequestForced => signer.request_forced_withdraw().await?,
        Withdrawal::ExecuteForced => signer.execute_forced_withdraw().await?,
    };
    let _ = coordinator.refresh_escrow_balance().await;
    drop(coordinator);
    drop(fence);
    if requested {
        if let Err(error) = app.check_forced_exits().await {
            eprintln!("forced-exit request settlement: {error}");
        }
    }
    Ok(Json(json!({"txHash":hash})))
}

async fn simulate_challenge(State(app): State<App>) -> Result<impl IntoResponse> {
    Ok(Json(app.coordinator.lock().await.simulate_omission()?))
}

#[derive(Deserialize)]
struct ChallengeInput {
    epoch: u64,
    receipt: String,
}

async fn attest_challenge(
    State(app): State<App>,
    Json(input): Json<ChallengeInput>,
) -> Result<impl IntoResponse> {
    let (report, attestation) = app
        .coordinator
        .lock()
        .await
        .attest_challenge(input.epoch, input.receipt)
        .await?;
    Ok(Json(json!({"report":report,"attestation":attestation})))
}

async fn close_epoch(State(app): State<App>) -> Result<impl IntoResponse> {
    let _fence = app.admissions.write().await;
    let result = app.coordinator.lock().await.close_epoch().await?;
    Ok(Json(match result {
        Some((manifest, hash)) => {
            json!({"epoch":manifest.epoch,"status":"ROOT_COMMITTED","txHash":hash,
            "claimRoot":display_hex(&manifest.claim_root),"matrixRoot":display_hex(&manifest.matrix_root),
            "totalPayout":manifest.total_payout.to_string(),"activePairs":manifest.active_pairs})
        }
        None => json!({"status":"SKIPPED_EMPTY"}),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaimRequest {
    publisher_id: String,
}

async fn claim(
    State(app): State<App>,
    Path(epoch): Path<u64>,
    Json(body): Json<ClaimRequest>,
) -> Result<impl IntoResponse> {
    let hashes = app
        .coordinator
        .lock()
        .await
        .claim(epoch, Some(&body.publisher_id))
        .await?;
    Ok(Json(json!({"epoch":epoch,"txHashes":hashes})))
}

async fn claim_batch(State(app): State<App>, Path(epoch): Path<u64>) -> Result<impl IntoResponse> {
    let hashes = app.coordinator.lock().await.claim(epoch, None).await?;
    Ok(Json(json!({"epoch":epoch,"txHashes":hashes})))
}

#[derive(Deserialize)]
struct Simulation {
    requests: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InteractiveCrawl {
    agent_id: String,
    publisher_id: String,
    page: String,
}

async fn interactive_crawl(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<InteractiveCrawl>,
) -> Result<impl IntoResponse> {
    if !valid_slug(&input.publisher_id) || !valid_slug(&input.page) {
        return Err(Error::Invalid("invalid crawl path"));
    }
    Ok(Json(
        paid_fetch(
            &app,
            &input.agent_id,
            &input.publisher_id,
            &input.page,
            is_public_crawl(&app, &headers),
        )
        .await?,
    ))
}

async fn simulate(
    State(app): State<App>,
    body: Option<Json<Simulation>>,
) -> Result<impl IntoResponse> {
    let count = body.and_then(|Json(b)| b.requests).unwrap_or(60);
    if !(1..=100).contains(&count) {
        return Err(Error::Invalid("simulate 1 to 100 requests"));
    }
    let _guard = app
        .sim
        .run_lock
        .try_lock()
        .map_err(|_| Error::Conflict("simulation already running"))?;
    let plans = {
        let coordinator = app.coordinator.lock().await;
        let publishers: Vec<_> = coordinator.registry().publishers.iter().collect();
        let mut remaining = coordinator.swarm_capacity();
        let mut plans: Vec<_> = app
            .sim
            .keys
            .keys()
            .filter_map(|agent| {
                let cap = coordinator.swarm_payer_capacity(agent);
                publishers
                    .iter()
                    .any(|(_, p)| p.price_tinybars <= cap.min(remaining))
                    .then_some((agent.clone(), cap, Vec::new()))
            })
            .collect();
        let mut scheduled = 0;
        for round in 0..count {
            let before = scheduled;
            for (worker, (_, cap, crawls)) in plans.iter_mut().enumerate() {
                let publisher = (0..publishers.len())
                    .map(|i| publishers[(round + worker + i) % publishers.len()])
                    .find(|(_, p)| p.price_tinybars <= (*cap).min(remaining));
                if let Some((id, publisher)) = publisher {
                    *cap -= publisher.price_tinybars;
                    remaining -= publisher.price_tinybars;
                    crawls.push((id.clone(), scheduled));
                    scheduled += 1;
                    if scheduled == count {
                        break;
                    }
                }
            }
            if scheduled == count || scheduled == before {
                break;
            }
        }
        if scheduled == 0 {
            return Err(Error::Conflict("no eligible payers for swarm crawls"));
        }
        plans
    };
    let mut workers = JoinSet::new();
    let started = Instant::now();
    for (agent, _, crawls) in plans {
        let app = app.clone();
        workers.spawn(async move {
            let mut latencies = Vec::new();
            for (publisher, i) in crawls {
                let call = Instant::now();
                paid_fetch(&app, &agent, &publisher, &format!("article-{i}"), false).await?;
                latencies.push(call.elapsed().as_secs_f64() * 1_000.0);
            }
            Ok::<_, Error>(latencies)
        });
    }
    let mut latencies = Vec::new();
    while let Some(result) = workers.join_next().await {
        latencies.extend(result.map_err(|_| Error::Conflict("simulation worker failed"))??);
    }
    latencies.sort_by(f64::total_cmp);
    let p99 = (latencies.len() * 99).div_ceil(100) - 1;
    Ok(Json(
        json!({"paid":latencies.len(),"elapsedMs":started.elapsed().as_secs_f64()*1_000.0,
        "p50Ms":latencies[(latencies.len()-1)/2],"p99Ms":latencies[p99],"state":app.coordinator.lock().await.state()}),
    ))
}

async fn paid_fetch(
    app: &App,
    agent: &str,
    publisher: &str,
    page: &str,
    public: bool,
) -> Result<serde_json::Value> {
    let proxy = app
        .upstreams
        .as_ref()
        .is_some_and(|u| u.contains(publisher));
    let path = format!("/crawl/{publisher}/{page}");
    let (quote, auth, request, operator, payer, payee, record) = {
        let (app, agent, publisher, page, path) = (
            app.clone(),
            agent.to_owned(),
            publisher.to_owned(),
            page.to_owned(),
            path.clone(),
        );
        // Complete admission even if the HTTP caller disconnects after dispatch.
        tokio::spawn(async move {
            let signer = app
                .sim
                .keys
                .get(&agent)
                .ok_or(Error::NotFound("simulator agent"))?;
            let _agent = app.sim.agent_locks[&agent].lock().await;
            let payer = signer.public_key();
            let (quote, operator, payee, latest, previous, article) = {
                let c = app.coordinator.lock().await;
                let p = c
                    .registry()
                    .publishers
                    .get(&publisher)
                    .ok_or(Error::NotFound("publisher"))?;
                let (latest, previous) = c.sender_anchor(&payer);
                let article = if proxy {
                    String::new()
                } else {
                    article(&p.name, &publisher, &page)
                };
                (
                    crawl_quote(&app, &c, &publisher, &path, proxy)?,
                    c.operator_key(),
                    key(&p.public_key)?,
                    latest,
                    previous,
                    article,
                )
            };
            let accepted = quote.accepts[0].clone();
            let amount = accepted
                .amount
                .parse()
                .map_err(|_| Error::Invalid("bad quote amount"))?;
            let spend = public
                .then(|| app.crawl_limits.reserve(amount))
                .transpose()?;
            let batch = Map::new([(payee.clone(), amount)])
                .map_err(|_| Error::Invalid("bad payment amount"))?;
            let request = SignedRequest::states::<Sha256>(
                accepted.extra.epoch,
                payer.clone(),
                batch,
                latest.as_ref().map(|(s, p)| (s, p)),
                &previous,
            )
            .map_err(|_| Error::Conflict("could not construct signed crawl payment"))?
            .sign(signer, &app.sim.namespace);
            let auth = Authorization {
                x402_version: 2,
                payload: Payload {
                    quote_id: accepted.extra.quote_id.clone(),
                    idempotency_key: hex::encode(rand::random::<[u8; 16]>()),
                    agent_id: agent,
                    request_b64: x402::base64(request.encode()),
                },
                accepted,
            };
            let record = admit(app.clone(), publisher, path, article, auth.clone(), public).await?;
            if let Some(spend) = spend {
                spend.commit();
            }
            Ok::<_, Error>((quote, auth, request, operator, payer, payee, record))
        })
        .await
        .map_err(|_| Error::Conflict("payment admission task unavailable"))??
    };
    let result: PaymentResponse = x402::decode(&record.payment_response)?;
    let receipt_bytes = x402::unbase64(&result.extra.receipt_b64, 2_048)?;
    let receipt = PaymentReceipt::decode_cfg(Copying(&receipt_bytes), &())
        .map_err(|_| Error::Invalid("invalid response receipt"))?;
    if !result.success
        || receipt.state.account != payer
        || receipt.receiver != payee
        || receipt.state.epoch != request.epoch
        || receipt.state.payments != request.payments
        || result.extra.acknowledgement_b64 != x402::base64(receipt.acknowledgement.encode())
        || !receipt.verify::<Sha256>(&app.sim.namespace, &operator)
    {
        return Err(Error::Conflict("crawl receipt verification failed"));
    }
    let response = paid_page(app, publisher, page, None, record).await?;
    let publisher_status = response.status();
    let plain_text = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.split(';').next() == Some("text/plain"));
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .map_err(|_| Error::Conflict("could not read paid page"))?;
    let article_preview = if !publisher_status.is_success() {
        None
    } else if !proxy {
        let (title, copy) = sample_article(publisher);
        Some(format!("{title}\n{copy}"))
    } else if plain_text {
        Some(String::from_utf8_lossy(&bytes).chars().take(400).collect())
    } else {
        None
    };
    let approval_ms = app
        .coordinator
        .lock()
        .await
        .crawl_approval_ms(&result.commitment_id);
    Ok(json!({"agentId":agent,"publisherId":publisher,"path":path,
        "paymentRequired":quote,"paymentSignature":auth,"paymentResponse":result,"receiptVerified":true,
        "approvalMs":approval_ms,"articlePreview":article_preview,"publisherStatus":publisher_status.as_u16(),
        "receipt":{"epoch":receipt.state.epoch,"cumulativeAmount":receipt.amount.to_string(),
            "payer":x402::base64(receipt.state.account.encode()),"receiver":x402::base64(receipt.receiver.encode()),
            "paymentsRoot":display_hex(receipt.state.payments.as_ref()),"position":receipt.position}}))
}
