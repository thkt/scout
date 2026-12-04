mod chunk;

use serde::de::DeserializeOwned;

pub(crate) const MAX_API_RESPONSE_BYTES: usize = 1024 * 1024;

const MAX_ERROR_BODY_BYTES: usize = 64 * 1024;
const UNDECLARED_LENGTH_INITIAL_CAPACITY: usize = 8192;

async fn read_body_snippet(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, reqwest::Error> {
    let mut body = Vec::new();
    while body.len() < limit
        && let Some(chunk) = response.chunk().await?
    {
        let take = chunk.len().min(limit - body.len());
        body.extend_from_slice(&chunk[..take]);
    }
    Ok(body)
}

pub(crate) async fn read_error_text(response: reqwest::Response) -> Result<String, reqwest::Error> {
    let bytes = read_body_snippet(response, MAX_ERROR_BODY_BYTES).await?;
    Ok(String::from_utf8_lossy_owned(bytes))
}

pub(crate) async fn read_json_capped<T: DeserializeOwned, E: From<reqwest::Error>>(
    response: reqwest::Response,
    cap: usize,
    too_large: impl FnOnce() -> E,
    invalid: impl FnOnce(serde_json::Error) -> E,
) -> Result<T, E> {
    let bytes = read_body_capped(response, cap, too_large).await?;
    serde_json::from_slice(&bytes).map_err(invalid)
}

pub(crate) async fn read_body_capped<E: From<reqwest::Error>>(
    response: reqwest::Response,
    cap: usize,
    too_large: impl FnOnce() -> E,
) -> Result<Vec<u8>, E> {
    let content_length = response.content_length();
    read_rest_capped(response, Vec::new(), content_length, cap, too_large).await
}

pub(crate) async fn read_rest_capped<E: From<reqwest::Error>>(
    mut response: reqwest::Response,
    mut body: Vec<u8>,
    content_length: Option<u64>,
    cap: usize,
    too_large: impl FnOnce() -> E,
) -> Result<Vec<u8>, E> {
    let declared = content_length.map(|len| usize::try_from(len).unwrap_or(usize::MAX));
    if body.len() > cap || declared.is_some_and(|len| len > cap) {
        return Err(too_large());
    }
    let capacity = declared.unwrap_or(UNDECLARED_LENGTH_INITIAL_CAPACITY);
    body.reserve(capacity.saturating_sub(body.len()));
    while let Some(chunk) = response.chunk().await? {
        if !chunk::chunk_fits(cap, body.len(), chunk.len()) {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests;
