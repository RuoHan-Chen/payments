use async_trait::async_trait;
use commonware_codec::{Copying, Decode, Encode};
use commonware_cryptography::{ed25519::PrivateKey, Sha256, Signer};
use payments_client::{Map, Namespace, SignedRequest};
use payments_commonware::approval::SenderState;
use payments_gateway::{
    audit::{AuditAttempt, AuditRecord, AuditSink},
    committee::{RemoteCommittee, ValidatorCommittee},
    coordinator::{Coordinator, PaymentReceipt},
    da::DaCloseBundle,
    display_hex,
    http::{router, App},
    journal::{Event, Journal},
    merkle::keccak,
    parse_hex,
    proxy::Upstreams,
    registry::{key, key_bytes, Agent, Publisher, Registry},
    settlement::{
        EvmMerkleSettlement, MockSettlementAdapter, NetworkInfo, NoopAuditSink, PayerEscrow,
        PublishedClose, SettlementAdapter,
    },
    x402::{self, Authorization, Challenge, Payload, PaymentResponse},
    Address, Error, Manifest, Payout, Result,
};
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::{poll_fn, Future},
    net::SocketAddr,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    task::Poll,
    time::Duration,
};

const NAMESPACE: &[u8] = b"bajillion-gateway-integration";
const PUBLISHERS: [&str; 5] = [
    "city-desk",
    "field-notes",
    "market-wire",
    "science-review",
    "tech-brief",
];

fn operator() -> PrivateKey {
    PrivateKey::from_seed(167)
}
fn agent() -> PrivateKey {
    PrivateKey::from_seed(89)
}

const TEST_PAYER_KEY: [u8; 32] = [41; 32];

fn payer_address() -> Address {
    let secret = secp256k1::SecretKey::from_slice(&TEST_PAYER_KEY).unwrap();
    let public = secp256k1::PublicKey::from_secret_key(&secp256k1::Secp256k1::new(), &secret)
        .serialize_uncompressed();
    keccak(&public[1..])[12..].try_into().unwrap()
}

fn registry() -> Registry {
    let agents = BTreeMap::from([(
        "agent".into(),
        Agent {
            name: "Test agent".into(),
            public_key: key_bytes(&agent().public_key()),
            payer_address: payer_address(),
            budget_tinybars: 10_000,
        },
    )]);
    let publishers = PUBLISHERS
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let mut payout = [0; 20];
            payout[18] = 5;
            payout[19] = i as u8;
            (
                (*id).into(),
                Publisher {
                    name: id.to_string(),
                    domain: format!("{id}.example"),
                    price_tinybars: 10 + i as u64,
                    public_key: key_bytes(&PrivateKey::from_seed(i as u64 + 101).public_key()),
                    payout,
                },
            )
        })
        .collect();
    Registry { agents, publishers }
}

fn coordinator(path: &Path, settlement: Arc<dyn SettlementAdapter>) -> Coordinator {
    audited_coordinator(path, settlement, Arc::new(NoopAuditSink))
}

fn copy_gateway_state(from: &Path, to: &Path) {
    std::fs::copy(from, to).unwrap();
    copy_lane_wals(from, to);
}

fn copy_lane_wals(from: &Path, to: &Path) {
    let dst = to.with_extension("lanes");
    std::fs::create_dir(&dst).unwrap();
    for item in std::fs::read_dir(from.with_extension("lanes")).unwrap() {
        let item = item.unwrap();
        std::fs::copy(item.path(), dst.join(item.file_name())).unwrap();
    }
}

fn audited_coordinator(
    path: &Path,
    settlement: Arc<dyn SettlementAdapter>,
    audit: Arc<dyn AuditSink>,
) -> Coordinator {
    Coordinator::open(path, registry(), operator(), NAMESPACE, settlement, audit).unwrap()
}

#[derive(Default)]
struct RecordingAudit {
    fail: AtomicBool,
    calls: Mutex<Vec<(AuditAttempt, String)>>,
}

#[async_trait]
impl AuditSink for RecordingAudit {
    fn topic_id(&self) -> Option<&str> {
        Some("0.0.42")
    }

    fn prepare(&self) -> Result<Option<AuditAttempt>> {
        Ok(Some(AuditAttempt {
            topic_id: "0.0.42".into(),
            transaction_id: "0.0.7@123.456000000".into(),
        }))
    }

    async fn record_close(&self, attempt: &AuditAttempt, message: &str) -> Result<AuditRecord> {
        self.calls
            .lock()
            .unwrap()
            .push((attempt.clone(), message.into()));
        if self.fail.load(Ordering::Relaxed) {
            return Err(Error::Settlement("audit unavailable".into()));
        }
        Ok(AuditRecord {
            topic_id: attempt.topic_id.clone(),
            sequence_number: 1,
            consensus_timestamp: "124.000000001".into(),
            running_hash: "mirror-running-hash".into(),
            transaction_id: attempt.transaction_id.clone(),
            message_json: message.into(),
        })
    }
}

#[tokio::test]
async fn legacy_mock_journal_reopens_with_committed_history_and_receipt_replay() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("legacy.jsonl");
    let mock = || {
        Arc::new(MockSettlementAdapter::new(
            NetworkInfo::new(31337, [1; 20]),
            1000,
        ))
    };
    let mut c = coordinator(&path, mock());
    c.recover().await.unwrap();
    let first = auth(c.quote("city-desk", "/page").unwrap(), "legacy");
    let accepted = c
        .accept("city-desk", "/page", "paid", first.clone())
        .unwrap();
    c.close_epoch().await.unwrap();
    drop(c);

    let contents = std::fs::read_to_string(&path).unwrap();
    let legacy = contents
        .lines()
        .map(|line| {
            let mut event: Value = serde_json::from_str(line).unwrap();
            if event["event"] == "OPEN" {
                event["config"]["registry"]["agents"]["agent"]
                    .as_object_mut()
                    .unwrap()
                    .remove("payerAddress");
            } else if event["event"] == "VALIDATED" {
                event.as_object_mut().unwrap().remove("da_hash");
                let manifest = event["manifest"].as_object_mut().unwrap();
                manifest.remove("payerDebits");
                manifest.remove("withdrawals");
            }
            format!("{event}\n")
        })
        .collect::<String>();
    std::fs::write(&path, legacy).unwrap();

    let mut recovered = coordinator(&path, mock());
    recovered.recover().await.unwrap();
    assert_eq!(recovered.epoch(), 2);
    assert!(matches!(recovered.da_bundle(1), Err(Error::NotFound(_))));
    assert_eq!(
        recovered.registry().agents["agent"].payer_address,
        payer_address()
    );
    assert_eq!(
        recovered
            .accept("city-desk", "/page", "paid", first)
            .unwrap()
            .payment_response,
        accepted.payment_response
    );
}

#[tokio::test]
async fn audited_close_reuses_prepared_transaction_and_persisted_evidence() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("audit.jsonl");
    let info = NetworkInfo::new(31337, [1; 20]);
    let mock = Arc::new(MockSettlementAdapter::new(info.clone(), 1_000));
    let sink = Arc::new(RecordingAudit::default());
    sink.fail.store(true, Ordering::Relaxed);
    let mut c = audited_coordinator(&path, mock.clone(), sink.clone());
    c.recover().await.unwrap();
    let quote = c.quote("city-desk", "/page").unwrap();
    c.accept("city-desk", "/page", "<p>paid</p>", auth(quote, "first"))
        .unwrap();
    assert!(c
        .close_epoch()
        .await
        .unwrap_err()
        .to_string()
        .contains("audit unavailable"));
    assert_eq!(c.state()["phase"], "VALIDATED");
    assert!(mock.query_epoch_root(1).await.unwrap().is_none());
    let journal = std::fs::read_to_string(&path).unwrap();
    assert!(
        journal.find("\"event\":\"VALIDATED\"").unwrap()
            < journal.find("\"event\":\"AUDIT_PREPARED\"").unwrap()
    );
    assert!(!journal.contains("\"event\":\"AUDITED\""));
    drop(c);

    sink.fail.store(false, Ordering::Relaxed);
    let mut c = audited_coordinator(&path, mock, sink.clone());
    c.recover().await.unwrap();
    let state = c.state();
    assert_eq!(state["hcs_topic_id"], "0.0.42");
    let epoch = &state["history"][0];
    assert_eq!(epoch["audit"]["sequence_number"], 1);
    assert_eq!(
        epoch["audit"]["mirror_node_message_url"],
        "https://testnet.mirrornode.hedera.com/api/v1/topics/0.0.42/messages/1"
    );
    {
        let calls = sink.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0], calls[1]);
        assert_eq!(
            serde_json::from_str::<Value>(&calls[1].1).unwrap(),
            json!({
                "v": 1, "epoch": 1, "claimRoot": epoch["claimRoot"], "matrixRoot": epoch["matrixRoot"],
                "totalPayoutTinybars": "10", "activePairs": 1, "escrow": display_hex(&info.escrow),
                "chainId": 31337, "daHash": epoch["da_hash"],
            })
        );
    }

    let interrupted = root.path().join("after-audit.jsonl");
    let journal = std::fs::read_to_string(&path).unwrap();
    let durable = journal
        .lines()
        .take_while(|line| !line.contains("\"event\":\"SUBMITTED\""))
        .collect::<Vec<_>>();
    assert!(durable.last().unwrap().contains("\"event\":\"AUDITED\""));
    std::fs::write(&interrupted, format!("{}\n", durable.join("\n"))).unwrap();
    copy_lane_wals(&path, &interrupted);
    let mut resumed = audited_coordinator(
        &interrupted,
        Arc::new(MockSettlementAdapter::new(info, 1_000)),
        sink.clone(),
    );
    resumed.recover().await.unwrap();
    assert_eq!(resumed.state()["history"][0]["audit"], epoch["audit"]);
    assert_eq!(sink.calls.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn missing_pending_audit_topic_does_not_block_receipts_or_prior_claims() {
    check_pending_audit_restart(false).await;
}

#[tokio::test]
async fn failing_pending_audit_does_not_block_receipts_or_prior_claims() {
    check_pending_audit_restart(true).await;
}

#[tokio::test]
async fn healthz_reports_local_health_and_caches_remote_quorum() {
    let root = tempfile::tempdir().unwrap();
    let settlement = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        1_000,
    ));
    let local = coordinator(&root.path().join("local.jsonl"), settlement.clone());
    let (origin, gateway) = serve(local).await;
    let client = Client::new();
    let response = client
        .get(format!("{origin}/healthz"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.json::<Value>().await.unwrap()["ok"], true);
    gateway.abort();

    let addresses = [[1; 20], [2; 20], [3; 20]];
    let mut urls = Vec::new();
    let mut validators = Vec::new();
    let probes = Arc::new(AtomicUsize::new(0));
    for address in addresses {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        urls.push(format!(
            "http://{}/committee",
            listener.local_addr().unwrap()
        ));
        let probes = probes.clone();
        validators.push(tokio::spawn(async move {
            let router = axum::Router::new().route(
                "/committee/health",
                axum::routing::get(move || async move {
                    probes.fetch_add(1, Ordering::Relaxed);
                    axum::Json(json!({"status":"ok","validator_address":display_hex(&address)}))
                }),
            );
            axum::serve(listener, router).await.unwrap();
        }));
    }
    let stopped = validators.pop().unwrap();
    stopped.abort();
    let _ = stopped.await;

    let remote = coordinator(&root.path().join("remote.jsonl"), settlement).with_remote_committee(
        RemoteCommittee::new(addresses, [&urls[0], &urls[1], &urls[2]]).unwrap(),
    );
    let (origin, gateway) = serve(remote).await;
    let health = || async {
        let response = client
            .get(format!("{origin}/healthz"))
            .send()
            .await
            .unwrap();
        (response.status(), response.json::<Value>().await.unwrap())
    };
    let (first, second) = tokio::join!(health(), health());
    for (status, body) in [first, second] {
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["ok"], true);
        assert_eq!(body["healthy_validators"], 2);
    }
    assert_eq!(probes.load(Ordering::Relaxed), 2);

    let stopped = validators.pop().unwrap();
    stopped.abort();
    let _ = stopped.await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (status, body) = health().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["ok"], false);
    assert_eq!(body["healthy_validators"], 1);
    assert_eq!(probes.load(Ordering::Relaxed), 3);
    gateway.abort();
    validators.pop().unwrap().abort();
}

#[tokio::test]
async fn unavailable_remote_quorum_does_not_block_gateway_recovery() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("pending-close.jsonl");
    let settlement = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        1_000,
    ));
    let mut first = coordinator(&path, settlement.clone());
    first.recover().await.unwrap();
    let page = "/crawl/city-desk/article-1";
    let payment = auth(first.quote("city-desk", page).unwrap(), "first");
    first.accept("city-desk", page, "first", payment).unwrap();
    first.close_epoch().await.unwrap().unwrap();
    let parent = first.da_bundle(1).unwrap();
    drop(first);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let validator = format!("http://{}", listener.local_addr().unwrap());
    let rejecting = tokio::spawn(async move {
        let router = axum::Router::new().fallback(|| async { StatusCode::SERVICE_UNAVAILABLE });
        axum::serve(listener, router).await.unwrap();
    });
    let with_remote = || {
        coordinator(&path, settlement.clone()).with_remote_committee(
            RemoteCommittee::new([[1; 20], [2; 20], [3; 20]], [&validator; 3]).unwrap(),
        )
    };
    let mut pending = with_remote();
    pending.recover().await.unwrap();
    let mut payment = auth(pending.quote("city-desk", page).unwrap(), "second");
    let payee = key(&registry().publishers["city-desk"].public_key).unwrap();
    let batch = Map::new([(payee, 10)]).unwrap();
    let previous = batch.root::<Sha256>();
    payment.payload.request_b64 = x402::base64(
        SignedRequest::states::<Sha256>(2, agent().public_key(), batch, None, &previous)
            .unwrap()
            .sign(&agent(), &Namespace::new(NAMESPACE))
            .encode(),
    );
    let accepted = pending
        .accept("city-desk", page, "second", payment.clone())
        .unwrap();
    assert!(matches!(
        pending.close_epoch().await,
        Err(Error::Conflict("remote validator quorum unavailable"))
    ));
    drop(pending);

    let mut restarted = with_remote();
    restarted.recover().await.unwrap();
    assert_eq!(restarted.state()["phase"], "VALIDATED");
    assert_eq!(restarted.state()["epoch"], 2);
    assert!(settlement.query_epoch_root(2).await.unwrap().is_none());
    assert!(restarted.quote("city-desk", page).is_err());
    assert_eq!(restarted.da_bundle(1).unwrap(), parent);
    assert_eq!(
        restarted
            .accept("city-desk", page, "different", payment)
            .unwrap()
            .payment_response,
        accepted.payment_response
    );
    assert_eq!(restarted.claim(1, None).await.unwrap().len(), 1);
    rejecting.abort();
}

async fn check_pending_audit_restart(configured: bool) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("audit.jsonl");
    let info = NetworkInfo::new(31337, [1; 20]);
    let mock = Arc::new(MockSettlementAdapter::new(info.clone(), 1_000));
    let mut c = coordinator(&path, mock.clone());
    c.recover().await.unwrap();
    let page = "/crawl/city-desk/article-1";
    let first = auth(c.quote("city-desk", page).unwrap(), "first");
    let payee = key(&registry().publishers["city-desk"].public_key).unwrap();
    let previous = Map::new([(payee.clone(), first.accepted.amount.parse().unwrap())])
        .unwrap()
        .root::<Sha256>();
    c.accept("city-desk", page, "<p>paid</p>", first).unwrap();
    c.close_epoch().await.unwrap().unwrap();
    drop(c);

    let sink = Arc::new(RecordingAudit::default());
    sink.fail.store(true, Ordering::Relaxed);
    let mut c = audited_coordinator(&path, mock.clone(), sink.clone());
    c.recover().await.unwrap();
    let mut auth = auth(c.quote("city-desk", page).unwrap(), "second");
    let batch = Map::new([(payee, auth.accepted.amount.parse().unwrap())]).unwrap();
    let request = SignedRequest::states::<Sha256>(2, agent().public_key(), batch, None, &previous)
        .unwrap()
        .sign(&agent(), &Namespace::new(NAMESPACE));
    auth.payload.request_b64 = x402::base64(request.encode());
    let accepted = c
        .accept("city-desk", page, "<p>paid</p>", auth.clone())
        .unwrap();
    assert!(c.close_epoch().await.is_err());
    drop(c);

    let mock = Arc::new(MockSettlementAdapter::new(info, 1_000));
    let restarted = if configured {
        audited_coordinator(&path, mock.clone(), sink.clone())
    } else {
        coordinator(&path, mock.clone())
    };
    let (origin, app) = serve(restarted).await;
    let client = Client::new();
    let state: Value = client
        .get(format!("{origin}/api/state"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(state["epoch"], 2);
    assert_eq!(state["phase"], "VALIDATED");
    let journal = std::fs::read_to_string(&path).unwrap();
    let attempts: Vec<Value> = journal
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|event| event["event"] == "AUDIT_PREPARED")
        .collect();
    assert_eq!(attempts.len(), 1);
    assert_eq!(
        attempts[0]["attempt"]["transaction_id"],
        sink.calls.lock().unwrap()[0].0.transaction_id
    );
    let replay = client
        .get(format!("{origin}{page}"))
        .header(x402::SIGNATURE, x402::encode(&auth).unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::OK);
    assert_eq!(replay.headers()[x402::RESPONSE], accepted.payment_response);
    assert_eq!(replay.text().await.unwrap(), "<p>paid</p>");
    let close = client
        .post(format!("{origin}/api/epochs/close"))
        .header("X-Bajillion-Control", "1")
        .send()
        .await
        .unwrap();
    let (status, message) = if configured {
        (StatusCode::BAD_GATEWAY, "audit unavailable")
    } else {
        (
            StatusCode::CONFLICT,
            "pending audit requires its original HCS topic",
        )
    };
    assert_eq!(close.status(), status);
    assert!(close.text().await.unwrap().contains(message));
    assert!(mock.query_epoch_root(2).await.unwrap().is_none());
    let claim = client
        .post(format!("{origin}/api/epochs/1/claim-batch"))
        .header("X-Bajillion-Control", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(claim.status(), StatusCode::OK);
    sink.fail.store(false, Ordering::Relaxed);
    if configured {
        let result: Value = client
            .post(format!("{origin}/api/epochs/close"))
            .header("X-Bajillion-Control", "1")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(result["status"], "ROOT_COMMITTED");
        assert_eq!(result["epoch"], 2);
        app.abort();
        let _ = app.await;
    } else {
        app.abort();
        let _ = app.await;
        let mut c = audited_coordinator(&path, mock, sink.clone());
        c.recover().await.unwrap();
        assert_eq!(c.state()["epoch"], 3);
    }
    let calls = sink.calls.lock().unwrap();
    assert_eq!(calls.len(), if configured { 4 } else { 2 });
    assert!(calls.iter().all(|call| call == &calls[0]));
}

async fn serve(c: Coordinator) -> (String, tokio::task::JoinHandle<()>) {
    serve_with_payer(c, None).await
}

#[tokio::test]
async fn paid_proxy_binds_query_and_preserves_status_and_receipt() {
    use axum::{
        extract::OriginalUri,
        http::{header, HeaderMap, HeaderValue},
        routing::get,
        Router,
    };

    const GZIP_BODY: &str =
        "1f8b0800000000000203d3cf4b2d2fd62fc94f49acb44f4dc92cc9cccfb3cdcf4b050098b1e77a17000000";
    const TEST_CONTROL: &str = "fixture_token_for_operator_swarm_01";
    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mapping = format!("city-desk=http://{}/api/v1", upstream.local_addr().unwrap());
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let (upstream_entered, upstream_release) = (entered.clone(), release.clone());
    let upstream_task = tokio::spawn(async move {
        let handler = move |OriginalUri(uri): OriginalUri, headers: HeaderMap| {
            let (entered, release) = (upstream_entered.clone(), upstream_release.clone());
            async move {
                if uri.path() == "/api/v1/slow" {
                    entered.notify_one();
                    release.notified().await;
                }
                assert!(!headers.contains_key(x402::SIGNATURE));
                assert!(!headers.contains_key("cookie"));
                assert!(!headers.contains_key("authorization"));
                assert_eq!(headers["accept-encoding"], "identity");
                let mut response_headers = HeaderMap::new();
                response_headers
                    .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
                response_headers
                    .insert(header::SET_COOKIE, HeaderValue::from_static("unexpected=1"));
                let body = if uri == "/api/v1/news/today?edition=one" {
                    response_headers
                        .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
                    hex::decode(GZIP_BODY).unwrap()
                } else {
                    uri.to_string().into_bytes()
                };
                let status = match uri.path() {
                    "/api/v1/missing" => StatusCode::NOT_FOUND,
                    "/api/v1/unavailable" => StatusCode::SERVICE_UNAVAILABLE,
                    _ => StatusCode::CREATED,
                };
                (status, response_headers, body)
            }
        };
        axum::serve(upstream, Router::new().route("/{*page}", get(handler)))
            .await
            .unwrap();
    });
    let root = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        1_000,
    ));
    let mut c = coordinator(&root.path().join("journal.jsonl"), mock);
    c.recover().await.unwrap();
    let mapping = Upstreams::configured(&mapping, c.registry()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = App::new(
        c,
        origin.clone(),
        BTreeMap::from([("agent".into(), agent())]),
        NAMESPACE,
    )
    .unwrap()
    .with_control_token(TEST_CONTROL)
    .unwrap()
    .with_upstreams(mapping);
    let gateway = tokio::spawn(async move { axum::serve(listener, router(app)).await.unwrap() });
    let client = Client::builder().no_gzip().build().unwrap();
    let url = format!("{origin}/crawl/city-desk/news/today?edition=one");
    let challenge = client.get(&url).send().await.unwrap();
    assert_eq!(challenge.status(), StatusCode::PAYMENT_REQUIRED);
    let quote: Challenge =
        x402::decode(challenge.headers()[x402::REQUIRED].to_str().unwrap()).unwrap();
    let payment = x402::encode(&auth(quote.accepts[0].clone(), "proxy")).unwrap();
    let retry = |url| client.get(url).header(x402::SIGNATURE, &payment);
    assert!(retry(url.replace("one", "two"))
        .send()
        .await
        .unwrap()
        .status()
        .is_client_error());
    let response = retry(url)
        .header("cookie", "private=1")
        .header("authorization", "Bearer private")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()["content-type"], "text/plain");
    assert_eq!(response.headers()["content-encoding"], "gzip");
    assert!(!response.headers().contains_key("set-cookie"));
    let receipt: PaymentResponse =
        x402::decode(response.headers()[x402::RESPONSE].to_str().unwrap()).unwrap();
    assert!(receipt.success);
    assert_eq!(hex::encode(response.bytes().await.unwrap()), GZIP_BODY);
    let state: Value = client
        .get(format!("{origin}/api/state"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(state["stats"]["epochCrawls"], 1);
    assert_eq!(
        state["recent_crawls"][0]["path"],
        "/crawl/city-desk/news/today"
    );
    let trace: Value = client
        .post(format!("{origin}/api/crawl"))
        .header("X-Bajillion-Control", "1")
        .json(&json!({"agentId":"agent","publisherId":"city-desk","page":"today"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(trace["receiptVerified"], true);
    assert_eq!(trace["receipt"]["cumulativeAmount"], "20");
    assert_eq!(trace["publisherStatus"], 201);
    for (page, status, cumulative) in [("missing", 404, "30"), ("unavailable", 503, "40")] {
        let trace: Value = client
            .post(format!("{origin}/api/crawl"))
            .json(&json!({"agentId":"agent","publisherId":"city-desk","page":page}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(trace["publisherStatus"], status);
        assert_eq!(trace["receiptVerified"], true);
        assert_eq!(trace["paymentResponse"]["success"], true);
        assert_eq!(trace["receipt"]["cumulativeAmount"], cumulative);
        assert!(trace["articlePreview"].is_null());
    }
    let slow_crawl = tokio::spawn({
        let client = client.clone();
        let origin = origin.clone();
        async move {
            client
                .post(format!("{origin}/api/crawl"))
                .json(&json!({"agentId":"agent","publisherId":"city-desk","page":"slow"}))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
        }
    });
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .unwrap();
    let swarm: Value = client
        .post(format!("{origin}/api/simulate"))
        .header("X-Bajillion-Control", TEST_CONTROL)
        .timeout(Duration::from_secs(2))
        .json(&json!({"requests":1}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(swarm["paid"], 1);
    assert!(!slow_crawl.is_finished());
    release.notify_one();
    slow_crawl.await.unwrap();
    gateway.abort();
    upstream_task.abort();
}

async fn serve_with_payer(
    c: Coordinator,
    signer: Option<EvmMerkleSettlement>,
) -> (String, tokio::task::JoinHandle<()>) {
    serve_with_agents(c, BTreeMap::from([("agent".into(), agent())]), signer).await
}

async fn serve_with_agents(
    c: Coordinator,
    keys: BTreeMap<String, PrivateKey>,
    signer: Option<EvmMerkleSettlement>,
) -> (String, tokio::task::JoinHandle<()>) {
    serve_with_optional_exit_watcher(c, keys, signer, false).await
}

async fn serve_with_optional_exit_watcher(
    mut c: Coordinator,
    keys: BTreeMap<String, PrivateKey>,
    signer: Option<EvmMerkleSettlement>,
    watch: bool,
) -> (String, tokio::task::JoinHandle<()>) {
    c.recover().await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = App::new(c, origin.clone(), keys, NAMESPACE)
        .unwrap()
        .with_withdrawal_signers(signer.map(|s| ("agent".into(), s)).into_iter().collect());
    (
        origin,
        tokio::spawn(async move {
            if watch {
                tokio::select! {
                    result = axum::serve(listener, router(app.clone())) => result.unwrap(),
                    () = app.watch_forced_exits(Duration::from_millis(50)) => (),
                }
            } else {
                axum::serve(listener, router(app)).await.unwrap();
            }
        }),
    )
}

fn auth(accepted: x402::Requirements, id: &str) -> Authorization {
    auth_after(accepted, id, None)
}

fn auth_after(
    accepted: x402::Requirements,
    id: &str,
    latest: Option<(&SenderState, &Map)>,
) -> Authorization {
    signed_auth(accepted, id, "agent", &agent(), latest)
}

fn signed_auth(
    accepted: x402::Requirements,
    id: &str,
    agent_id: &str,
    signer: &PrivateKey,
    latest: Option<(&SenderState, &Map)>,
) -> Authorization {
    let payee = key(&registry().publishers[&accepted.extra.publisher_id].public_key).unwrap();
    let batch = Map::new([(payee, accepted.amount.parse().unwrap())]).unwrap();
    let request = SignedRequest::states::<Sha256>(
        accepted.extra.epoch,
        signer.public_key(),
        batch,
        latest,
        &Map::empty().root::<Sha256>(),
    )
    .unwrap()
    .sign(signer, &Namespace::new(NAMESPACE));
    Authorization {
        x402_version: 2,
        payload: Payload {
            quote_id: accepted.extra.quote_id.clone(),
            idempotency_key: id.into(),
            agent_id: agent_id.into(),
            request_b64: x402::base64(request.encode()),
        },
        accepted,
    }
}

#[tokio::test]
async fn sharded_http_admission_and_close_match_single_lane() {
    use payments_engine::live::sender_lane;
    let dir = tempfile::tempdir().unwrap();
    let address = [19; 20];
    let other_key = (200..)
        .map(PrivateKey::from_seed)
        .find(|key| sender_lane(&key.public_key(), 4) != sender_lane(&agent().public_key(), 4))
        .unwrap();
    let mut registry = registry();
    registry.agents.insert(
        "other".into(),
        Agent {
            name: "Other agent".into(),
            public_key: key_bytes(&other_key.public_key()),
            payer_address: address,
            budget_tinybars: 1000,
        },
    );
    let mut parity = Vec::new();
    for lanes in [1, 4] {
        let path = dir.path().join(format!("journal-{lanes}.jsonl"));
        let settlement = Arc::new(ControlledBalance {
            mock: MockSettlementAdapter::new(NetworkInfo::new(31337, [1; 20]), 100),
            payers: [payer_address(), address]
                .into_iter()
                .map(|payer| {
                    (
                        payer,
                        PayerEscrow {
                            balance: 10,
                            ..PayerEscrow::default()
                        },
                    )
                })
                .collect(),
            ..ControlledBalance::new()
        });
        let open = || {
            Coordinator::open_with_engine(
                &path,
                registry.clone(),
                operator(),
                NAMESPACE,
                settlement.clone(),
                Arc::new(NoopAuditSink),
                lanes,
                path.with_extension("lanes"),
            )
        };
        let (origin, app) = serve_with_agents(
            open().unwrap(),
            BTreeMap::from([
                ("agent".into(), agent()),
                ("other".into(), other_key.clone()),
            ]),
            None,
        )
        .await;
        let client = Client::new();
        let quote = |page: &'static str| {
            let req = client.get(format!("{origin}/crawl/city-desk/{page}"));
            async move {
                let response = req.send().await.unwrap();
                let challenge: Challenge =
                    x402::decode(response.headers()[x402::REQUIRED].to_str().unwrap()).unwrap();
                challenge.accepts.into_iter().next().unwrap()
            }
        };
        let (a, b, excess) = tokio::join!(quote("one"), quote("two"), quote("excess"));
        let a = auth(a, "one");
        let b = signed_auth(b, "two", "other", &other_key, None);
        let excess = auth(excess, "excess");
        let pay = |page, auth| {
            client
                .get(format!("{origin}/crawl/city-desk/{page}"))
                .header(x402::SIGNATURE, x402::encode(auth).unwrap())
                .send()
        };
        let (first, duplicate, second) =
            tokio::join!(pay("one", &a), pay("one", &a), pay("two", &b),);
        let first = first.unwrap().error_for_status().unwrap();
        let duplicate = duplicate.unwrap().error_for_status().unwrap();
        let second = second.unwrap().error_for_status().unwrap();
        assert_eq!(
            pay("mismatch", &a).await.unwrap().status(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            first.headers()[x402::RESPONSE],
            duplicate.headers()[x402::RESPONSE]
        );
        assert_eq!(
            pay("excess", &excess).await.unwrap().status(),
            StatusCode::CONFLICT
        );
        let state: Value = client
            .get(format!("{origin}/api/state"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(state["engine_lanes"], lanes);
        let stats = state["engine_lane_stats"].as_array().unwrap();
        assert_eq!(
            stats.iter().filter(|lane| lane["admitted"] != 0).count(),
            lanes.min(2)
        );
        assert_eq!(state["stats"]["accepted"], 2);
        assert!(!std::fs::read_to_string(&path)
            .unwrap()
            .contains("\"event\":\"ACCEPTED\""));
        app.abort();
        let _ = app.await;
        let mut restarted = open().unwrap();
        assert_eq!(
            restarted
                .accept("city-desk", "/crawl/city-desk/one", "", a)
                .unwrap()
                .payment_response,
            first.headers()[x402::RESPONSE]
        );
        let (manifest, _) = restarted.close_epoch().await.unwrap().unwrap();
        let receipt = |response: reqwest::Response| {
            let parsed: PaymentResponse =
                x402::decode(response.headers()[x402::RESPONSE].to_str().unwrap()).unwrap();
            parsed.extra.receipt_b64
        };
        parity.push((
            receipt(first),
            receipt(second),
            manifest,
            restarted.da_bundle(1).unwrap().body.close,
        ));
        drop(restarted);
        let lane = sender_lane(&agent().public_key(), lanes);
        std::fs::File::create(
            path.with_extension("lanes")
                .join(format!("lane-{lane}.wal.jsonl")),
        )
        .unwrap();
        assert!(open()
            .err()
            .unwrap()
            .to_string()
            .contains("frozen epoch cutoff"));
    }
    assert_eq!(parity[0], parity[1]);
}

#[tokio::test]
async fn open_epoch_requires_initialized_lane_wal_storage() {
    let root = tempfile::tempdir().unwrap();
    let journal = root.path().join("journal.jsonl");
    let lanes = root.path().join("lanes");
    let open = || {
        Coordinator::open_with_engine(
            &journal,
            registry(),
            operator(),
            NAMESPACE,
            Arc::new(MockSettlementAdapter::new(
                NetworkInfo::new(31337, [1; 20]),
                1000,
            )),
            Arc::new(NoopAuditSink),
            4,
            lanes.clone(),
        )
    };
    let mut c = open().unwrap();
    c.recover().await.unwrap();
    let quote = c.quote("city-desk", "/page").unwrap();
    let payment = auth(quote, "first");
    let paid = c
        .accept("city-desk", "/page", "paid", payment.clone())
        .unwrap();
    drop(c);

    let journal_contents = std::fs::read_to_string(&journal).unwrap();
    assert!(journal_contents.contains("\"event\":\"ENGINE_WAL_INITIALIZED\""));
    assert!(!journal_contents.contains("\"event\":\"FROZEN\""));
    for path in [
        lanes.join("layout"),
        lanes.join("lane-0.wal.jsonl"),
        lanes.clone(),
    ] {
        let backup = path.with_extension("backup");
        std::fs::rename(&path, &backup).unwrap();
        match open() {
            Err(Error::Io(err)) => {
                assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
                assert!(err.to_string().contains(&format!(
                    "required lane WAL storage is missing: {}",
                    path.display()
                )));
            }
            _ => panic!(
                "opened gateway without required WAL path {}",
                path.display()
            ),
        }
        assert!(!path.exists());
        std::fs::rename(backup, path).unwrap();
    }

    let mut restored = open().unwrap();
    assert_eq!(
        restored
            .accept("city-desk", "/page", "", payment)
            .unwrap()
            .payment_response,
        paid.payment_response,
    );
    assert_eq!(std::fs::read_to_string(&journal).unwrap(), journal_contents);
}

#[tokio::test]
async fn retried_requests_once() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("journal.jsonl");
    let mock = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        1_000,
    ));
    let (origin, app) = serve(coordinator(&path, mock.clone())).await;
    let client = Client::new();
    let path_suffix = "/crawl/city-desk/article-1";
    let url = format!("{origin}{path_suffix}");
    let challenge = client.get(&url).send().await.unwrap();
    assert_eq!(challenge.status(), StatusCode::PAYMENT_REQUIRED);
    let challenge: Challenge =
        x402::decode(challenge.headers()[x402::REQUIRED].to_str().unwrap()).unwrap();
    assert_eq!(challenge.x402_version, 2);
    let authorization = auth(challenge.accepts[0].clone(), "test-id");
    let header = x402::encode(&authorization).unwrap();
    let first = client
        .get(&url)
        .header(x402::SIGNATURE, &header)
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let receipt_header = first.headers()[x402::RESPONSE].clone();
    let first_body = first.text().await.unwrap();
    let payment: PaymentResponse = x402::decode(receipt_header.to_str().unwrap()).unwrap();
    assert!(payment.success && payment.transaction.is_empty() && !payment.commitment_id.is_empty());
    let bytes = x402::unbase64(&payment.extra.receipt_b64, 2_048).unwrap();
    let receipt = PaymentReceipt::decode_cfg(Copying(&bytes), &()).unwrap();
    assert!(receipt.verify::<Sha256>(&Namespace::new(NAMESPACE), &operator().public_key()));
    assert_eq!(receipt.amount, 10);
    assert_eq!(
        payment.extra.acknowledgement_b64,
        x402::base64(receipt.acknowledgement.encode())
    );

    let duplicate = client
        .get(&url)
        .header(x402::SIGNATURE, &header)
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.status(), StatusCode::OK);
    assert_eq!(duplicate.headers()[x402::RESPONSE], receipt_header);
    assert_eq!(duplicate.text().await.unwrap(), first_body);
    let conflict = client
        .get(format!("{origin}/crawl/city-desk/different"))
        .header(x402::SIGNATURE, &header)
        .send()
        .await
        .unwrap();
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    app.abort();
    let _ = app.await;

    let (origin, app) = serve(coordinator(&path, mock)).await;
    let duplicate = client
        .get(format!("{origin}{path_suffix}"))
        .header(x402::SIGNATURE, &header)
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.headers()[x402::RESPONSE], receipt_header);
    assert_eq!(duplicate.text().await.unwrap(), first_body);
    let state: Value = client
        .get(format!("{origin}/api/state"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(state["stats"]["accepted"], 1);
    assert_eq!(state["agents"][0]["remainingTinybars"], "9990");
    app.abort();
}

#[tokio::test]
async fn docs_serves_public_x402_quickstart() {
    let root = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        1_000,
    ));
    let (origin, app) = serve(coordinator(&root.path().join("journal.jsonl"), mock)).await;
    let response = Client::new()
        .get(format!("{origin}/docs"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["content-type"],
        "text/html; charset=utf-8"
    );
    let docs = response.text().await.unwrap();
    for content in [
        "PAYMENT-REQUIRED",
        "PAYMENT-SIGNATURE",
        "createBajillionClient",
        "fetchAndVerifyDaBundle(gatewayUrl, receipt.extra.epoch)",
    ] {
        assert!(docs.contains(content), "missing {content}");
    }
    app.abort();
}

#[tokio::test]
async fn interactive_crawl_exposes_verified_inspection_and_state() {
    let root = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        1_000,
    ));
    let (origin, app) = serve(coordinator(&root.path().join("journal.jsonl"), mock)).await;
    let client = Client::new();
    let trace: Value = client
        .post(format!("{origin}/api/crawl"))
        .header("X-Bajillion-Control", "1")
        .json(&json!({"agentId":"agent","publisherId":"city-desk","page":"market-update"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(trace["path"], "/crawl/city-desk/market-update");
    assert_eq!(trace["paymentRequired"]["x402Version"], 2);
    assert_eq!(
        trace["paymentSignature"]["payload"]["quoteId"],
        trace["paymentRequired"]["accepts"][0]["extra"]["quoteId"]
    );
    assert_eq!(trace["receiptVerified"], true);
    assert_eq!(trace["receipt"]["cumulativeAmount"], "10");
    assert!(trace["paymentResponse"]["extra"]["acknowledgementB64"]
        .as_str()
        .is_some_and(|s| !s.is_empty()));
    let state: Value = client
        .get(format!("{origin}/api/state"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        state["recent_crawls"][0]["paymentResponse"],
        trace["paymentResponse"]
    );
    assert_eq!(state["stats"]["epochAccruedTinybars"], "10");
    assert_eq!(state["matrix"][0]["count"], 1);
    assert_eq!(state["escrow_balance_tinybars"], "1000");
    assert_eq!(state["chain_id"], 31337);
    assert_eq!(state["settlement_mode"], "mock");
    assert!(state["avg_approval_ms"]
        .as_f64()
        .is_some_and(|ms| ms >= 0.0));
    let approval = &state["approval_latency"];
    assert_eq!(approval["samples"], 1);
    assert_eq!(approval["p50_ms"], approval["avg_ms"]);
    assert_eq!(approval["p95_ms"], state["recent_crawls"][0]["approval_ms"]);
    let lanes = state["lane_stats"].as_array().unwrap();
    assert_eq!(lanes.len() as u64, state["engine_lanes"].as_u64().unwrap());
    let lane = state["recent_crawls"][0]["lane"].as_u64().unwrap() as usize;
    assert_eq!(
        lanes[lane],
        json!({"lane":lane,"admitted_count":1,"wal_seq":1})
    );
    assert!(state["settlement_metrics"]["last_close_ms"].is_null());
    assert!(state["settlement_metrics"]["compression_ratio"].is_null());

    for action in ["close", "1/claim-batch"] {
        client
            .post(format!("{origin}/api/epochs/{action}"))
            .header("X-Bajillion-Control", "1")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }
    let state: Value = client
        .get(format!("{origin}/api/state"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let settlement = &state["settlement_metrics"];
    assert_eq!(settlement["total_paid_crawls"], 1);
    assert_eq!(settlement["total_committed_epochs"], 1);
    assert_eq!(settlement["total_claims"], 1);
    assert_eq!(settlement["compression_ratio"].as_f64(), Some(1.0));
    assert!(settlement["last_close_ms"].as_f64().is_some());
    assert!(settlement["last_claim_ms"].as_f64().is_some());
    assert_eq!(settlement["last_close_ms"], state["history"][0]["close_ms"]);
    assert_eq!(
        settlement["last_claim_ms"],
        settlement["last_batch_claim_ms"]
    );
    assert!(state["history"][0]["payouts"][0]["claim_ms"].is_null());
    app.abort();
}

#[tokio::test]
async fn auto_settle_closes_and_claims_paid_epochs_and_skips_empty_ones() {
    let root = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        1_000,
    ));
    let mut c = coordinator(&root.path().join("journal.jsonl"), mock);
    c.recover().await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = App::new(
        c,
        origin.clone(),
        BTreeMap::from([("agent".into(), agent())]),
        NAMESPACE,
    )
    .unwrap()
    .with_auto_close(Duration::from_secs(60));
    let server = tokio::spawn({
        let app = app.clone();
        async move { axum::serve(listener, router(app)).await.unwrap() }
    });
    let client = Client::new();
    let state = || async {
        client
            .get(format!("{origin}/api/state"))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };

    app.settle_due().await.unwrap();
    let idle = state().await;
    assert_eq!(idle["auto_close_secs"], 60);
    assert_eq!(idle["epoch"], 1);
    assert_eq!(idle["history"].as_array().unwrap().len(), 0);

    client
        .post(format!("{origin}/api/crawl"))
        .header("X-Bajillion-Control", "1")
        .json(&json!({"agentId":"agent","publisherId":"city-desk","page":"auto"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    app.settle_due().await.unwrap();
    app.settle_due().await.unwrap();
    let settled = state().await;
    let history = settled["history"].as_array().unwrap();
    assert_eq!(history.len(), 1);
    assert!(history[0]["payouts"]
        .as_array()
        .unwrap()
        .iter()
        .all(|payout| payout["status"] == "PAID"));
    server.abort();
}

#[tokio::test]
async fn compression_ratio_counts_only_committed_crawls() {
    let root = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        1_000,
    ));
    let (origin, app) = serve(coordinator(&root.path().join("journal.jsonl"), mock)).await;
    let client = Client::new();
    let crawl = async |page: &str| {
        client
            .post(format!("{origin}/api/crawl"))
            .header("X-Bajillion-Control", "1")
            .json(&json!({"agentId":"agent","publisherId":"city-desk","page":page}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    };
    let close = || async {
        client
            .post(format!("{origin}/api/epochs/close"))
            .header("X-Bajillion-Control", "1")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    };
    let state = || async {
        client
            .get(format!("{origin}/api/state"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };
    crawl("first-epoch").await;
    close().await;
    assert_eq!(
        state().await["settlement_metrics"]["compression_ratio"].as_f64(),
        Some(1.0)
    );

    crawl("second-epoch-first").await;
    crawl("second-epoch-second").await;
    let open = state().await;
    assert_eq!(open["epoch"], 2);
    assert_eq!(open["settlement_metrics"]["total_paid_crawls"], 3);
    assert_eq!(open["settlement_metrics"]["total_committed_epochs"], 1);
    assert_eq!(
        open["settlement_metrics"]["compression_ratio"].as_f64(),
        Some(1.0)
    );

    close().await;
    let committed = state().await;
    assert_eq!(committed["settlement_metrics"]["total_committed_epochs"], 2);
    assert_eq!(
        committed["settlement_metrics"]["compression_ratio"].as_f64(),
        Some(1.5)
    );
    app.abort();
}

#[tokio::test]
async fn admission_cannot_exceed_cached_escrow_capacity() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("journal.jsonl");
    let mock = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        10,
    ));
    let mut c = coordinator(&path, mock.clone());
    let quote = c.quote("city-desk", "/page").unwrap();
    let first = auth(quote, "first");
    assert_eq!(
        c.accept("city-desk", "/page", "<p>paid</p>", first.clone())
            .unwrap_err()
            .to_string(),
        "conflict: escrow capacity unavailable; refresh and retry"
    );
    c.recover().await.unwrap();
    let accepted = c
        .accept("city-desk", "/page", "<p>paid</p>", first.clone())
        .unwrap();
    let bytes = x402::unbase64(&accepted.receipt_b64, 2_048).unwrap();
    let receipt = PaymentReceipt::decode_cfg(Copying(&bytes), &()).unwrap();
    let latest = Map::new([(receipt.receiver, receipt.amount)]).unwrap();
    let quote = c.quote("field-notes", "/page").unwrap();
    let overflow = auth_after(quote, "overflow", Some((&receipt.state, &latest)));
    let before = c.state();
    let journal_before = std::fs::read(&path).unwrap();
    assert_eq!(before["stats"]["epochAccruedTinybars"], "10");
    assert_eq!(before["agents"][0]["remainingTinybars"], "9990");
    assert_eq!(
        c.accept("field-notes", "/page", "<p>paid</p>", overflow)
            .unwrap_err()
            .to_string(),
        "conflict: insufficient unallocated escrow"
    );
    assert_eq!(c.state(), before);
    assert_eq!(std::fs::read(&path).unwrap(), journal_before);
    assert_eq!(
        c.accept("city-desk", "/page", "<p>paid</p>", first)
            .unwrap()
            .payment_response,
        accepted.payment_response
    );
    let (manifest, _) = c.close_epoch().await.unwrap().unwrap();
    assert_eq!(manifest.total_payout, 10);
    assert_eq!(mock.escrow_balance().await.unwrap(), 0);
    assert_eq!(c.state()["stats"]["epochAccruedTinybars"], "0");
}

#[tokio::test]
async fn interrupted_refresh_only_discards_capacity_after_epoch_transition() {
    let root = tempfile::tempdir().unwrap();
    let settlement = Arc::new(ControlledBalance::new());
    let mut c = coordinator(&root.path().join("journal.jsonl"), settlement.clone());
    c.recover().await.unwrap();
    *settlement.mode.lock().unwrap() = BalanceRead::Pending;
    let mut refreshing = Box::pin(c.refresh_escrow_balance());
    poll_fn(|cx| {
        assert!(refreshing.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
    drop(refreshing);
    let quote = c.quote("city-desk", "/page").unwrap();
    c.accept("city-desk", "/page", "<p>paid</p>", auth(quote, "first"))
        .unwrap();

    let mut closing = Box::pin(c.close_epoch());
    poll_fn(|cx| {
        assert!(closing.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
    drop(closing);
    assert_eq!(c.epoch(), 2);
    assert_eq!(settlement.mock.escrow_balance().await.unwrap(), 0);
    let quote = c.quote("city-desk", "/page").unwrap();
    assert_eq!(
        c.accept("city-desk", "/page", "<p>paid</p>", auth(quote, "second"))
            .unwrap_err()
            .to_string(),
        "conflict: escrow capacity unavailable; refresh and retry"
    );
}

#[tokio::test]
async fn unpaid_quote_spam_does_not_evict_quotes_or_grow_the_journal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal.jsonl");
    let settlement = || {
        Arc::new(MockSettlementAdapter::new(
            NetworkInfo::new(31337, [1; 20]),
            1_000,
        ))
    };
    let mut c = coordinator(&path, settlement());
    c.recover().await.unwrap();
    let before = std::fs::read(&path).unwrap();
    let oldest = c.quote("city-desk", "/page").unwrap();
    for _ in 0..4096 {
        c.quote("city-desk", "/page").unwrap();
    }
    assert_eq!(std::fs::read(&path).unwrap(), before);
    drop(c);
    let mut c = coordinator(&path, settlement());
    c.recover().await.unwrap();
    let retry = auth(oldest, "first");
    let mut accepted = c.accept("city-desk", "/page", "", retry.clone()).unwrap();
    drop(c);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let restarted = coordinator(&path, settlement());
    assert_eq!(restarted.state()["recent_crawls"][0]["path"], "/page");
    drop(restarted);

    let legacy = tempfile::tempdir().unwrap();
    let legacy_path = legacy.path().join("journal.jsonl");
    let (journal, events) = Journal::open(&path).unwrap();
    drop(journal);
    let (mut journal, _) = Journal::open(&legacy_path).unwrap();
    journal.append(&events[0]).unwrap();
    journal
        .append(&Event::Quoted(*accepted.quote.take().unwrap()))
        .unwrap();
    journal.append(&Event::Accepted(accepted.clone())).unwrap();
    drop(journal);
    let mut restarted = coordinator(&legacy_path, settlement());
    assert_eq!(
        restarted
            .accept("city-desk", "/page", "", retry)
            .unwrap()
            .payment_response,
        accepted.payment_response
    );
    assert_eq!(restarted.state()["recent_crawls"][0]["path"], "/page");
}

#[tokio::test]
async fn stateless_quote_rejects_a_tampered_token_terms_or_path() {
    let root = tempfile::tempdir().unwrap();
    let settlement = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        1_000,
    ));
    let mut c = coordinator(&root.path().join("journal.jsonl"), settlement);
    c.recover().await.unwrap();
    let quote = c.quote("city-desk", "/page?example=original").unwrap();
    let mut changed = quote.clone();
    let last = changed.extra.quote_id.pop().unwrap();
    changed
        .extra
        .quote_id
        .push(if last == '0' { '1' } else { '0' });
    let mut more_time = quote.clone();
    more_time.extra.expires_at += 1;
    for (page, terms) in [
        ("/page?example=original", changed),
        ("/page?example=original", more_time),
        ("/page?example=changed", quote.clone()),
    ] {
        assert!(matches!(
            c.accept("city-desk", page, "", auth(terms, "same-idempotency-key")),
            Err(Error::Invalid("invalid quote token"))
        ));
    }
    c.accept(
        "city-desk",
        "/page?example=original",
        "",
        auth(quote.clone(), "same-idempotency-key"),
    )
    .unwrap();
    assert!(matches!(
        c.accept(
            "city-desk",
            "/page?example=original",
            "",
            auth(quote, "different-key")
        ),
        Err(Error::Invalid(_))
    ));
}

#[tokio::test]
async fn balance_outage_at_startup_preserves_existing_receipt_retries() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("journal.jsonl");
    let settlement = Arc::new(ControlledBalance::new());
    let mut original = coordinator(&path, settlement.clone());
    original.recover().await.unwrap();
    let quote = original.quote("city-desk", "/page").unwrap();
    let first = auth(quote, "first");
    let accepted = original
        .accept("city-desk", "/page", "<p>paid</p>", first.clone())
        .unwrap();
    drop(original);

    *settlement.mode.lock().unwrap() = BalanceRead::Unavailable;
    let mut restarted = coordinator(&path, settlement);
    restarted.recover().await.unwrap();
    assert_eq!(
        restarted
            .accept("city-desk", "/page", "<p>paid</p>", first)
            .unwrap()
            .payment_response,
        accepted.payment_response
    );
    let quote = restarted.quote("city-desk", "/other").unwrap();
    assert_eq!(
        restarted
            .accept("city-desk", "/other", "<p>paid</p>", auth(quote, "second"))
            .unwrap_err()
            .to_string(),
        "conflict: escrow capacity unavailable; refresh and retry"
    );
}

#[derive(Clone, Copy)]
enum BalanceRead {
    Available,
    Gated,
    Pending,
    Unavailable,
}

struct ControlledBalance {
    mock: MockSettlementAdapter,
    payers: BTreeMap<Address, PayerEscrow>,
    mode: Mutex<BalanceRead>,
    balance_reads: AtomicUsize,
    balance_started: tokio::sync::Notify,
    allow_balance: tokio::sync::Semaphore,
    halted: AtomicBool,
    close_unavailable: AtomicBool,
}

impl ControlledBalance {
    fn new() -> Self {
        Self {
            mock: MockSettlementAdapter::new(NetworkInfo::new(31337, [1; 20]), 10),
            payers: BTreeMap::new(),
            mode: Mutex::new(BalanceRead::Available),
            balance_reads: AtomicUsize::new(0),
            balance_started: tokio::sync::Notify::new(),
            allow_balance: tokio::sync::Semaphore::new(0),
            halted: AtomicBool::new(false),
            close_unavailable: AtomicBool::new(false),
        }
    }
}

#[async_trait]
impl SettlementAdapter for ControlledBalance {
    async fn publish_close(&self, manifest: &Manifest, verifier_proof: &[u8]) -> Result<String> {
        if self.close_unavailable.load(Ordering::Relaxed) {
            return Err(Error::Settlement("close unavailable".into()));
        }
        self.mock.publish_close(manifest, verifier_proof).await
    }

    async fn claim_payout(&self, epoch: u64, payout: &Payout) -> Result<String> {
        self.mock.claim_payout(epoch, payout).await
    }

    async fn claim_batch(&self, epoch: u64, payouts: &[Payout]) -> Result<String> {
        self.mock.claim_batch(epoch, payouts).await
    }

    async fn query_epoch_root(&self, epoch: u64) -> Result<Option<PublishedClose>> {
        self.mock.query_epoch_root(epoch).await
    }

    async fn query_claim(&self, epoch: u64, publisher: Address) -> Result<Option<String>> {
        self.mock.query_claim(epoch, publisher).await
    }

    async fn escrow_balance(&self) -> Result<u64> {
        self.balance_reads.fetch_add(1, Ordering::Relaxed);
        let mode = *self.mode.lock().unwrap();
        match mode {
            BalanceRead::Available => self.mock.escrow_balance().await,
            BalanceRead::Gated => {
                self.balance_started.notify_one();
                self.allow_balance.acquire().await.unwrap().forget();
                self.mock.escrow_balance().await
            }
            BalanceRead::Pending => std::future::pending().await,
            BalanceRead::Unavailable => Err(Error::Settlement("balance unavailable".into())),
        }
    }

    async fn escrow_halted(&self) -> Result<bool> {
        Ok(self.halted.load(Ordering::Relaxed))
    }

    async fn payer_escrow(&self, payer: Address) -> Result<Option<PayerEscrow>> {
        Ok(self.payers.get(&payer).copied())
    }

    fn network_info(&self) -> &NetworkInfo {
        self.mock.network_info()
    }
}

#[tokio::test]
async fn public_state_refresh_is_throttled_and_does_not_block_paid_admission() {
    let root = tempfile::tempdir().unwrap();
    let settlement = Arc::new(ControlledBalance::new());
    let c = coordinator(&root.path().join("journal.jsonl"), settlement.clone());
    let (origin, app) = serve_limited_crawls(c, 20_000, false).await;
    let startup_reads = settlement.balance_reads.load(Ordering::Relaxed);
    *settlement.mode.lock().unwrap() = BalanceRead::Gated;
    let client = Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    let state_url = format!("{origin}/api/state");
    let first = tokio::spawn({
        let request = client.get(&state_url);
        async move { request.send().await.unwrap().error_for_status().unwrap() }
    });
    tokio::time::timeout(
        Duration::from_secs(2),
        settlement.balance_started.notified(),
    )
    .await
    .unwrap();

    for _ in 0..3 {
        let state: Value = client
            .get(&state_url)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(state["escrow_balance_tinybars"], "10");
    }
    let paid: Value = client
        .post(format!("{origin}/api/crawl"))
        .header("X-Bajillion-Control", CRAWL_LIMIT_TOKEN)
        .json(&json!({"agentId":"agent","publisherId":"city-desk","page":"today"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(paid["receiptVerified"], true);
    settlement.allow_balance.add_permits(1);
    first.await.unwrap();
    for _ in 0..3 {
        let state: Value = client
            .get(&state_url)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(state["stats"]["accepted"], 1);
    }
    assert_eq!(
        settlement.balance_reads.load(Ordering::Relaxed),
        startup_reads + 1
    );
    app.abort();
}

#[tokio::test]
async fn swarm_skips_payer_that_requested_forced_withdrawal() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = registry();
    let funded = PrivateKey::from_seed(90);
    let address = [90; 20];
    registry.agents.insert(
        "funded".into(),
        Agent {
            name: "Funded".into(),
            public_key: key_bytes(&funded.public_key()),
            payer_address: address,
            budget_tinybars: 100,
        },
    );
    let mut settlement = ControlledBalance::new();
    settlement.mock = MockSettlementAdapter::new(NetworkInfo::new(31337, [1; 20]), 1000);
    settlement.payers.insert(
        payer_address(),
        PayerEscrow {
            balance: 100,
            forced_at: 1,
            ..PayerEscrow::default()
        },
    );
    settlement.payers.insert(
        address,
        PayerEscrow {
            balance: 22,
            ..PayerEscrow::default()
        },
    );
    let c = Coordinator::open(
        &root.path().join("swarm.jsonl"),
        registry,
        operator(),
        NAMESPACE,
        Arc::new(settlement),
        Arc::new(NoopAuditSink),
    )
    .unwrap();
    let (origin, app) = serve_with_agents(
        c,
        BTreeMap::from([("agent".into(), agent()), ("funded".into(), funded)]),
        None,
    )
    .await;
    let client = Client::new();
    let simulate = || {
        client
            .post(format!("{origin}/api/simulate"))
            .header("X-Bajillion-Control", "1")
            .json(&json!({"requests":5}))
            .send()
    };
    let result: Value = simulate()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result["paid"], 2);
    assert!(result["state"]["matrix"]
        .as_array()
        .unwrap()
        .iter()
        .all(|pair| pair["agentId"] == "funded"));
    let exhausted = simulate().await.unwrap();
    assert_eq!(exhausted.status(), StatusCode::CONFLICT);
    assert!(exhausted
        .text()
        .await
        .unwrap()
        .contains("no eligible payers"));
    app.abort();
}

#[tokio::test]
async fn halted_escrow_rejects_new_admissions_but_preserves_replays_and_claims() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("halted.jsonl");
    let mut settlement = ControlledBalance::new();
    settlement.mock = MockSettlementAdapter::new(NetworkInfo::new(31337, [1; 20]), 1_000);
    let settlement = Arc::new(settlement);
    let mut c = coordinator(&path, settlement.clone());
    c.recover().await.unwrap();
    let page = "/page";
    let first = auth(c.quote("city-desk", page).unwrap(), "first");
    let accepted = c.accept("city-desk", page, "paid", first.clone()).unwrap();
    c.close_epoch().await.unwrap();
    let next = auth(c.quote("city-desk", page).unwrap(), "next");
    settlement.halted.store(true, Ordering::Relaxed);
    assert_eq!(c.refresh_escrow_balance().await.unwrap(), 990);
    assert_eq!(c.state()["escrow_halted"], true);
    let before = std::fs::read(&path).unwrap();
    assert!(matches!(
        c.accept("city-desk", page, "unpaid", next),
        Err(Error::Conflict("escrow is halted"))
    ));
    assert_eq!(
        c.accept("city-desk", page, "paid", first)
            .unwrap()
            .receipt_b64,
        accepted.receipt_b64
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(c.state()["stats"]["epochCrawls"], 0);
    assert_eq!(c.claim(1, Some("city-desk")).await.unwrap().len(), 1);
}

#[tokio::test]
async fn pending_close_rotates_committee_proof_without_republishing_audit() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("rotation.jsonl");
    let settlement = Arc::new(ControlledBalance::new());
    let sink = Arc::new(RecordingAudit::default());
    let open = |third| {
        audited_coordinator(&path, settlement.clone(), sink.clone())
            .with_committee(ValidatorCommittee::new([[31; 32], [32; 32], [third; 32]]).unwrap())
    };
    let mut c = open(33);
    c.recover().await.unwrap();
    let quote = c.quote("city-desk", "/page").unwrap();
    c.accept("city-desk", "/page", "paid", auth(quote, "first"))
        .unwrap();
    settlement.close_unavailable.store(true, Ordering::Relaxed);
    assert!(c
        .close_epoch()
        .await
        .unwrap_err()
        .to_string()
        .contains("close unavailable"));
    assert_eq!(c.state()["phase"], "SUBMITTED");
    drop(c);

    let mut rotated = open(34);
    rotated.recover().await.unwrap();
    assert_eq!(rotated.state()["phase"], "SUBMITTED");
    assert!(rotated
        .close_epoch()
        .await
        .unwrap_err()
        .to_string()
        .contains("close unavailable"));
    drop(rotated);
    let events: Vec<Value> = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let proofs: Vec<_> = events
        .iter()
        .filter(|event| event["event"] == "COMMITTEE_ATTESTED")
        .map(|event| &event["attestation"])
        .collect();
    assert_eq!(proofs.len(), 2);
    assert_ne!(
        proofs[0]["verifier_proof_hex"],
        proofs[1]["verifier_proof_hex"]
    );
    let manifest = &events
        .iter()
        .find(|event| event["event"] == "VALIDATED")
        .unwrap()["manifest"];

    settlement.close_unavailable.store(false, Ordering::Relaxed);
    let mut recovered = open(34);
    recovered.recover().await.unwrap();
    let state = recovered.state();
    let epoch = &state["history"][0];
    assert_eq!(epoch["committee"], *proofs[1]);
    assert_eq!(epoch["committee"]["signers"], state["committee_validators"]);
    let published = settlement.query_epoch_root(1).await.unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(published.claim_root).unwrap(),
        manifest["claimRoot"]
    );
    assert_eq!(
        serde_json::to_value(published.matrix_root).unwrap(),
        manifest["matrixRoot"]
    );
    assert_eq!(sink.calls.lock().unwrap().len(), 1);
    assert_eq!(
        std::fs::read_to_string(&path)
            .unwrap()
            .matches("\"event\":\"COMMITTEE_ATTESTED\"")
            .count(),
        2
    );
}

#[tokio::test]
async fn restarted_operator_closes_like_the_original() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("first.jsonl");
    let other = root.path().join("second.jsonl");
    let info = NetworkInfo::new(31337, [1; 20]);
    let mut original = coordinator(
        &path,
        Arc::new(MockSettlementAdapter::new(info.clone(), 1_000)),
    );
    original.recover().await.unwrap();
    assert!(original.close_epoch().await.unwrap().is_none());
    let quote = original.quote("city-desk", "/page").unwrap();
    original
        .accept("city-desk", "/page", "<p>paid</p>", auth(quote, "a"))
        .unwrap();
    copy_gateway_state(&path, &other);
    let expected = original.close_epoch().await.unwrap().unwrap();
    let mut restarted = coordinator(&other, Arc::new(MockSettlementAdapter::new(info, 1_000)));
    restarted.recover().await.unwrap();
    assert_eq!(restarted.close_epoch().await.unwrap().unwrap(), expected);
    assert_eq!(restarted.epoch(), 2);
    let quote = restarted.quote("city-desk", "/page").unwrap();
    assert_eq!(quote.extra.epoch, 2);
}

#[tokio::test]
async fn control_posts_require_the_dashboard_header() {
    let root = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        1_000,
    ));
    let (origin, app) = serve(coordinator(&root.path().join("journal.jsonl"), mock)).await;
    let client = Client::new();
    for route in ["/api/epochs/close", "/api/epochs/1/claim-batch"] {
        assert_eq!(
            client
                .post(format!("{origin}{route}"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    let allowed = client
        .post(format!("{origin}/api/epochs/close"))
        .header("X-Bajillion-Control", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(allowed.status(), StatusCode::OK);
    assert_eq!(
        allowed.json::<Value>().await.unwrap()["status"],
        "SKIPPED_EMPTY"
    );
    app.abort();
}

#[tokio::test]
async fn public_controls_require_token_and_crawls_advertise_https() {
    let root = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        1_000,
    ));
    let mut c = coordinator(&root.path().join("journal.jsonl"), mock);
    c.recover().await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let token = "test-only-control-token-with-32-characters";
    let app = App::new(
        c,
        origin.clone(),
        BTreeMap::from([("agent".into(), agent())]),
        NAMESPACE,
    )
    .unwrap()
    .with_public_origin("https://gateway.example/")
    .unwrap()
    .with_control_token(token)
    .unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router(app)).await.unwrap() });
    let client = Client::new();
    let paid_route = format!("{origin}/api/crawl");
    let body = json!({"agentId":"agent","publisherId":"city-desk","page":"today"});
    for action in ["/api/simulate", "/api/epochs/close"] {
        let response = client
            .post(format!("{origin}{action}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let paid: Value = client
        .post(&paid_route)
        .json(&body)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(paid["receiptVerified"], true);
    assert!(paid["approvalMs"].as_f64().is_some());
    assert!(paid["articlePreview"]
        .as_str()
        .is_some_and(|p| p.contains("river line")));
    assert_eq!(
        paid["paymentRequired"]["resource"]["url"],
        "https://gateway.example/crawl/city-desk/today"
    );
    let close: Value = client
        .post(format!("{origin}/api/epochs/close"))
        .header("X-Bajillion-Control", token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(close["status"], "ROOT_COMMITTED");
    server.abort();
}

const CRAWL_LIMIT_TOKEN: &str = "fixture_control_for_public_crawl_limits";

async fn serve_limited_crawls(
    c: Coordinator,
    cap: u64,
    proxy: bool,
) -> (String, tokio::task::JoinHandle<()>) {
    let mut c = c;
    c.recover().await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let mut app = App::new(
        c,
        origin.clone(),
        BTreeMap::from([("agent".into(), agent())]),
        NAMESPACE,
    )
    .unwrap()
    .with_control_token(CRAWL_LIMIT_TOKEN)
    .unwrap()
    .with_public_crawl_spend_cap(cap);
    if proxy {
        app = app.with_trusted_crawl_proxy();
    }
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            router(app).into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    (origin, server)
}

async fn assert_public_crawl_limited(response: reqwest::Response, max_wait: u64, reason: &str) {
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let wait = response.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert!((1..=max_wait).contains(&wait));
    assert!(response.json::<Value>().await.unwrap()["error"]
        .as_str()
        .unwrap()
        .contains(reason));
}

#[tokio::test]
async fn public_crawls_have_per_client_and_global_request_limits() {
    let root = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        1_000,
    ));
    let (origin, server) = serve_limited_crawls(
        coordinator(&root.path().join("journal.jsonl"), mock),
        20_000,
        true,
    )
    .await;
    let client = Client::new();
    let attempt = |forwarded: String| {
        client
            .post(format!("{origin}/api/crawl"))
            .header("x-forwarded-for", forwarded)
            .json(&json!({"agentId":"agent","publisherId":"city-desk","page":"bad page"}))
    };
    for i in 1..=30 {
        // Only the proxy-appended value identifies the peer.
        assert_eq!(
            attempt(format!("203.0.113.{i}, 192.0.2.1"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
    }
    assert_public_crawl_limited(
        attempt("192.0.2.1".into()).send().await.unwrap(),
        60,
        "request limit",
    )
    .await;
    for _ in 0..30 {
        assert_eq!(
            attempt("192.0.2.2".into()).send().await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }
    assert_public_crawl_limited(
        attempt("192.0.2.3".into()).send().await.unwrap(),
        60,
        "request limit",
    )
    .await;
    let paid = |token| {
        client
            .post(format!("{origin}/api/crawl"))
            .header("x-bajillion-control", token)
            .json(&json!({"agentId":"agent","publisherId":"city-desk","page":"today"}))
    };
    assert_public_crawl_limited(paid("1").send().await.unwrap(), 60, "request limit").await;
    assert_eq!(
        paid(CRAWL_LIMIT_TOKEN)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()["receiptVerified"],
        true
    );
    server.abort();
}

#[tokio::test]
async fn public_crawls_respect_spend_cap_and_keep_operator_reserve_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        1_000,
    ));
    let client = Client::new();
    let mut registry = registry();
    registry.agents.get_mut("agent").unwrap().budget_tinybars = 40;
    let c = || {
        Coordinator::open(
            &root.path().join("journal.jsonl"),
            registry.clone(),
            operator(),
            NAMESPACE,
            mock.clone(),
            Arc::new(NoopAuditSink),
        )
        .unwrap()
    };
    let crawl = |origin: &str| {
        client
            .post(format!("{origin}/api/crawl"))
            .json(&json!({"agentId":"agent","publisherId":"city-desk","page":"today"}))
    };
    let (origin, server) = serve_limited_crawls(c(), 10, false).await;
    crawl(&origin)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_public_crawl_limited(crawl(&origin).send().await.unwrap(), 86_400, "spend cap").await;
    crawl(&origin)
        .header("x-bajillion-control", CRAWL_LIMIT_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());

    let (origin, server) = serve_limited_crawls(c(), 20_000, false).await;
    assert_public_crawl_limited(
        crawl(&origin).send().await.unwrap(),
        86_400,
        "public allowance",
    )
    .await;
    let paid: Value = crawl(&origin)
        .header("x-bajillion-control", CRAWL_LIMIT_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(paid["receipt"]["cumulativeAmount"], "30");
    server.abort();
}

#[tokio::test]
async fn concurrent_public_crawls_for_one_agent_all_pay_exactly_once() {
    let root = tempfile::tempdir().unwrap();
    let mock = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        1_000,
    ));
    let (origin, server) = serve(coordinator(&root.path().join("journal.jsonl"), mock)).await;
    let client = Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let mut requests = tokio::task::JoinSet::new();
    for _ in 0..24 {
        let request = client
            .post(format!("{origin}/api/crawl"))
            .json(&json!({"agentId":"agent","publisherId":"city-desk","page":"today"}));
        requests.spawn(async move {
            let response = request.send().await.unwrap();
            let status = response.status();
            let receipt: Value = response.json().await.unwrap();
            assert_eq!(status, StatusCode::OK, "{receipt}");
            receipt
        });
    }
    let mut ids = BTreeSet::new();
    let mut amounts = BTreeSet::new();
    while let Some(result) = requests.join_next().await {
        let trace = result.unwrap();
        assert_eq!(trace["receiptVerified"], true);
        assert_eq!(trace["paymentResponse"]["success"], true);
        assert!(ids.insert(
            trace["paymentResponse"]["commitmentId"]
                .as_str()
                .unwrap()
                .to_owned()
        ));
        assert!(amounts.insert(
            trace["receipt"]["cumulativeAmount"]
                .as_str()
                .unwrap()
                .parse::<u64>()
                .unwrap()
        ));
    }
    assert_eq!(amounts, (1..=24).map(|count| count * 10).collect());
    let state: Value = client
        .get(format!("{origin}/api/state"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(state["stats"]["accepted"], 24);
    assert_eq!(state["stats"]["epochAccruedTinybars"], "240");
    assert_eq!(state["agents"][0]["remainingTinybars"], "9760");
    server.abort();
}

#[tokio::test]
async fn state_observes_and_persists_claims_made_outside_the_gateway() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("journal.jsonl");
    let mock = Arc::new(MockSettlementAdapter::new(
        NetworkInfo::new(31337, [1; 20]),
        1_000,
    ));
    let (origin, app) = serve(coordinator(&path, mock.clone())).await;
    let client = Client::new();
    client
        .post(format!("{origin}/api/crawl"))
        .json(&json!({"agentId":"agent","publisherId":"city-desk","page":"today"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    client
        .post(format!("{origin}/api/epochs/close"))
        .header("X-Bajillion-Control", "1")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let manifest = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .find_map(|line| {
            match serde_json::from_str::<payments_gateway::journal::Event>(line).unwrap() {
                payments_gateway::journal::Event::Validated { manifest, .. } => Some(manifest),
                _ => None,
            }
        })
        .unwrap();
    let tx = mock.claim_payout(1, &manifest.payouts[0]).await.unwrap();
    let state: Value = client
        .get(format!("{origin}/api/state"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let paid = &state["history"][0]["payouts"][0];
    assert_eq!(paid["status"], "PAID");
    assert_eq!(paid["txHash"], tx);
    assert!(paid["claim_ms"].is_null());
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("\"event\":\"PAID\""));
    app.abort();
}

#[tokio::test]
async fn restarted_mock_restores_committed_epochs_and_claims() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("journal.jsonl");
    let info = NetworkInfo::new(31337, [1; 20]);
    let fresh_mock = || Arc::new(MockSettlementAdapter::new(info.clone(), 1_000));
    let mut original = coordinator(&path, fresh_mock());
    original.recover().await.unwrap();
    let quote = original.quote("city-desk", "/page").unwrap();
    original
        .accept("city-desk", "/page", "<p>paid</p>", auth(quote, "a"))
        .unwrap();
    let (closed, close_hash) = original.close_epoch().await.unwrap().unwrap();
    let hashes = original.claim(1, Some("city-desk")).await.unwrap();
    drop(original);

    let mock = fresh_mock();
    let mut restarted = coordinator(&path, mock.clone());
    restarted.recover().await.unwrap();
    assert_eq!(restarted.epoch(), 2);
    assert_eq!(mock.escrow_balance().await.unwrap(), 990);
    assert_eq!(
        mock.query_epoch_root(1).await.unwrap().unwrap().tx_hash,
        close_hash
    );
    assert_eq!(
        mock.query_claim(1, closed.payouts[0].publisher)
            .await
            .unwrap()
            .unwrap(),
        hashes[0]
    );
    let (origin, app) = serve(restarted).await;
    let client = Client::new();
    let accepted: Value = client
        .post(format!("{origin}/api/simulate"))
        .header("X-Bajillion-Control", "1")
        .json(&json!({"requests":1}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(accepted["paid"], 1);
    let committed: Value = client
        .post(format!("{origin}/api/epochs/close"))
        .header("X-Bajillion-Control", "1")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(committed["epoch"], 2);
    assert_eq!(committed["status"], "ROOT_COMMITTED");
    app.abort();
}

struct Anvil(Child);
impl Drop for Anvil {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn rpc(client: &Client, url: &str, method: &str, params: Value) -> Value {
    let body: Value = client
        .post(url)
        .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(body.get("error").is_none(), "{method}: {body}");
    body["result"].clone()
}

async fn deploy(
    client: &Client,
    url: &str,
    from: &str,
    output: &Path,
    contract: &str,
    constructor: &str,
) -> Address {
    let artifact_path = match contract.split_once(':') {
        Some((source, name)) => format!("{source}/{name}.json"),
        None => format!("{contract}.sol/{contract}.json"),
    };
    let artifact: Value =
        serde_json::from_slice(&std::fs::read(output.join(artifact_path)).unwrap()).unwrap();
    let code = artifact["bytecode"]["object"].as_str().unwrap();
    let data = format!("{code}{constructor}");
    let hash = rpc(
        client,
        url,
        "eth_sendTransaction",
        json!([{"from":from,"data":data,"gas":"0x5b8d80"}]),
    )
    .await;
    for _ in 0..80 {
        let receipt = rpc(client, url, "eth_getTransactionReceipt", json!([hash])).await;
        if !receipt.is_null() {
            assert_eq!(receipt["status"], "0x1", "{contract}: {receipt}");
            return parse_hex(receipt["contractAddress"].as_str().unwrap()).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{contract} deployment receipt not available: {hash}");
}

async fn start_anvil(temp: &Path) -> (Anvil, Client, String, std::path::PathBuf) {
    let out = temp.join("out");
    let cache = temp.join("cache");
    let contracts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts");
    let forge = Command::new("forge")
        .current_dir(&contracts)
        .args(["build", "--out"])
        .arg(&out)
        .arg("--cache-path")
        .arg(&cache)
        .output()
        .expect("install Foundry forge");
    assert!(
        forge.status.success(),
        "{}",
        String::from_utf8_lossy(&forge.stderr)
    );

    let bind = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = bind.local_addr().unwrap().port().to_string();
    drop(bind);
    let anvil = Anvil(
        Command::new("anvil")
            .args(["--host", "127.0.0.1", "--port", &port])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("install Foundry anvil"),
    );
    let url = format!("http://127.0.0.1:{port}");
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(4))
        .build()
        .unwrap();
    let mut started = false;
    for _ in 0..80 {
        if client
            .post(&url)
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"eth_chainId","params":[]}))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
        {
            started = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(started, "anvil did not start");
    (anvil, client, url, out)
}

#[tokio::test(flavor = "multi_thread")]
async fn anvil_forced_exit_does_not_block_later_epochs() {
    check_anvil_forced_exit(false, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn anvil_forced_exit_watcher_settles_before_payer_can_reclaim_spent_funds() {
    check_anvil_forced_exit(false, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn anvil_token_forced_exit_approves_and_funds_shortfall() {
    check_anvil_forced_exit(true, false).await;
}

async fn check_anvil_forced_exit(token_mode: bool, watch: bool) {
    let temp = tempfile::tempdir().unwrap();
    let (_anvil, client, url, out) = start_anvil(temp.path()).await;
    let accounts = rpc(&client, &url, "eth_accounts", json!([])).await;
    let deployer = accounts[0].as_str().unwrap();
    let mut registry = registry();
    let publisher = registry.publishers["city-desk"].payout;
    let other = PrivateKey::from_seed(90);
    let exiting_account = accounts[1].as_str().unwrap();
    let exiting_payer = parse_hex(exiting_account).unwrap();
    registry.agents.get_mut("agent").unwrap().payer_address = exiting_payer;
    let other_payer = parse_hex(accounts[2].as_str().unwrap()).unwrap();
    registry.agents.insert(
        "other".into(),
        Agent {
            name: "Other payer".into(),
            public_key: key_bytes(&other.public_key()),
            payer_address: other_payer,
            budget_tinybars: 10_000,
        },
    );
    let signing_key = TEST_PAYER_KEY;
    let verifier = deploy(
        &client,
        &url,
        deployer,
        &out,
        "OperatorVerifier",
        &format!("{:0>64}", hex::encode(payer_address())),
    )
    .await;
    let mut args = format!("{:0>64}{:064x}", hex::encode(verifier), 60);
    let (contract, token) = if token_mode {
        let token = deploy(
            &client,
            &url,
            deployer,
            &out,
            "BajillionTokenEscrow.t.sol:MockUSDC",
            "",
        )
        .await;
        args.push_str(&format!("{:0>64}", hex::encode(token)));
        ("BajillionTokenEscrow", Some(token))
    } else {
        ("BajillionEscrow", None)
    };
    let escrow = deploy(&client, &url, deployer, &out, contract, &args).await;
    rpc(
        &client,
        &url,
        "anvil_setBalance",
        json!([display_hex(&payer_address()), "0x21e19e0c9bab2400000"]),
    )
    .await;
    let mut info = NetworkInfo::new(31337, escrow);
    if let Some(token) = token {
        let operator = hex::encode(payer_address());
        anvil_control(
            &client,
            &url,
            deployer,
            token,
            "mintAndApprove(address,address,uint256)",
            &format!("{operator:0>64}{:0>64}{:064x}", hex::encode(escrow), 200),
        )
        .await;
        anvil_control(
            &client,
            &url,
            deployer,
            token,
            "mint(address,uint256)",
            &format!("{operator:0>64}{:064x}", 10),
        )
        .await;
        info = info.with_token(display_hex(&token), token).unwrap();
    }
    let settlement = Arc::new(
        EvmMerkleSettlement::connect(url.clone(), info, signing_key)
            .await
            .unwrap(),
    );
    settlement.deposit_for(exiting_payer, 100).await.unwrap();
    settlement.deposit_for(other_payer, 100).await.unwrap();
    let c = Coordinator::open(
        &temp.path().join("forced-exit.jsonl"),
        registry,
        operator(),
        NAMESPACE,
        settlement.clone(),
        Arc::new(NoopAuditSink),
    )
    .unwrap();
    let (origin, app) = serve_with_optional_exit_watcher(
        c,
        BTreeMap::from([("agent".into(), agent()), ("other".into(), other)]),
        None,
        watch,
    )
    .await;
    let post = |path: &str| {
        client
            .post(format!("{origin}{path}"))
            .header("X-Bajillion-Control", "1")
    };
    let crawl = |agent: &str| {
        post("/api/crawl").json(&json!({"agentId":agent,"publisherId":"city-desk","page":"today"}))
    };
    if watch {
        anvil_control(
            &client,
            &url,
            exiting_account,
            escrow,
            "requestForcedWithdraw()",
            "",
        )
        .await;
        rpc(&client, &url, "evm_increaseTime", json!([60])).await;
        rpc(&client, &url, "evm_mine", json!([])).await;
        let crawl_url = format!("{origin}/crawl/city-desk/today");
        let quote = client.get(&crawl_url).send().await.unwrap();
        let quote: Challenge =
            x402::decode(quote.headers()[x402::REQUIRED].to_str().unwrap()).unwrap();
        let rejected = client
            .get(crawl_url)
            .header(
                x402::SIGNATURE,
                x402::encode(&auth(quote.accepts[0].clone(), "pre-aged-exit")).unwrap(),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(rejected.status(), StatusCode::CONFLICT);
        assert!(rejected
            .text()
            .await
            .unwrap()
            .contains("forced withdrawal pending"));
        anvil_control(
            &client,
            &url,
            exiting_account,
            escrow,
            "executeForcedWithdraw()",
            "",
        )
        .await;
        settlement.deposit_for(exiting_payer, 100).await.unwrap();
    }
    for agent in ["agent", "other"] {
        let trace: Value = crawl(agent)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(trace["receiptVerified"], true);
    }
    anvil_control(
        &client,
        &url,
        exiting_account,
        escrow,
        "requestForcedWithdraw()",
        "",
    )
    .await;
    if watch {
        let published = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(close) = settlement.query_epoch_root(1).await.unwrap() {
                    break close;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("watcher did not automatically close epoch one");
        assert_eq!(published.total_payout, 20);
        let tx = rpc(
            &client,
            &url,
            "eth_getTransactionByHash",
            json!([published.tx_hash]),
        )
        .await;
        assert_eq!(tx["value"], "0x0");
        assert_eq!(
            settlement
                .payer_escrow(exiting_payer)
                .await
                .unwrap()
                .unwrap()
                .balance,
            90
        );
    }
    rpc(&client, &url, "evm_increaseTime", json!([60])).await;
    rpc(&client, &url, "evm_mine", json!([])).await;
    let balance = || async {
        let raw = rpc(
            &client,
            &url,
            "eth_getBalance",
            json!([exiting_account, "latest"]),
        )
        .await;
        u128::from_str_radix(raw.as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
    };
    let before = if watch { balance().await } else { 0 };
    let receipt = anvil_control(
        &client,
        &url,
        exiting_account,
        escrow,
        "executeForcedWithdraw()",
        "",
    )
    .await;
    if watch {
        let quantity = |key: &str| {
            u128::from_str_radix(receipt[key].as_str().unwrap().trim_start_matches("0x"), 16)
                .unwrap()
        };
        let fee = quantity("gasUsed") * quantity("effectiveGasPrice");
        let after = balance().await;
        assert_eq!(after + fee - before, 90);
        let before = settlement.account_balance(publisher).await.unwrap();
        post("/api/epochs/1/claim")
            .json(&json!({"publisherId":"city-desk"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert_eq!(
            settlement.account_balance(publisher).await.unwrap() - before,
            20
        );
    }
    assert_eq!(
        settlement
            .payer_escrow(exiting_payer)
            .await
            .unwrap()
            .unwrap()
            .balance,
        0
    );
    for epoch in [1, 2] {
        if watch && epoch == 1 {
            continue;
        }
        if epoch == 2 {
            let trace: Value = crawl("other")
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(trace["receiptVerified"], true);
        }
        let closed: Value = post("/api/epochs/close")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(closed["status"], "ROOT_COMMITTED");
        assert_eq!(closed["epoch"], epoch);
        let published = settlement.query_epoch_root(epoch).await.unwrap().unwrap();
        assert_eq!(published.total_payout, if epoch == 1 { 20 } else { 10 });
    }
    if token_mode {
        assert_eq!(
            settlement.account_balance(payer_address()).await.unwrap(),
            0
        );
        assert_eq!(
            settlement.account_balance(exiting_payer).await.unwrap(),
            100
        );
    }
    app.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn anvil_publish_and_claim() {
    let temp = tempfile::tempdir().unwrap();
    let (_anvil, client, url, out) = start_anvil(temp.path()).await;
    let accounts = rpc(&client, &url, "eth_accounts", json!([])).await;
    let deployer = accounts[0].as_str().unwrap();
    let signing_key = rand::random::<[u8; 32]>();
    let signing = secp256k1::SecretKey::from_slice(&signing_key).unwrap();
    let pk = secp256k1::PublicKey::from_secret_key(&secp256k1::Secp256k1::new(), &signing)
        .serialize_uncompressed();
    let evm_operator: Address = keccak(&pk[1..])[12..].try_into().unwrap();
    rpc(
        &client,
        &url,
        "anvil_setBalance",
        json!([display_hex(&evm_operator), "0x21e19e0c9bab2400000"]),
    )
    .await;

    let verifier = deploy(
        &client,
        &url,
        deployer,
        &out,
        "OperatorVerifier",
        &format!("{:0>64}", hex::encode(evm_operator)),
    )
    .await;
    verify_token_escrow_on_anvil(
        &client,
        &url,
        deployer,
        &out,
        verifier,
        signing_key,
        evm_operator,
    )
    .await;
    let escrow = deploy(
        &client,
        &url,
        deployer,
        &out,
        "BajillionEscrow",
        &format!("{:0>64}{:064x}", hex::encode(verifier), 60),
    )
    .await;
    let settlement = Arc::new(
        EvmMerkleSettlement::connect(url.clone(), NetworkInfo::new(31337, escrow), signing_key)
            .await
            .unwrap(),
    );
    settlement
        .deposit_for(evm_operator, 50_000_000)
        .await
        .unwrap();
    let path = temp.path().join("journal.jsonl");
    let mut underfunded = coordinator(&path, settlement.clone());
    underfunded.recover().await.unwrap();
    let quote = underfunded.quote("city-desk", "/page").unwrap();
    assert!(matches!(
        underfunded.accept("city-desk", "/page", "unpaid", auth(quote, "short")),
        Err(Error::Conflict("insufficient payer escrow"))
    ));
    drop(underfunded);
    settlement
        .deposit_for(payer_address(), 50_000_000)
        .await
        .unwrap();
    assert_eq!(settlement.escrow_balance().await.unwrap(), 100_000_000);
    let (origin, app) = serve(coordinator(&path, settlement.clone())).await;
    let first: Value = client
        .post(format!("{origin}/api/simulate"))
        .header("X-Bajillion-Control", "1")
        .json(&json!({"requests":50}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(first["paid"], 50);
    let close: Value = client
        .post(format!("{origin}/api/epochs/close"))
        .header("X-Bajillion-Control", "1")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(close["status"], "ROOT_COMMITTED");
    assert_eq!(close["totalPayout"], "600");
    let onchain = settlement.query_epoch_root(1).await.unwrap().unwrap();
    assert_eq!(close["txHash"], onchain.tx_hash);
    assert_eq!(display_hex(&onchain.claim_root), close["claimRoot"]);

    app.abort();
    let _ = app.await;
    let before_commit = temp.path().join("before-commit.jsonl");
    let journal = std::fs::read_to_string(&path).unwrap();
    let events: Vec<_> = journal
        .lines()
        .take_while(|line| !line.contains("\"event\":\"ROOT_COMMITTED\""))
        .collect();
    assert!(events.last().unwrap().contains("\"event\":\"SUBMITTED\""));
    std::fs::write(&before_commit, format!("{}\n", events.join("\n"))).unwrap();
    copy_lane_wals(&path, &before_commit);
    let mut restarted = coordinator(&before_commit, settlement.clone());
    restarted.recover().await.unwrap();
    assert_eq!(restarted.epoch(), 2);
    assert_eq!(restarted.state()["history"][0]["txHash"], onchain.tx_hash);
    let (origin, app) = serve(restarted).await;

    let first = registry().publishers[PUBLISHERS[0]].payout;
    let before = settlement.account_balance(first).await.unwrap();
    let single = format!("{origin}/api/epochs/1/claim");
    let claim = client
        .post(&single)
        .header("X-Bajillion-Control", "1")
        .json(&json!({"publisherId":PUBLISHERS[0]}))
        .send()
        .await
        .unwrap();
    assert_eq!(claim.status(), StatusCode::OK);
    assert_eq!(
        settlement.account_balance(first).await.unwrap(),
        before + 100
    );
    let duplicate = client
        .post(&single)
        .header("X-Bajillion-Control", "1")
        .json(&json!({"publisherId":PUBLISHERS[0]}))
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);
    let mut before = BTreeMap::new();
    for id in &PUBLISHERS[1..] {
        let publisher = registry().publishers[*id].payout;
        before.insert(*id, settlement.account_balance(publisher).await.unwrap());
    }
    let batch = client
        .post(format!("{origin}/api/epochs/1/claim-batch"))
        .header("X-Bajillion-Control", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(batch.status(), StatusCode::OK);
    for id in &PUBLISHERS[1..] {
        let publisher = registry().publishers[*id].clone();
        assert_eq!(
            settlement.account_balance(publisher.payout).await.unwrap(),
            before[id] + 10 * publisher.price_tinybars
        );
    }
    let journal = std::fs::read_to_string(&path).unwrap();
    let manifest = journal
        .lines()
        .map(|line| serde_json::from_str::<payments_gateway::journal::Event>(line).unwrap())
        .find_map(|ev| match ev {
            payments_gateway::journal::Event::Validated { manifest, .. } => Some(manifest),
            _ => None,
        })
        .unwrap();
    let duplicate = settlement
        .claim_payout(
            1,
            manifest
                .payouts
                .iter()
                .find(|p| p.publisher == first)
                .unwrap(),
        )
        .await
        .unwrap_err();
    assert!(duplicate.to_string().contains("reverted"), "{duplicate}");
    app.abort();
    let _ = app.await;

    let secrets = [[31; 32], [32; 32], [33; 32]];
    let committee = ValidatorCommittee::new(secrets).unwrap();
    let addresses = committee.addresses();
    let constructor = format!(
        "{:064x}{:064x}{:064x}{}",
        64,
        2,
        3,
        addresses
            .iter()
            .map(|a| format!("{:0>64}", &a[2..]))
            .collect::<String>()
    );
    let verifier = deploy(
        &client,
        &url,
        deployer,
        &out,
        "CommitteeVerifier",
        &constructor,
    )
    .await;
    let swap = format!("{:0>64}", hex::encode(verifier));
    anvil_control(
        &client,
        &url,
        deployer,
        escrow,
        "setVerifier(address)",
        &swap,
    )
    .await;
    rpc(
        &client,
        &url,
        "anvil_setBalance",
        json!([display_hex(&payer_address()), "0x21e19e0c9bab2400000"]),
    )
    .await;
    let signer =
        EvmMerkleSettlement::connect(url.clone(), NetworkInfo::new(31337, escrow), TEST_PAYER_KEY)
            .await
            .unwrap();
    let pending_gateway = coordinator(&path, settlement.clone());
    let context_path = temp.path().join("validator-context.json");
    std::fs::write(
        &context_path,
        serde_json::to_vec(&pending_gateway.clearing_context()).unwrap(),
    )
    .unwrap();
    let mut validators = Vec::new();
    let mut urls = Vec::new();
    for (secret, address) in secrets.into_iter().zip(&addresses) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let bind = listener.local_addr().unwrap();
        drop(listener);
        let mut process = Anvil(
            Command::new(env!("CARGO_BIN_EXE_payments-validator"))
                .env_clear()
                .env("BAJILLION_VALIDATOR_KEY", hex::encode(secret))
                .env("BAJILLION_VALIDATOR_CONTEXT", &context_path)
                .env("BAJILLION_VALIDATOR_BIND", bind.to_string())
                .env("BAJILLION_RPC_URL", &url)
                .spawn()
                .unwrap(),
        );
        let endpoint = format!("http://{bind}");
        let mut healthy = false;
        for _ in 0..80 {
            assert!(process.0.try_wait().unwrap().is_none());
            if let Ok(response) = client.get(format!("{endpoint}/health")).send().await {
                let health: Value = response.error_for_status().unwrap().json().await.unwrap();
                assert_eq!(health["validator_address"], *address);
                healthy = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(healthy, "validator failed to start");
        urls.push(endpoint);
        validators.push(process);
    }
    let offline = &mut validators[2].0;
    offline.kill().unwrap();
    offline.wait().unwrap();
    let remote = RemoteCommittee::new(
        addresses
            .clone()
            .map(|address| parse_hex(&address).unwrap()),
        [&urls[0], &urls[1], &urls[2]],
    )
    .unwrap();
    let (origin, app) =
        serve_with_payer(pending_gateway.with_remote_committee(remote), Some(signer)).await;
    let control = |path: &str| {
        client
            .post(format!("{origin}{path}"))
            .header("X-Bajillion-Control", "1")
    };
    assert!(control("/api/simulate")
        .json(&json!({"requests":5}))
        .send()
        .await
        .unwrap()
        .status()
        .is_success());
    assert_eq!(
        client
            .post(format!("{origin}/api/challenge/simulate"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let omission: Value = control("/api/challenge/simulate")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(omission["opening_verified"], true);
    assert_eq!(omission["epoch"], 2);
    assert_eq!(omission["challenge_verified"], true);
    assert_eq!(omission["would_halt_escrow"], true);
    assert_eq!(omission["closed_amount"], "0");
    assert!(
        omission["receipt_amount"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            > 0
    );
    assert!(settlement.query_epoch_root(2).await.unwrap().is_none());
    let fork_path = temp.path().join("omitted-crawl.jsonl");
    copy_gateway_state(&path, &fork_path);
    let (fork_url, fork_app) = serve(audited_coordinator(
        &fork_path,
        settlement.clone(),
        Arc::new(NoopAuditSink),
    ))
    .await;
    let omitted: Value = client
        .post(format!("{fork_url}/api/crawl"))
        .header("X-Bajillion-Control", "1")
        .json(&json!({"agentId":"agent","publisherId":PUBLISHERS[0],"page":"omitted"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    fork_app.abort();
    let withdrawal = |body: Value| control("/api/payers/agent/withdraw").json(&body).send();
    assert_eq!(
        client
            .post(format!("{origin}/api/payers/agent/withdraw"))
            .json(&json!({"action":"soft","amount":100}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let balance = settlement
        .payer_escrow(payer_address())
        .await
        .unwrap()
        .unwrap()
        .balance;
    withdrawal(json!({"action":"soft","amount":balance}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let payer = settlement
        .payer_escrow(payer_address())
        .await
        .unwrap()
        .unwrap();
    let claimable = balance - 60;
    assert_eq!(payer.soft_amount, claimable);
    let close: Value = control("/api/epochs/close")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(close["status"], "ROOT_COMMITTED");
    assert_eq!(close["epoch"], 2);
    let state: Value = client
        .get(format!("{origin}/api/state"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(state["verifier_mode"], "committee-2-of-3");
    assert_eq!(
        state["history"][1]["committee"]["signers"],
        json!(addresses[..2])
    );
    assert_eq!(
        state["history"][1]["committee"]["validators"][2]["status"],
        "offline"
    );
    assert_eq!(state["history"][1]["committee"]["threshold"], 2);
    assert_eq!(state["agents"][0]["payerEscrow"]["claimable"], claimable);
    assert_eq!(state["agents"][0]["payerEscrow"]["balance"], 0);
    assert_eq!(state["agents"][0]["payerEscrow"]["softAmount"], 0);
    let bundle: DaCloseBundle = client
        .get(format!("{origin}/api/da/2"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        display_hex(&bundle.verify_hash().unwrap()),
        state["history"][1]["da_hash"]
    );
    let by_hash: DaCloseBundle = client
        .get(format!("{origin}/api/da/by-hash/{}", bundle.da_hash))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(by_hash, bundle);
    let mut tampered = bundle.body.clone();
    tampered.manifest.payer_debits[0].1 += 1;
    let tampered = DaCloseBundle::new(tampered).unwrap();
    for validator in &urls[..2] {
        assert_eq!(
            client
                .post(format!("{validator}/attest"))
                .json(&tampered)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::CONFLICT
        );
    }
    let challenge: Value = control("/api/challenge/attest")
        .json(&json!({"epoch": 2, "receipt": omitted["paymentResponse"]["extra"]["receiptB64"]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(challenge["report"]["challenge_verified"], true);
    assert_eq!(challenge["attestation"]["signers"], json!(addresses[..2]));
    let forged = json!({
        "da_bundle": bundle, "claimed_epoch": 2,
        "receipt": omitted["paymentResponse"]["extra"]["receiptB64"],
        "simulated_omitted_close": bundle.body.close,
    });
    assert_eq!(
        client
            .post(format!("{}/attest-challenge", urls[0]))
            .json(&forged)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let replay_path = temp.path().join("committee-replay.jsonl");
    copy_gateway_state(&path, &replay_path);
    let restarted = coordinator(&replay_path, settlement.clone());
    assert_eq!(
        restarted.state()["history"][1]["committee"],
        state["history"][1]["committee"]
    );
    assert_eq!(restarted.da_bundle(2).unwrap(), bundle);
    let mut corrupted = bundle.clone();
    corrupted.body.manifest.payer_debits[0].1 += 1;
    let file = temp
        .path()
        .join("da")
        .join(format!("{}.json", &bundle.da_hash[2..]));
    std::fs::write(file, serde_json::to_vec(&corrupted).unwrap()).unwrap();
    assert_eq!(
        client
            .get(format!("{origin}/api/da/by-hash/{}", bundle.da_hash))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let claim = control("/api/epochs/2/claim")
        .json(&json!({"publisherId":PUBLISHERS[0]}))
        .send()
        .await
        .unwrap();
    assert_eq!(claim.status(), StatusCode::OK);
    settlement.deposit_for(payer_address(), 10).await.unwrap();
    client
        .get(format!("{origin}/api/state"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let topup: Value = control("/api/simulate")
        .json(&json!({"requests":1}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(topup["paid"], 1);
    withdrawal(json!({"action":"request_forced"}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        settlement
            .query_epoch_root(3)
            .await
            .unwrap()
            .unwrap()
            .total_payout,
        10
    );
    let payer_state = || client.get(format!("{origin}/api/state")).send();
    let before: Value = payer_state()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let requested = before["agents"][0]["payerEscrow"]["forcedAt"]
        .as_u64()
        .unwrap();
    assert!(before["forced_exit_cutoff"].as_u64().unwrap() < requested);
    assert_eq!(
        withdrawal(json!({"action":"execute_forced"}))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_GATEWAY
    );
    let crawl_url = format!("{origin}/crawl/city-desk/article-1");
    let quote = client.get(&crawl_url).send().await.unwrap();
    let quote: Challenge = x402::decode(quote.headers()[x402::REQUIRED].to_str().unwrap()).unwrap();
    let frozen_crawl = client
        .get(&crawl_url)
        .header(
            x402::SIGNATURE,
            x402::encode(&auth(quote.accepts[0].clone(), "forced")).unwrap(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(frozen_crawl.status(), StatusCode::CONFLICT);
    assert!(frozen_crawl
        .text()
        .await
        .unwrap()
        .contains("forced withdrawal pending"));
    rpc(&client, &url, "evm_increaseTime", json!([60])).await;
    rpc(&client, &url, "evm_mine", json!([])).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let after: Value = payer_state()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(after["forced_exit_cutoff"].as_u64().unwrap() >= requested);
    withdrawal(json!({"action":"execute_forced"}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let exited = settlement
        .payer_escrow(payer_address())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(exited.balance, 0);
    assert_eq!(exited.claimable, claimable);
    assert_eq!(exited.forced_at, 0);
    settlement.deposit_for(payer_address(), 1000).await.unwrap();
    client
        .get(format!("{origin}/api/state"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert!(control("/api/simulate")
        .json(&json!({"requests":5}))
        .send()
        .await
        .unwrap()
        .status()
        .is_success());
    let halt = format!(
        "{:064x}{}{:064x}{:064x}{}",
        2,
        &challenge["report"]["proof_hash"].as_str().unwrap()[2..],
        96,
        (challenge["attestation"]["verifier_proof_hex"]
            .as_str()
            .unwrap()
            .len()
            - 2)
            / 2,
        &challenge["attestation"]["verifier_proof_hex"]
            .as_str()
            .unwrap()[2..]
    );
    anvil_control(
        &client,
        &url,
        accounts[1].as_str().unwrap(),
        escrow,
        "haltWithChallenge(uint64,bytes32,bytes)",
        &halt,
    )
    .await;
    assert!(settlement.escrow_halted().await.unwrap());
    withdrawal(json!({"action":"execute_forced"}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    withdrawal(json!({"action":"claim"}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let exited = settlement
        .payer_escrow(payer_address())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(exited.balance, 0);
    assert_eq!(exited.claimable, 0);
    let blocked = control("/api/epochs/close").send().await.unwrap();
    assert_eq!(blocked.status(), StatusCode::BAD_GATEWAY);
    assert!(blocked.text().await.unwrap().contains("reverted"));
    assert!(settlement.query_epoch_root(4).await.unwrap().is_none());
    assert_eq!(
        control("/api/epochs/2/claim-batch")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    app.abort();
    let _ = app.await;
    let mut restarted = coordinator(&path, settlement.clone()).with_remote_committee(
        RemoteCommittee::new(
            addresses.map(|address| parse_hex(&address).unwrap()),
            [&urls[0], &urls[1], &urls[2]],
        )
        .unwrap(),
    );
    restarted.recover().await.unwrap();
    assert_eq!(restarted.state()["phase"], "SUBMITTED");
    assert_eq!(restarted.state()["epoch"], 4);
    assert_eq!(restarted.state()["escrow_halted"], true);
    assert!(settlement.query_epoch_root(4).await.unwrap().is_none());
}

async fn verify_token_escrow_on_anvil(
    client: &Client,
    url: &str,
    deployer: &str,
    out: &Path,
    verifier: Address,
    signing_key: [u8; 32],
    sender: Address,
) {
    let token = deploy(
        client,
        url,
        deployer,
        out,
        "BajillionTokenEscrow.t.sol:MockUSDC",
        "",
    )
    .await;
    let escrow = deploy(
        client,
        url,
        deployer,
        out,
        "BajillionTokenEscrow",
        &format!(
            "{:0>64}{:064x}{:0>64}",
            hex::encode(verifier),
            60,
            hex::encode(token)
        ),
    )
    .await;
    let calldata = format!(
        "0x{}{:0>64}{:0>64}{:064x}",
        hex::encode(&keccak(b"mintAndApprove(address,address,uint256)")[..4]),
        hex::encode(sender),
        hex::encode(escrow),
        20_000
    );
    let hash = rpc(
        client,
        url,
        "eth_sendTransaction",
        json!([{"from":deployer,"to":display_hex(&token),"data":calldata}]),
    )
    .await;
    assert_eq!(
        rpc(client, url, "eth_getTransactionReceipt", json!([hash])).await["status"],
        "0x1"
    );
    let info = NetworkInfo::new(31337, escrow)
        .with_token(display_hex(&token), token)
        .unwrap();
    let settlement = Arc::new(
        EvmMerkleSettlement::connect(url.into(), info, signing_key)
            .await
            .unwrap(),
    );
    settlement
        .deposit_for(payer_address(), 10_000)
        .await
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut c = coordinator(&root.path().join("token.jsonl"), settlement.clone());
    c.recover().await.unwrap();
    let quote = c.quote("city-desk", "/token").unwrap();
    assert_eq!(quote.asset, display_hex(&token));
    assert_eq!(quote.amount, "10");
    c.accept("city-desk", "/token", "paid", auth(quote, "token"))
        .unwrap();
    let (manifest, _) = c.close_epoch().await.unwrap().unwrap();
    assert_eq!(manifest.total_payout, 10);
    assert_eq!(c.claim(1, Some("city-desk")).await.unwrap().len(), 1);
    assert_eq!(
        settlement
            .account_balance(registry().publishers["city-desk"].payout)
            .await
            .unwrap(),
        10
    );
}

async fn anvil_control(
    client: &Client,
    url: &str,
    from: &str,
    to: Address,
    signature: &str,
    args: &str,
) -> Value {
    let selector = keccak(signature.as_bytes());
    let data = format!("0x{}{args}", hex::encode(&selector[..4]));
    let hash = rpc(
        client,
        url,
        "eth_sendTransaction",
        json!([{"from":from,"to":display_hex(&to),"data":data,"gas":"0x50000"}]),
    )
    .await;
    for _ in 0..80 {
        let receipt = rpc(client, url, "eth_getTransactionReceipt", json!([hash])).await;
        if !receipt.is_null() {
            assert_eq!(receipt["status"], "0x1", "{signature}: {receipt}");
            return receipt;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{signature} receipt not available: {hash}");
}
