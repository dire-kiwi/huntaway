//! `/api/spaces/v/{ticket}/…`: a Space's viewer, through this server, for whoever was given a ticket to it.

use axum::body::Body;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{FromRequestParts, Path, Request, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use super::spacesd::{request_headers, response_headers};
use crate::app::App;
use crate::platform::text::secs;
use crate::platform::ws;

pub const PREFIX: &str = "/api/spaces/v/";

fn quiet() -> Response {
    crate::http::json(StatusCode::BAD_GATEWAY, &json!({"error": "the Space isn't answering"}))
}

pub async fn relay(State(app): State<App>, Path(path): Path<Vec<String>>, request: Request) -> Response {
    let ticket = path.first().map(String::as_str).unwrap_or_default();
    let Some(port) = app.spaces.relayed(ticket) else {
        return crate::http::json(StatusCode::FORBIDDEN, &json!({"error": "no such Space viewer ticket, or it expired: open the Space again"}));
    };
    let prefix = format!("{PREFIX}{ticket}");
    // As it was asked for, as the path axum gives is decoded.
    let whole = request.uri().path_and_query().map(|p| p.as_str().to_owned()).unwrap_or_default();
    let path = whole.strip_prefix(&prefix).filter(|p| p.starts_with('/')).unwrap_or("/");

    let (mut parts, body) = request.into_parts();
    if parts.headers.get(header::UPGRADE).is_some_and(|u| u.as_bytes().eq_ignore_ascii_case(b"websocket")) {
        let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &app).await {
            Ok(upgrade) => upgrade,
            Err(no) => return no.into_response(),
        };
        let offered = parts.headers.get(header::SEC_WEBSOCKET_PROTOCOL).and_then(|p| p.to_str().ok()).unwrap_or_default();
        let offered: Vec<String> = offered.split(',').map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned).collect();
        let Ok((space, chosen)) = ws::dial(&format!("ws://127.0.0.1:{port}{path}"), &offered, &[], secs(15)).await else { return quiet() };
        return upgrade
            .max_message_size(usize::MAX)
            .max_frame_size(usize::MAX)
            .protocols(chosen)
            .on_upgrade(move |client| ws::pipe(client.into(), space.into(), None));
    }
    let mut asked = app.spaces.http.request(parts.method.clone(), format!("http://127.0.0.1:{port}{path}")).headers(request_headers(&parts.headers));
    if parts.method != Method::GET && parts.method != Method::HEAD {
        asked = asked.body(reqwest::Body::wrap_stream(body.into_data_stream()));
    }
    let Ok(answer) = asked.send().await else { return quiet() };
    let (status, headers) = (answer.status(), response_headers(answer.headers(), &prefix));
    (status, headers, Body::from_stream(answer.bytes_stream())).into_response()
}
