use crate::{registry::Registry, Error, Result};
use axum::{
    body::Body,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use reqwest::{Client, Url};
use std::{collections::BTreeMap, time::Duration};

const MAX_BODY: usize = 1024 * 1024;

pub struct Upstreams {
    origins: BTreeMap<String, Url>,
    client: Client,
}

impl Upstreams {
    pub fn configured(mapping: &str, registry: &Registry) -> Result<Self> {
        let mut origins = BTreeMap::new();
        for pair in mapping.split(',').filter(|part| !part.trim().is_empty()) {
            let (publisher, origin) = pair.split_once('=').ok_or(Error::Invalid(
                "expected publisher=origin in BAJILLION_UPSTREAMS",
            ))?;
            let publisher = publisher.trim();
            let url =
                Url::parse(origin.trim()).map_err(|_| Error::Invalid("invalid upstream origin"))?;
            if !registry.publishers.contains_key(publisher)
                || !matches!(url.scheme(), "http" | "https")
                || url.host().is_none()
                || url.query().is_some()
                || url.fragment().is_some()
                || !url.username().is_empty()
                || url.password().is_some()
                || origins.insert(publisher.into(), url).is_some()
            {
                return Err(Error::Invalid(
                    "expected one HTTP(S) origin per known publisher",
                ));
            }
        }
        let client = Client::builder()
            .no_proxy()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| Error::Invalid("could not initialize upstream client"))?;
        Ok(Self { origins, client })
    }

    pub fn contains(&self, publisher: &str) -> bool {
        self.origins.contains_key(publisher)
    }

    pub(crate) async fn get(&self, publisher: &str, path: &str, query: Option<&str>) -> Response {
        match self
            .fetch(upstream_url(&self.origins[publisher], path, query))
            .await
        {
            Ok(response) => response,
            Err(()) => (
                StatusCode::BAD_GATEWAY,
                "Paid request recorded; upstream delivery failed",
            )
                .into_response(),
        }
    }

    async fn fetch(&self, url: Url) -> std::result::Result<Response, ()> {
        // No crawler headers (including authorization and payment data) cross the trust boundary.
        let mut upstream = self
            .client
            .get(url)
            .header(header::ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(|_| ())?;
        if upstream
            .content_length()
            .is_some_and(|len| len > MAX_BODY as u64)
        {
            return Err(());
        }
        let status = upstream.status();
        let content_type = (!connection_names(upstream.headers(), "content-type"))
            .then(|| upstream.headers().get(header::CONTENT_TYPE).cloned())
            .flatten();
        let content_encodings = if connection_names(upstream.headers(), "content-encoding") {
            Vec::new()
        } else {
            upstream
                .headers()
                .get_all(header::CONTENT_ENCODING)
                .iter()
                .cloned()
                .collect()
        };
        let mut body = Vec::new();
        while let Some(chunk) = upstream.chunk().await.map_err(|_| ())? {
            if chunk.len() > MAX_BODY - body.len() {
                return Err(());
            }
            body.extend_from_slice(&chunk);
        }
        let mut response = (status, Body::from(body)).into_response();
        let headers = response.headers_mut();
        if let Some(content_type) = content_type {
            headers.insert(header::CONTENT_TYPE, content_type);
        }
        for content_encoding in content_encodings {
            headers.append(header::CONTENT_ENCODING, content_encoding);
        }
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            "sandbox; default-src 'none'".parse().unwrap(),
        );
        headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
        Ok(response)
    }
}

fn upstream_url(origin: &Url, path: &str, query: Option<&str>) -> Url {
    let mut url = origin.clone();
    url.set_path(&format!(
        "{}/{}",
        origin.path().trim_end_matches('/'),
        path.trim_start_matches('/')
    ));
    url.set_query(query);
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_url_preserves_base_path_and_query() {
        for base in ["/api/v1", "/api/v1/"] {
            let origin = Url::parse(&format!("https://example.com{base}")).unwrap();
            for (query, suffix) in [
                (None, ""),
                (Some("edition=one%20two"), "?edition=one%20two"),
            ] {
                assert_eq!(
                    upstream_url(&origin, "/article%20one", query).as_str(),
                    format!("https://example.com/api/v1/article%20one{suffix}")
                );
            }
        }
    }
}

fn connection_names(headers: &HeaderMap, name: &str) -> bool {
    headers.get_all(header::CONNECTION).iter().any(|value| {
        value.to_str().ok().is_some_and(|value| {
            value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case(name))
        })
    })
}
