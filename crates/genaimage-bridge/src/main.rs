use std::{env, net::IpAddr, process::ExitCode};

use axum::{
    body::Body,
    extract::{
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
        OriginalUri, State,
    },
    http::{header, HeaderMap, HeaderName, Request, Response, StatusCode},
    response::IntoResponse,
    routing::{any, get},
    Json, Router,
};
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;
use url::{Host, Url};

#[derive(Clone)]
struct BridgeState {
    client: reqwest::Client,
    comfyui: Url,
    ollama: Url,
}

#[derive(Serialize)]
struct ServiceInfo {
    status: &'static str,
    comfyui: &'static str,
    ollama: &'static str,
}

#[derive(Serialize)]
struct BridgeError<'a> {
    error: &'a str,
}

struct Config {
    host: IpAddr,
    port: u16,
    comfyui: Url,
    ollama: Url,
}

impl Config {
    fn from_env() -> Result<Self, String> {
        let host = env::var("BRIDGE_HOST")
            .unwrap_or_else(|_| "127.0.0.1".to_owned())
            .parse::<IpAddr>()
            .map_err(|error| format!("BRIDGE_HOST must be an IP address: {error}"))?;
        let container = env::var("GENAIMAGE_CONTAINER").as_deref() == Ok("1");
        if !host.is_loopback() && !(container && host.is_unspecified()) {
            return Err("BRIDGE_HOST must be loopback; unspecified addresses are allowed only in the container".to_owned());
        }

        let port = env::var("BRIDGE_PORT")
            .unwrap_or_else(|_| "8190".to_owned())
            .parse::<u16>()
            .map_err(|error| format!("BRIDGE_PORT must be a valid port: {error}"))?;
        if port == 0 {
            return Err("BRIDGE_PORT must not be zero".to_owned());
        }

        let comfyui = endpoint("BRIDGE_COMFYUI_URL", "http://127.0.0.1:8188", "comfyui")?;
        let ollama = endpoint("BRIDGE_OLLAMA_URL", "http://127.0.0.1:11434", "ollama")?;

        Ok(Self {
            host,
            port,
            comfyui,
            ollama,
        })
    }
}

fn endpoint(name: &str, default: &str, compose_service: &str) -> Result<Url, String> {
    let value = env::var(name).unwrap_or_else(|_| default.to_owned());
    validate_endpoint(name, &value, compose_service)
}

fn validate_endpoint(name: &str, value: &str, compose_service: &str) -> Result<Url, String> {
    let url = Url::parse(value).map_err(|error| format!("{name} is not a valid URL: {error}"))?;
    let url_host = url
        .host()
        .ok_or_else(|| format!("{name} must include a host"))?;
    let host = url_host.to_string().to_ascii_lowercase();
    let loopback = match url_host {
        Host::Ipv4(address) => address.is_loopback(),
        Host::Ipv6(address) => address.is_loopback(),
        Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
    };
    if url.scheme() != "http"
        || url.username() != ""
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || (!loopback && host != compose_service)
    {
        return Err(format!(
            "{name} must be an HTTP loopback or its expected local Compose service URL"
        ));
    }
    if url.path() != "/" {
        return Err(format!("{name} must be an origin without a path"));
    }
    Ok(url)
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if args.as_slice() == ["healthcheck"] {
        return healthcheck().await;
    }
    if matches!(args.as_slice(), [flag] if flag == "--version" || flag == "-V") {
        println!("genaimage-bridge {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if matches!(args.as_slice(), [flag] if flag == "--help" || flag == "-h") {
        println!("genaimage-bridge [healthcheck | --help | --version]");
        return ExitCode::SUCCESS;
    }
    if !args.is_empty() {
        eprintln!("Usage: genaimage-bridge [healthcheck | --help | --version]");
        return ExitCode::from(2);
    }

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("genaimage-bridge: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn healthcheck() -> ExitCode {
    let port = env::var("BRIDGE_PORT").unwrap_or_else(|_| "8190".to_owned());
    let url = format!("http://127.0.0.1:{port}/health");
    let client = match reqwest::Client::builder().no_proxy().build() {
        Ok(client) => client,
        Err(error) => {
            eprintln!("could not create health-check client: {error}");
            return ExitCode::FAILURE;
        }
    };
    match client.get(url).send().await {
        Ok(response) if response.status().is_success() => ExitCode::SUCCESS,
        Ok(response) => {
            eprintln!("bridge health endpoint returned {}", response.status());
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("could not reach bridge health endpoint: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::from_env().map_err(std::io::Error::other)?;
    let address = std::net::SocketAddr::new(config.host, config.port);
    let listener = TcpListener::bind(address).await?;
    let state = BridgeState {
        client: reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
        comfyui: config.comfyui,
        ollama: config.ollama,
    };
    let app = router(state);
    tracing::info!(%address, "bridge listening");
    axum::serve(listener, app).await?;
    Ok(())
}

fn router(state: BridgeState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/health", get(health))
        .route("/comfyui/ws", get(proxy_comfyui_websocket))
        .route("/comfyui", any(proxy_comfyui))
        .route("/comfyui/{*path}", any(proxy_comfyui))
        .route("/ollama", any(proxy_ollama))
        .route("/ollama/{*path}", any(proxy_ollama))
        .with_state(state)
}

async fn index() -> Json<ServiceInfo> {
    Json(ServiceInfo {
        status: "ok",
        comfyui: "/comfyui",
        ollama: "/ollama",
    })
}

async fn health() -> impl IntoResponse {
    (StatusCode::OK, Json(serde_json::json!({"status": "ok"})))
}

async fn proxy_comfyui_websocket(
    State(state): State<BridgeState>,
    OriginalUri(uri): OriginalUri,
    websocket: WebSocketUpgrade,
) -> Response<Body> {
    let target = match websocket_url(&state.comfyui, uri.query()) {
        Ok(target) => target,
        Err(()) => {
            return (StatusCode::INTERNAL_SERVER_ERROR, "invalid ComfyUI URL").into_response();
        }
    };
    websocket
        .on_upgrade(move |client| relay_websocket(client, target))
        .into_response()
}

fn websocket_url(base: &Url, query: Option<&str>) -> Result<Url, ()> {
    let mut target = base.clone();
    target.set_scheme("ws")?;
    target.set_path("/ws");
    target.set_query(query);
    Ok(target)
}

async fn relay_websocket(client: WebSocket, target: Url) {
    let (upstream, _) = match tokio_tungstenite::connect_async(target.as_str()).await {
        Ok(connection) => connection,
        Err(_) => {
            tracing::warn!("ComfyUI WebSocket connection failed");
            return;
        }
    };
    let (mut client_sink, mut client_stream) = client.split();
    let (mut upstream_sink, mut upstream_stream) = upstream.split();

    let client_to_upstream = async {
        while let Some(Ok(message)) = client_stream.next().await {
            if upstream_sink.send(to_upstream(message)).await.is_err() {
                break;
            }
        }
    };
    let upstream_to_client = async {
        while let Some(Ok(message)) = upstream_stream.next().await {
            let Some(message) = from_upstream(message) else {
                continue;
            };
            if client_sink.send(message).await.is_err() {
                break;
            }
        }
    };
    tokio::select! {
        () = client_to_upstream => {},
        () = upstream_to_client => {},
    }
}

fn to_upstream(message: Message) -> tokio_tungstenite::tungstenite::Message {
    use tokio_tungstenite::tungstenite::Message as UpstreamMessage;

    match message {
        Message::Text(text) => UpstreamMessage::Text(text.to_string().into()),
        Message::Binary(data) => UpstreamMessage::Binary(data),
        Message::Ping(data) => UpstreamMessage::Ping(data),
        Message::Pong(data) => UpstreamMessage::Pong(data),
        Message::Close(frame) => UpstreamMessage::Close(frame.map(|frame| {
            tokio_tungstenite::tungstenite::protocol::CloseFrame {
                code: frame.code.into(),
                reason: frame.reason.to_string().into(),
            }
        })),
    }
}

fn from_upstream(message: tokio_tungstenite::tungstenite::Message) -> Option<Message> {
    use tokio_tungstenite::tungstenite::Message as UpstreamMessage;

    Some(match message {
        UpstreamMessage::Text(text) => Message::Text(text.to_string().into()),
        UpstreamMessage::Binary(data) => Message::Binary(data),
        UpstreamMessage::Ping(data) => Message::Ping(data),
        UpstreamMessage::Pong(data) => Message::Pong(data),
        UpstreamMessage::Close(frame) => Message::Close(frame.map(|frame| CloseFrame {
            code: frame.code.into(),
            reason: frame.reason.to_string().into(),
        })),
        UpstreamMessage::Frame(_) => return None,
    })
}

async fn proxy_comfyui(State(state): State<BridgeState>, request: Request<Body>) -> Response<Body> {
    proxy(state, "comfyui", request).await
}

async fn proxy_ollama(State(state): State<BridgeState>, request: Request<Body>) -> Response<Body> {
    proxy(state, "ollama", request).await
}

async fn proxy(state: BridgeState, service: &str, request: Request<Body>) -> Response<Body> {
    let target = match service {
        "comfyui" => state.comfyui,
        "ollama" => state.ollama,
        _ => unreachable!("proxy routes select a configured service"),
    };
    let prefix = format!("/{service}");
    let path_and_query = request
        .uri()
        .path_and_query()
        .map_or("/", |value| value.as_str());
    let suffix = path_and_query.strip_prefix(&prefix).unwrap_or_default();
    let target_url = format!("{}{suffix}", target.as_str().trim_end_matches('/'));
    let (parts, body) = request.into_parts();
    let mut headers = parts.headers;
    strip_hop_by_hop_headers(&mut headers);

    let body = reqwest::Body::wrap_stream(body.into_data_stream());
    let upstream = match state
        .client
        .request(parts.method, target_url)
        .headers(headers)
        .body(body)
        .send()
        .await
    {
        Ok(response) => response,
        Err(_) => {
            tracing::warn!(service, "upstream request failed");
            return (
                StatusCode::BAD_GATEWAY,
                Json(BridgeError {
                    error: "upstream service unavailable",
                }),
            )
                .into_response();
        }
    };

    let status = upstream.status();
    let mut headers = upstream.headers().clone();
    strip_hop_by_hop_headers(&mut headers);
    let stream = upstream
        .bytes_stream()
        .map(|chunk| chunk.map_err(std::io::Error::other));
    match Response::builder()
        .status(status)
        .body(Body::from_stream(stream))
    {
        Ok(mut response) => {
            *response.headers_mut() = headers;
            response
        }
        Err(error) => {
            tracing::error!(%error, "could not build upstream response");
            (StatusCode::BAD_GATEWAY, "invalid upstream response").into_response()
        }
    }
}

fn strip_hop_by_hop_headers(headers: &mut HeaderMap) {
    const HOP_BY_HOP: [&str; 8] = [
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ];
    let connection_headers = headers
        .get(header::CONNECTION)
        .and_then(|value| value.to_str().ok())
        .into_iter()
        .flat_map(|value| value.split(','))
        .filter_map(|name| HeaderName::from_bytes(name.trim().as_bytes()).ok())
        .collect::<Vec<_>>();
    for name in connection_headers {
        headers.remove(name);
    }
    for name in HOP_BY_HOP {
        headers.remove(HeaderName::from_static(name));
    }
    headers.remove(header::HOST);
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use axum::{body::Body, http::Request, routing::any, Router};
    use futures_util::{SinkExt, StreamExt};
    use tokio::net::TcpListener;
    use tokio_tungstenite::{accept_async, connect_async, tungstenite::Message as UpstreamMessage};
    use url::Url;

    use super::{proxy, router, validate_endpoint, websocket_url, BridgeState};

    #[test]
    fn endpoints_accept_loopback_and_configured_compose_hosts_only() {
        assert!(
            validate_endpoint("BRIDGE_COMFYUI_URL", "http://127.0.0.1:8188", "comfyui").is_ok()
        );
        assert!(validate_endpoint("BRIDGE_COMFYUI_URL", "http://[::1]:8188", "comfyui").is_ok());
        assert!(validate_endpoint("BRIDGE_COMFYUI_URL", "http://comfyui:8188", "comfyui").is_ok());
        assert!(validate_endpoint("BRIDGE_COMFYUI_URL", "http://ollama:11434", "comfyui").is_err());
        assert!(
            validate_endpoint("BRIDGE_COMFYUI_URL", "http://example.com:8188", "comfyui").is_err()
        );
        assert!(
            validate_endpoint("BRIDGE_COMFYUI_URL", "https://127.0.0.1:8188", "comfyui").is_err()
        );
    }

    #[test]
    fn websocket_url_targets_comfyui_ws_and_keeps_query() {
        let base = Url::parse("http://comfyui:8188").expect("base URL");
        let target = websocket_url(&base, Some("clientId=abc")).expect("WebSocket URL");
        assert_eq!(target.as_str(), "ws://comfyui:8188/ws?clientId=abc");
    }

    #[tokio::test]
    async fn websocket_proxy_relays_messages() {
        let comfyui_listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ComfyUI test socket");
        let comfyui_address = comfyui_listener.local_addr().expect("ComfyUI address");
        let comfyui_task = tokio::spawn(async move {
            let (socket, _) = comfyui_listener.accept().await.expect("accept bridge");
            let mut socket = accept_async(socket).await.expect("upgrade ComfyUI socket");
            let message = socket
                .next()
                .await
                .expect("receive prompt event")
                .expect("message");
            assert_eq!(message, UpstreamMessage::Text("hello".into()));
            socket
                .send(UpstreamMessage::Text("world".into()))
                .await
                .expect("send ComfyUI event");
        });

        let bridge_listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind bridge test socket");
        let bridge_address = bridge_listener.local_addr().expect("bridge address");
        let state = BridgeState {
            client: reqwest::Client::new(),
            comfyui: Url::parse(&format!("http://{comfyui_address}")).expect("ComfyUI URL"),
            ollama: Url::parse("http://127.0.0.1:11434").expect("Ollama URL"),
        };
        let bridge_task = tokio::spawn(async move {
            axum::serve(bridge_listener, router(state))
                .await
                .expect("serve bridge test");
        });

        let (mut client, _) =
            connect_async(format!("ws://{bridge_address}/comfyui/ws?clientId=test"))
                .await
                .expect("connect to bridge");
        client
            .send(UpstreamMessage::Text("hello".into()))
            .await
            .expect("send client event");
        let message = client
            .next()
            .await
            .expect("receive bridge event")
            .expect("message");
        assert_eq!(message, UpstreamMessage::Text("world".into()));
        drop(client);

        comfyui_task.await.expect("ComfyUI task");
        bridge_task.abort();
        let _ = bridge_task.await;
    }

    #[tokio::test]
    async fn proxy_preserves_method_path_query_body_status_and_response_body() {
        let backend = Router::new().route(
            "/{*path}",
            any(|request: Request<Body>| async move {
                let method = request.method().to_string();
                let uri = request.uri().to_string();
                let body = axum::body::to_bytes(request.into_body(), usize::MAX)
                    .await
                    .expect("read test body");
                (
                    axum::http::StatusCode::CREATED,
                    format!("{method} {uri} {}", String::from_utf8_lossy(&body)),
                )
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind backend");
        let address: SocketAddr = listener.local_addr().expect("backend address");
        tokio::spawn(async move {
            axum::serve(listener, backend).await.expect("serve backend");
        });

        let upstream = Url::parse(&format!("http://{address}")).expect("test URL");
        for (service, route, expected) in [
            (
                "comfyui",
                "/comfyui/prompt?clientId=test",
                r#"POST /prompt?clientId=test {"prompt":"test"}"#,
            ),
            (
                "ollama",
                "/ollama/api/generate",
                r#"POST /api/generate {"model":"test"}"#,
            ),
        ] {
            let state = BridgeState {
                client: reqwest::Client::new(),
                comfyui: upstream.clone(),
                ollama: upstream.clone(),
            };
            let body = if service == "comfyui" {
                r#"{"prompt":"test"}"#
            } else {
                r#"{"model":"test"}"#
            };
            let request = Request::builder()
                .method("POST")
                .uri(route)
                .body(Body::from(body))
                .expect("request");
            let response = proxy(state, service, request).await;
            assert_eq!(response.status(), axum::http::StatusCode::CREATED);
            assert_eq!(
                axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .expect("response body"),
                expected
            );
        }
    }
}
