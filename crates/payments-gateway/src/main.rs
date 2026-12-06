use commonware_codec::{Copying, Decode};
use commonware_cryptography::{ed25519::PrivateKey, Signer};
use payments_gateway::{
    audit::{AuditSink, HcsAuditSink, NoopAuditSink},
    committee::{RemoteCommittee, ValidatorCommittee},
    coordinator::Coordinator,
    http::{router, App},
    parse_hex,
    registry::{key_bytes, Agent, Publisher, Registry},
    settlement::{EvmMerkleSettlement, MockSettlementAdapter, NetworkInfo, SettlementAdapter},
    Address, Error, Result,
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, env, net::SocketAddr, path::PathBuf, sync::Arc};

const PUBLISHERS: [(&str, &str, &str); 5] = [
    ("city-desk", "City Desk", "city-desk.example"),
    ("field-notes", "Field Notes", "field-notes.example"),
    ("market-wire", "Market Wire", "market-wire.example"),
    ("science-review", "Science Review", "science-review.example"),
    ("tech-brief", "Tech Brief", "tech-brief.example"),
];

#[tokio::main]
async fn main() -> Result<()> {
    let operator = ed25519(&required("BAJILLION_OPERATOR_KEY")?)?;
    let demo_seed = parse_hex::<32>(&required("BAJILLION_DEMO_SEED")?)?;
    let namespace = env::var("BAJILLION_NAMESPACE").unwrap_or_else(|_| "bajillion-crawl-v1".into());
    let journal = PathBuf::from(
        env::var("BAJILLION_JOURNAL").unwrap_or_else(|_| "bajillion-gateway.jsonl".into()),
    );
    let bind: SocketAddr = env::var("BAJILLION_BIND")
        .unwrap_or_else(|_| "127.0.0.1:3000".into())
        .parse()
        .map_err(|_| Error::Invalid("invalid BAJILLION_BIND"))?;
    let control_token = env::var("BAJILLION_CONTROL_TOKEN").ok();
    let public_origin = env::var("BAJILLION_PUBLIC_ORIGIN").ok();
    if !(bind.ip().is_loopback()
        || (bind.ip().is_unspecified() && control_token.is_some() && public_origin.is_some()))
    {
        return Err(Error::Invalid("public binding requires a wildcard address, BAJILLION_CONTROL_TOKEN and BAJILLION_PUBLIC_ORIGIN"));
    }

    let evm = env::var("BAJILLION_ESCROW").ok();
    let asset = env::var("BAJILLION_ASSET").unwrap_or_else(|_| "0.0.0".into());
    let token = env::var("BAJILLION_TOKEN_ADDRESS")
        .ok()
        .map(|value| parse_hex(&value))
        .transpose()?;
    if (asset == "0.0.0") == token.is_some() || (token.is_some() && evm.is_none()) {
        return Err(Error::Invalid(
            "token mode requires an asset, token address and deployed escrow",
        ));
    }
    let (settlement, payees): (Arc<dyn SettlementAdapter>, Vec<Address>) = if let Some(escrow) = evm
    {
        let chain_id = env::var("BAJILLION_CHAIN_ID")
            .unwrap_or_else(|_| "296".into())
            .parse()
            .map_err(|_| Error::Invalid("invalid BAJILLION_CHAIN_ID"))?;
        let rpc = env::var("BAJILLION_RPC_URL")
            .unwrap_or_else(|_| "https://testnet.hashio.io/api".into());
        let mut info = NetworkInfo::new(chain_id, parse_hex(&escrow)?);
        if let Some(token) = token {
            info = info.with_token(asset, token)?;
        }
        let key = parse_hex(&required("BAJILLION_EVM_KEY")?)?;
        let payees = required("BAJILLION_PAYOUTS")?
            .split(',')
            .map(|s| parse_hex(s.trim()))
            .collect::<Result<Vec<_>>>()?;
        if payees.len() != PUBLISHERS.len() {
            return Err(Error::Invalid("BAJILLION_PAYOUTS needs five addresses"));
        }
        (
            Arc::new(EvmMerkleSettlement::connect(rpc, info, key).await?),
            payees,
        )
    } else {
        let mut escrow = [0; 20];
        escrow[19] = 1;
        let demo_addresses = (11..16)
            .map(|n| {
                let mut address = [0; 20];
                address[19] = n;
                address
            })
            .collect();
        (
            Arc::new(MockSettlementAdapter::new(
                NetworkInfo::new(31337, escrow),
                100_000_000,
            )),
            demo_addresses,
        )
    };

    let payers: Vec<Address> = if settlement.is_mock() {
        (21..26)
            .map(|n| {
                let mut address = [0; 20];
                address[19] = n;
                address
            })
            .collect()
    } else {
        required("BAJILLION_PAYERS")?
            .split(',')
            .map(|s| parse_hex(s.trim()))
            .collect::<Result<_>>()?
    };
    if payers.len() != 5 {
        return Err(Error::Invalid("BAJILLION_PAYERS needs five addresses"));
    }
    let mut withdrawal_signers = BTreeMap::new();
    if let Ok(keys) = env::var("BAJILLION_PAYER_KEYS") {
        if settlement.is_mock() {
            return Err(Error::Invalid("withdrawal demo requires EVM settlement"));
        }
        let keys = keys
            .split(',')
            .map(|s| parse_hex(s.trim()))
            .collect::<Result<Vec<_>>>()?;
        if keys.len() != payers.len() {
            return Err(Error::Invalid("BAJILLION_PAYER_KEYS needs five keys"));
        }
        let rpc = env::var("BAJILLION_RPC_URL")
            .unwrap_or_else(|_| "https://testnet.hashio.io/api".into());
        for (i, (secret, payer)) in keys.into_iter().zip(&payers).enumerate() {
            let client = EvmMerkleSettlement::connect(
                rpc.clone(),
                settlement.network_info().clone(),
                secret,
            )
            .await?;
            if client.sender() != *payer {
                return Err(Error::Invalid(
                    "withdrawal signer does not match payer address",
                ));
            }
            withdrawal_signers.insert(format!("agent-{}", i + 1), client);
        }
    }
    let mut agents = BTreeMap::new();
    let mut signers = BTreeMap::new();
    for (index, payer_address) in payers.into_iter().enumerate() {
        let i = index + 1;
        let id = format!("agent-{i}");
        let key = demo_key(&demo_seed, &id)?;
        agents.insert(
            id.clone(),
            Agent {
                name: format!("Crawler {i}"),
                public_key: key_bytes(&key.public_key()),
                payer_address,
                budget_tinybars: 1_000_000,
            },
        );
        signers.insert(id, key);
    }
    let publishers = PUBLISHERS
        .iter()
        .zip(payees)
        .enumerate()
        .map(|(i, ((id, name, domain), payout))| {
            Ok((
                (*id).into(),
                Publisher {
                    name: (*name).into(),
                    domain: (*domain).into(),
                    price_tinybars: 10 + i as u64,
                    public_key: key_bytes(&demo_key(&demo_seed, id)?.public_key()),
                    payout,
                },
            ))
        })
        .collect::<Result<_>>()?;
    let registry = Registry { agents, publishers };
    let audit: Arc<dyn AuditSink> = match env::var("BAJILLION_HCS_TOPIC_ID") {
        Ok(topic) => {
            if settlement.network_info().chain_id != 296 || settlement.is_mock() {
                return Err(Error::Invalid(
                    "HCS audit requires Hedera Testnet EVM settlement",
                ));
            }
            let key = env::var("BAJILLION_HCS_KEY").or_else(|_| required("BAJILLION_EVM_KEY"))?;
            let helper = env::var("BAJILLION_HCS_HELPER")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("scripts/hcs-submit.mjs"));
            Arc::new(HcsAuditSink::new(
                topic,
                required("BAJILLION_HCS_OPERATOR_ID")?,
                parse_hex(&key)?,
                helper,
            )?)
        }
        Err(env::VarError::NotPresent) => Arc::new(NoopAuditSink),
        Err(_) => return Err(Error::Invalid("invalid BAJILLION_HCS_TOPIC_ID")),
    };
    let lanes = match env::var("BAJILLION_ENGINE_LANES") {
        Ok(value) => value
            .parse::<usize>()
            .ok()
            .filter(|&count| count > 0)
            .ok_or(Error::Invalid("BAJILLION_ENGINE_LANES must be at least 1"))?,
        Err(env::VarError::NotPresent) => payments_gateway::coordinator::DEFAULT_ENGINE_LANES,
        Err(_) => return Err(Error::Invalid("invalid BAJILLION_ENGINE_LANES")),
    };
    let wal_dir = journal
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join("lanes");
    let mut coordinator = Coordinator::open_with_engine(
        &journal,
        registry,
        operator,
        namespace.as_bytes(),
        settlement,
        audit,
        lanes,
        wal_dir,
    )?;
    if let Ok(urls) = env::var("BAJILLION_VALIDATOR_URLS") {
        if env::var_os("BAJILLION_VALIDATOR_KEYS").is_some() {
            return Err(Error::Invalid(
                "configure remote validator URLs or local keys, not both",
            ));
        }
        let addresses = required("BAJILLION_VALIDATOR_ADDRESSES")?
            .split(',')
            .map(parse_hex::<20>)
            .collect::<Result<Vec<_>>>()?;
        coordinator = coordinator.with_remote_committee(RemoteCommittee::new(
            addresses
                .try_into()
                .map_err(|_| Error::Invalid("provide exactly three validator addresses"))?,
            urls.split(',')
                .collect::<Vec<_>>()
                .try_into()
                .map_err(|_| Error::Invalid("provide exactly three validator URLs"))?,
        )?);
    } else if let Some(keys) = env::var_os("BAJILLION_VALIDATOR_KEYS") {
        let keys = keys
            .to_str()
            .ok_or(Error::Invalid("invalid validator keys"))?;
        let keys = keys
            .split(',')
            .map(parse_hex::<32>)
            .collect::<Result<Vec<_>>>()?;
        coordinator = coordinator.with_committee(ValidatorCommittee::new(
            keys.try_into()
                .map_err(|_| Error::Invalid("provide exactly three validator keys"))?,
        )?);
    }
    coordinator.recover().await?;
    let listener = tokio::net::TcpListener::bind(bind).await?;
    let mut internal_bind = listener.local_addr()?;
    if internal_bind.ip().is_unspecified() {
        internal_bind.set_ip(if internal_bind.is_ipv4() {
            std::net::Ipv4Addr::LOCALHOST.into()
        } else {
            std::net::Ipv6Addr::LOCALHOST.into()
        });
    }
    let origin = format!("http://{internal_bind}");
    let upstreams = env::var("BAJILLION_UPSTREAMS")
        .ok()
        .map(|mapping| {
            payments_gateway::proxy::Upstreams::configured(&mapping, coordinator.registry())
        })
        .transpose()?;
    let mut app = App::new(coordinator, origin.clone(), signers, namespace.as_bytes())?
        .with_withdrawal_signers(withdrawal_signers);
    if let Some(origin) = public_origin {
        app = app.with_public_origin(&origin)?;
    }
    if let Some(token) = control_token {
        app = app.with_control_token(&token)?;
    }
    if let Some(upstreams) = upstreams {
        app = app.with_upstreams(upstreams);
    }
    if env::var("BAJILLION_TRUST_CRAWL_PROXY").as_deref() == Ok("1") {
        app = app.with_trusted_crawl_proxy();
    }
    let auto_close = env::var("BAJILLION_AUTO_CLOSE_SECS")
        .ok()
        .map(|secs| match secs.parse::<u64>() {
            Ok(secs) if secs >= 10 => Ok(std::time::Duration::from_secs(secs)),
            _ => Err(Error::Invalid(
                "BAJILLION_AUTO_CLOSE_SECS must be at least 10",
            )),
        })
        .transpose()?;
    if let Some(interval) = auto_close {
        app = app.with_auto_close(interval);
    }
    eprintln!("Bajillion gateway listening at {}", listener.local_addr()?);
    tokio::select! {
        () = async {
            match auto_close {
                Some(interval) => app.auto_settle(interval).await,
                None => std::future::pending().await,
            }
        } => (),
        result = axum::serve(listener, router(app.clone()).into_make_service_with_connect_info::<SocketAddr>()) => result?,
        () = app.watch_forced_exits(std::time::Duration::from_secs(2)) => (),
    }
    Ok(())
}

fn required(name: &'static str) -> Result<String> {
    env::var(name).map_err(|_| Error::Invalid(name))
}

fn ed25519(encoded: &str) -> Result<PrivateKey> {
    let bytes: [u8; 32] = parse_hex(encoded)?;
    PrivateKey::decode_cfg(Copying(&bytes), &()).map_err(|_| Error::Invalid("invalid Ed25519 key"))
}

fn demo_key(seed: &[u8; 32], identity: &str) -> Result<PrivateKey> {
    let mut hash = Sha256::new();
    hash.update(b"bajillion-demo-identity-v1");
    hash.update(seed);
    hash.update(identity.as_bytes());
    PrivateKey::decode_cfg(Copying(&hash.finalize()), &())
        .map_err(|_| Error::Invalid("could not derive demo key"))
}
