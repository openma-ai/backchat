//! HTTP transport for GPUI media assets. TLS and redirects use the existing Rust client.
use futures::{AsyncReadExt, FutureExt, future::BoxFuture};
use gpui::http_client::{self, AsyncBody, HttpClient, Request, Response};
pub struct MediaHttpClient;
impl HttpClient for MediaHttpClient {
    fn type_name(&self) -> &'static str {
        "BackchatMediaHttpClient"
    }
    fn proxy(&self) -> Option<&http_client::Url> {
        None
    }
    fn user_agent(&self) -> Option<&http_client::http::HeaderValue> {
        None
    }
    fn send(
        &self,
        request: Request<AsyncBody>,
    ) -> BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        async move {
            let (parts, mut body) = request.into_parts();
            let mut bytes = vec![];
            body.read_to_end(&mut bytes).await?;
            let (tx, rx) = futures::channel::oneshot::channel();
            std::thread::spawn(move || {
                let result = (|| -> anyhow::Result<Response<AsyncBody>> {
                    let client = reqwest::blocking::Client::builder()
                        .user_agent("Backchat/0.0.20")
                        .timeout(std::time::Duration::from_secs(45))
                        .build()?;
                    let response = client
                        .request(parts.method, parts.uri.to_string())
                        .headers(parts.headers)
                        .body(bytes)
                        .send()?;
                    let status = response.status();
                    let headers = response.headers().clone();
                    let body = response.bytes()?;
                    let mut result = Response::builder()
                        .status(status)
                        .body(AsyncBody::from(body.to_vec()))?;
                    *result.headers_mut() = headers;
                    Ok(result)
                })();
                let _ = tx.send(result);
            });
            rx.await?
        }
        .boxed()
    }
}
