//! Local HTTP server so OBS (Browser Source) can show CueRider video cues.
//!
//! - `GET /obs`          → the output page (dev: redirect to Vite, release: embedded assets)
//! - `GET /ws`           → WebSocket relay: every text message is forwarded to all other clients
//! - `GET /media?path=…` → streams a local media file (supports Range, needed for seeking)
//!
//! Bound to 127.0.0.1 only.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Request, State};
use axum::http::{header, StatusCode, Uri};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use tauri::{AppHandle, Runtime};
use tokio::sync::broadcast;
use tower::ServiceExt;
use tower_http::cors::CorsLayer;
use tower_http::services::ServeFile;

pub const DEFAULT_PORT: u16 = 7531;

const MEDIA_EXT: &[&str] = &[
  "mp3", "wav", "ogg", "oga", "flac", "m4a", "aac", "opus", "webm", "mp4", "m4v", "mov", "mkv", "ogv",
];

pub struct ObsServer {
  pub port: u16,
}

struct Hub<R: Runtime> {
  tx: broadcast::Sender<(u64, String)>,
  next_id: AtomicU64,
  app: AppHandle<R>,
  port: u16,
}

pub fn start<R: Runtime>(app: AppHandle<R>) -> Option<u16> {
  // find a free port synchronously so we can report it right away
  let std_listener = (DEFAULT_PORT..DEFAULT_PORT + 20)
    .find_map(|p| std::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], p))).ok())?;
  let port = std_listener.local_addr().ok()?.port();
  std_listener.set_nonblocking(true).ok()?;

  let (tx, _) = broadcast::channel(512);
  let hub = Arc::new(Hub { tx, next_id: AtomicU64::new(1), app, port });

  let router = Router::new()
    .route("/", get(page))
    .route("/obs", get(page))
    .route("/ws", get(ws_upgrade))
    .route("/media", get(media))
    .fallback(get(asset))
    .layer(CorsLayer::permissive())
    .with_state(hub);

  tauri::async_runtime::spawn(async move {
    match tokio::net::TcpListener::from_std(std_listener) {
      Ok(listener) => {
        if let Err(e) = axum::serve(listener, router).await {
          log::error!("OBS server stopped: {e}");
        }
      }
      Err(e) => log::error!("OBS server listener error: {e}"),
    }
  });
  Some(port)
}

async fn page<R: Runtime>(State(hub): State<Arc<Hub<R>>>) -> Response {
  let target = format!("output.html?ws={}", hub.port);
  if cfg!(debug_assertions) {
    // dev: frontend is served by Vite
    Redirect::temporary(&format!("http://localhost:5173/{target}")).into_response()
  } else {
    Redirect::temporary(&format!("/{target}")).into_response()
  }
}

/// release builds: serve the frontend embedded in the binary
async fn asset<R: Runtime>(State(hub): State<Arc<Hub<R>>>, uri: Uri) -> Response {
  let path = uri.path().trim_start_matches('/').to_string();
  match hub.app.asset_resolver().get(path) {
    Some(a) => ([(header::CONTENT_TYPE, a.mime_type)], a.bytes).into_response(),
    None => StatusCode::NOT_FOUND.into_response(),
  }
}

#[derive(serde::Deserialize)]
struct MediaQuery {
  path: String,
}

async fn media(req: Request) -> Response {
  let Some(q) = req.uri().query().and_then(|q| serde_urlencoded::from_str::<MediaQuery>(q).ok()) else {
    return StatusCode::BAD_REQUEST.into_response();
  };
  let path = PathBuf::from(&q.path);
  let ok_ext = path
    .extension()
    .and_then(|e| e.to_str())
    .map(|e| MEDIA_EXT.contains(&e.to_ascii_lowercase().as_str()))
    .unwrap_or(false);
  if !ok_ext || !path.is_file() {
    return StatusCode::NOT_FOUND.into_response();
  }
  match ServeFile::new(path).oneshot(req).await {
    Ok(res) => res.map(Body::new).into_response(),
    Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
  }
}

async fn ws_upgrade<R: Runtime>(ws: WebSocketUpgrade, State(hub): State<Arc<Hub<R>>>) -> Response {
  ws.on_upgrade(move |socket| client(socket, hub))
}

async fn client<R: Runtime>(socket: WebSocket, hub: Arc<Hub<R>>) {
  let id = hub.next_id.fetch_add(1, Ordering::Relaxed);
  let (mut sink, mut stream) = socket.split();
  let mut rx = hub.tx.subscribe();
  let forward = tokio::spawn(async move {
    loop {
      match rx.recv().await {
        Ok((from, text)) if from != id => {
          if sink.send(Message::Text(text.into())).await.is_err() {
            break;
          }
        }
        Ok(_) => {}
        Err(broadcast::error::RecvError::Lagged(_)) => {}
        Err(_) => break,
      }
    }
  });
  while let Some(Ok(msg)) = stream.next().await {
    if let Message::Text(t) = msg {
      let _ = hub.tx.send((id, t.to_string()));
    }
  }
  forward.abort();
}

#[tauri::command]
pub fn obs_server_port(state: tauri::State<'_, ObsServer>) -> u16 {
  state.port
}
