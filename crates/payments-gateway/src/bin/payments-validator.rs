use payments_gateway::{
    da::ClearingContext,
    parse_hex,
    validator::{router, IndependentValidator},
    Error, Result,
};
use std::{env, net::SocketAddr};

#[tokio::main]
async fn main() -> Result<()> {
    let required = |name| env::var(name).map_err(|_| Error::Invalid(name));
    let secret = parse_hex(&required("BAJILLION_VALIDATOR_KEY")?)?;
    let context: ClearingContext =
        serde_json::from_slice(&std::fs::read(required("BAJILLION_VALIDATOR_CONTEXT")?)?)?;
    let rpc = required("BAJILLION_RPC_URL")?;
    let bind: SocketAddr = env::var("BAJILLION_VALIDATOR_BIND")
        .unwrap_or_else(|_| "127.0.0.1:3101".into())
        .parse()
        .map_err(|_| Error::Invalid("invalid validator bind"))?;
    let validator = IndependentValidator::connect(secret, context, &rpc).await?;
    let listener = tokio::net::TcpListener::bind(bind).await?;
    axum::serve(listener, router(validator)).await?;
    Ok(())
}
