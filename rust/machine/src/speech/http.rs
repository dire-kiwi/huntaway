//! The HTTP a model is downloaded over (the TS takes Effect's `HttpClient` from its environment): a trait, so tests
//! serve models of their own and never reach Hugging Face, and [`ReqwestHttp`], the real one.

use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use futures_util::stream::BoxStream;

/// A response: its status and its body, a chunk at a time.
pub struct HttpResponse {
    pub status: u16,
    pub body: BoxStream<'static, Result<Vec<u8>, String>>,
}

pub trait Http: Send + Sync {
    /// GET `url`, following redirects; an error is why it couldn't be asked (not a status).
    fn get(&self, url: &str) -> BoxFuture<'static, Result<HttpResponse, String>>;
}

/// HTTP over `reqwest` with rustls.
pub struct ReqwestHttp {
    client: reqwest::Client,
}

impl ReqwestHttp {
    pub fn new() -> ReqwestHttp {
        ReqwestHttp {
            client: huntaway_platform::http::client(),
        }
    }
}

impl Default for ReqwestHttp {
    fn default() -> Self {
        ReqwestHttp::new()
    }
}

impl Http for ReqwestHttp {
    fn get(&self, url: &str) -> BoxFuture<'static, Result<HttpResponse, String>> {
        let request = self.client.get(url);
        Box::pin(async move {
            let response = request.send().await.map_err(|e| e.to_string())?;
            Ok(HttpResponse {
                status: response.status().as_u16(),
                body: response
                    .bytes_stream()
                    .map(|chunk| chunk.map(|b| b.to_vec()).map_err(|e| e.to_string()))
                    .boxed(),
            })
        })
    }
}
