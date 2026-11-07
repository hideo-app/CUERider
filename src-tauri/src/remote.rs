//! Remote control from a browser on the local network: a phone or a tablet runs the remote
//! page (`remote.html`) and controls CueRider through a WebSocket.
//!
//! - `GET /`        → the remote page (dev: proxied from Vite, release: embedded assets)
//! - `GET /assets/…`→ its scripts and styles
//! - `GET /ws`      → the control socket
//!
//! Its own listener, on all interfaces, separate from the web outputs' server (127.0.0.1):
//! nothing of `/media` or the outputs' relay is reachable from the network.
//!
//! Access keys: the page's first message must be `{"t":"hello","key":"…"}` with one of the
//! keys set in Settings (each with a role), within a few seconds, or the socket is closed.
//! After that every `{"t":"osc","address":…,"args":[…]}` goes to the frontend as a
//! `remote-in` event with the key's role; the frontend checks the role (remoteRoles.ts) and
//! runs it through the same QLab dictionary as OSC. Answers and pushes go back as JSON.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::{header, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, Runtime};

// default port: 7700 (remoteControl.ts)
use tokio::sync::{mpsc, watch};

/// time the page has to say its key
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// the largest message a page may send
const MAX_MESSAGE: usize = 16 * 1024;
/// commands per second a page may send (a fader dragged sends ~30); a burst of twice that
const RATE: f64 = 60.0;

#[derive(Clone, serde::Deserialize, serde::Serialize, PartialEq, Debug)]
pub struct RemoteKey {
  pub id: String,
  pub name: String,
  /// 'view' | 'operate' | 'full' (checked by the frontend; any other value is 'view')
  pub role: String,
  pub token: String,
}

struct Client {
  tx: mpsc::UnboundedSender<Message>,
  key_id: String,
  name: String,
  role: String,
  addr: SocketAddr,
}

struct Running {
  port: u16,
  stop: watch::Sender<bool>,
}

#[derive(Default)]
pub struct RemoteState {
  running: Mutex<Option<Running>>,
}

/// what the server needs of the app (a test stands in for it)
trait Host: Send + Sync + 'static {
  fn emit(&self, event: &str, payload: Value);
  /// an embedded frontend file: (MIME type, bytes)
  fn asset(&self, path: &str) -> Option<(String, Vec<u8>)>;
  /// a page left
  fn left(&self, conn: &str);
}

impl<R: Runtime> Host for AppHandle<R> {
  fn emit(&self, event: &str, payload: Value) {
    let _ = Emitter::emit(self, event, payload);
  }
  fn asset(&self, path: &str) -> Option<(String, Vec<u8>)> {
    self.asset_resolver().get(path.to_string()).map(|a| (a.mime_type, a.bytes))
  }
  fn left(&self, conn: &str) {
    if let Some(osc) = self.try_state::<crate::osc::OscState>() {
      osc.forget(conn);
    }
  }
}

struct Shared {
  host: Box<dyn Host>,
  keys: Arc<RwLock<Vec<RemoteKey>>>,
  next_id: AtomicU64,
}

/// keys in force (shared with the running server)
fn keys() -> &'static Arc<RwLock<Vec<RemoteKey>>> {
  static KEYS: OnceLock<Arc<RwLock<Vec<RemoteKey>>>> = OnceLock::new();
  KEYS.get_or_init(Default::default)
}

/// pages that said a valid key, by connection id
fn clients() -> &'static Mutex<HashMap<u64, Client>> {
  static CLIENTS: OnceLock<Mutex<HashMap<u64, Client>>> = OnceLock::new();
  CLIENTS.get_or_init(Default::default)
}

fn conn_id(conn: &str) -> Option<u64> {
  conn.strip_prefix("ws:")?.parse().ok()
}

/// a JSON message to one page (`ws:<id>`); false when it is gone
pub fn send(conn: &str, msg: &Value) -> bool {
  let Some(id) = conn_id(conn) else { return false };
  let c = clients().lock().unwrap();
  match c.get(&id) {
    Some(cl) => cl.tx.send(Message::Text(msg.to_string().into())).is_ok(),
    None => false,
  }
}

/// constant-time comparison: a wrong key takes as long whatever it shares with a right one
fn same(a: &str, b: &str) -> bool {
  let (a, b) = (a.as_bytes(), b.as_bytes());
  if a.len() != b.len() {
    return false;
  }
  a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn find_key(keys: &[RemoteKey], token: &str) -> Option<RemoteKey> {
  // short keys are refused outright: a key is 22+ random characters (remoteControl.ts)
  if token.len() < 16 {
    return None;
  }
  keys.iter().find(|k| same(&k.token, token)).cloned()
}

/// token bucket: true when one more message may pass
struct Bucket {
  level: f64,
  at: Instant,
}

impl Bucket {
  fn new() -> Self {
    Bucket { level: RATE * 2.0, at: Instant::now() }
  }
  fn take(&mut self) -> bool {
    let now = Instant::now();
    self.level = (self.level + now.duration_since(self.at).as_secs_f64() * RATE).min(RATE * 2.0);
    self.at = now;
    if self.level >= 1.0 {
      self.level -= 1.0;
      true
    } else {
      false
    }
  }
}

#[derive(Clone, serde::Serialize)]
struct RemoteIn {
  conn: String,
  role: String,
  address: String,
  args: Vec<Value>,
}

#[derive(Clone, serde::Serialize)]
struct RemoteJoined {
  conn: String,
  role: String,
  name: String,
}

pub fn start<R: Runtime>(app: &AppHandle<R>, port: u16) -> Result<u16, String> {
  let state = app.state::<RemoteState>();
  if let Some(r) = state.running.lock().unwrap().as_ref() {
    if r.port == port {
      return Ok(port);
    }
  }
  stop_inner(&state);
  let std_listener = std::net::TcpListener::bind(SocketAddr::new(IpAddr::from([0, 0, 0, 0]), port)).map_err(|e| format!("TCP {port}: {e}"))?;
  let (stop_tx, stop_rx) = watch::channel(false);
  serve(std_listener, Box::new(app.clone()), stop_rx, |f| {
    tauri::async_runtime::spawn(f);
  })?;
  *state.running.lock().unwrap() = Some(Running { port, stop: stop_tx });
  Ok(port)
}

fn serve(
  std_listener: std::net::TcpListener,
  host: Box<dyn Host>,
  mut stop_rx: watch::Receiver<bool>,
  spawn: impl FnOnce(std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>),
) -> Result<(), String> {
  std_listener.set_nonblocking(true).map_err(|e| e.to_string())?;
  let shared = Arc::new(Shared { host, keys: keys().clone(), next_id: AtomicU64::new(1) });
  let router = Router::new()
    .route("/", get(page))
    .route("/remote", get(page))
    .route("/ws", get(ws_upgrade))
    .fallback(get(asset))
    .with_state(shared);

  spawn(Box::pin(async move {
    let Ok(listener) = tokio::net::TcpListener::from_std(std_listener) else { return };
    let serve = axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).with_graceful_shutdown(async move {
      let _ = stop_rx.changed().await;
    });
    if let Err(e) = serve.await {
      log::error!("remote server stopped: {e}");
    }
  }));
  Ok(())
}

fn stop_inner(state: &RemoteState) {
  if let Some(r) = state.running.lock().unwrap().take() {
    let _ = r.stop.send(true);
  }
  // closing their senders ends every page's socket
  clients().lock().unwrap().clear();
}

/// keys changed: pages whose key is gone are closed, the others take their key's new role
fn apply_keys(new: Vec<RemoteKey>) {
  let mut c = clients().lock().unwrap();
  c.retain(|_, cl| match new.iter().find(|k| k.id == cl.key_id) {
    Some(k) => {
      if cl.role != k.role || cl.name != k.name {
        cl.role = k.role.clone();
        cl.name = k.name.clone();
        let _ = cl.tx.send(Message::Text(json!({ "t": "welcome", "role": k.role, "name": k.name }).to_string().into()));
      }
      true
    }
    None => false,
  });
  *keys().write().unwrap() = new;
}

async fn page(State(s): State<Arc<Shared>>) -> Response {
  file(&s, "remote.html").await
}

async fn asset(State(s): State<Arc<Shared>>, uri: Uri) -> Response {
  let path = uri.path().trim_start_matches('/');
  // only what the remote page loads: never the operator's own page
  let dev = cfg!(debug_assertions) && (path.starts_with("src/") || path.starts_with("@") || path.starts_with("node_modules/"));
  if !(path.starts_with("assets/") || path == "favicon.svg" || dev) || path.contains("..") {
    return StatusCode::NOT_FOUND.into_response();
  }
  file(&s, &format!("{path}{}", uri.query().map(|q| format!("?{q}")).unwrap_or_default())).await
}

async fn file(s: &Shared, path: &str) -> Response {
  if cfg!(debug_assertions) {
    // dev: the frontend lives in Vite (localhost only): fetch it for the phone
    let url = format!("http://localhost:5175/{path}");
    let res = tauri::async_runtime::spawn_blocking(move || -> Option<(String, Vec<u8>)> {
      let mut r = ureq::get(&url).call().ok()?;
      let ct = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("application/octet-stream").to_string();
      let body = r.body_mut().read_to_vec().ok()?;
      Some((ct, body))
    })
    .await
    .ok()
    .flatten();
    return match res {
      Some((ct, body)) => ([(header::CONTENT_TYPE, ct), (header::CACHE_CONTROL, "no-store".into())], body).into_response(),
      None => StatusCode::NOT_FOUND.into_response(),
    };
  }
  let path = path.split('?').next().unwrap_or_default().to_string();
  match s.host.asset(&path) {
    Some((mime, bytes)) => ([(header::CONTENT_TYPE, mime)], bytes).into_response(),
    None => StatusCode::NOT_FOUND.into_response(),
  }
}

async fn ws_upgrade(ws: WebSocketUpgrade, ConnectInfo(addr): ConnectInfo<SocketAddr>, State(s): State<Arc<Shared>>) -> Response {
  ws.max_message_size(MAX_MESSAGE).max_frame_size(MAX_MESSAGE).on_upgrade(move |socket| client(socket, addr, s))
}

#[derive(serde::Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum FromPage {
  Hello { key: String },
  Osc { address: String, #[serde(default)] args: Vec<Value> },
  Ping,
}

async fn client(socket: WebSocket, addr: SocketAddr, s: Arc<Shared>) {
  let (mut sink, mut stream) = socket.split();

  // ---- the key first ----
  let hello = tokio::time::timeout(HELLO_TIMEOUT, stream.next()).await;
  let key = match hello {
    Ok(Some(Ok(Message::Text(t)))) => match serde_json::from_str::<FromPage>(&t) {
      Ok(FromPage::Hello { key }) => find_key(&s.keys.read().unwrap(), &key),
      _ => None,
    },
    _ => None,
  };
  let Some(key) = key else {
    log::warn!("remote: {addr} refused (no valid key)");
    // a refused page waits a little: guessing keys gets slow
    tokio::time::sleep(Duration::from_millis(800)).await;
    let _ = sink.send(Message::Text(json!({ "t": "denied" }).to_string().into())).await;
    let _ = sink.close().await;
    return;
  };

  let id = s.next_id.fetch_add(1, Ordering::Relaxed);
  let conn = format!("ws:{id}");
  let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
  let _ = tx.send(Message::Text(json!({ "t": "welcome", "role": key.role, "name": key.name }).to_string().into()));
  {
    let mut c = clients().lock().unwrap();
    // one device per key: the one that had it is told and closed (a copied link shows at once)
    let older: Vec<u64> = c.iter().filter(|(_, cl)| cl.key_id == key.id).map(|(id, _)| *id).collect();
    for old in older {
      if let Some(cl) = c.remove(&old) {
        log::info!("remote: {} replaced by {addr} (key \"{}\")", cl.addr, key.name);
        let _ = cl.tx.send(Message::Text(json!({ "t": "replaced" }).to_string().into()));
      }
    }
    c.insert(id, Client { tx, key_id: key.id.clone(), name: key.name.clone(), role: key.role.clone(), addr });
  }
  log::info!("remote: {addr} connected as \"{}\" ({})", key.name, key.role);
  s.host.emit("remote-joined", json!(RemoteJoined { conn: conn.clone(), role: key.role.clone(), name: key.name.clone() }));

  let forward = tokio::spawn(async move {
    while let Some(m) = rx.recv().await {
      if sink.send(m).await.is_err() {
        break;
      }
    }
    let _ = sink.close().await;
  });

  let mut bucket = Bucket::new();
  while let Some(Ok(msg)) = stream.next().await {
    let Message::Text(t) = msg else { continue };
    if !bucket.take() {
      continue;
    }
    match serde_json::from_str::<FromPage>(&t) {
      Ok(FromPage::Osc { address, args }) if address.starts_with('/') => {
        // the role as it is now (Settings may have changed it)
        let Some(role) = clients().lock().unwrap().get(&id).map(|c| c.role.clone()) else { break };
        s.host.emit("remote-in", json!(RemoteIn { conn: conn.clone(), role, address, args }));
      }
      Ok(FromPage::Ping) => {
        send(&conn, &json!({ "t": "pong" }));
      }
      _ => {}
    }
    // closed from Settings (key removed, server stopped)
    if !clients().lock().unwrap().contains_key(&id) {
      break;
    }
  }
  clients().lock().unwrap().remove(&id);
  forward.abort();
  log::info!("remote: {addr} left");
  s.host.left(&conn);
  s.host.emit("remote-left", json!(conn));
}

// ---------------------------------------------------------------- commands

/// on with these keys (the server restarts only when the port changes), or off
#[tauri::command]
pub fn remote_configure<R: Runtime>(app: AppHandle<R>, state: tauri::State<'_, RemoteState>, enabled: bool, port: u16, keys: Vec<RemoteKey>) -> Result<u16, String> {
  apply_keys(keys);
  if !enabled {
    stop_inner(&state);
    return Ok(0);
  }
  start(&app, port)
}

#[derive(serde::Serialize)]
pub struct RemoteClientInfo {
  conn: String,
  name: String,
  role: String,
  addr: String,
}

#[derive(serde::Serialize)]
pub struct RemoteStatus {
  running: bool,
  port: u16,
  clients: Vec<RemoteClientInfo>,
}

#[tauri::command]
pub fn remote_status(state: tauri::State<'_, RemoteState>) -> RemoteStatus {
  let running = state.running.lock().unwrap();
  let mut list: Vec<RemoteClientInfo> = clients()
    .lock()
    .unwrap()
    .iter()
    .map(|(id, c)| RemoteClientInfo { conn: format!("ws:{id}"), name: c.name.clone(), role: c.role.clone(), addr: c.addr.ip().to_string() })
    .collect();
  list.sort_by(|a, b| a.conn.cmp(&b.conn));
  RemoteStatus { running: running.is_some(), port: running.as_ref().map(|r| r.port).unwrap_or(0), clients: list }
}

/// a message (JSON text) to one page, or to all of them (`conn` = None)
#[tauri::command]
pub fn remote_send(conn: Option<String>, json: String) {
  let c = clients().lock().unwrap();
  for (id, cl) in c.iter() {
    if conn.as_deref().map(|x| conn_id(x) == Some(*id)).unwrap_or(true) {
      let _ = cl.tx.send(Message::Text(json.clone().into()));
    }
  }
}

/// this computer's IPv4 addresses on the local network (for the links shown in Settings)
#[tauri::command]
pub fn remote_addresses() -> Vec<String> {
  let mut out: Vec<String> = Vec::new();
  // the address the system would use towards the internet (no packet is sent)
  if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
    if sock.connect("192.0.2.1:9").is_ok() {
      if let Ok(a) = sock.local_addr() {
        if !a.ip().is_unspecified() && !a.ip().is_loopback() {
          out.push(a.ip().to_string());
        }
      }
    }
  }
  // the others, by the computer's name
  if let Ok(host) = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")) {
    if let Ok(addrs) = std::net::ToSocketAddrs::to_socket_addrs(&(host.as_str(), 0)) {
      for a in addrs {
        if let IpAddr::V4(v4) = a.ip() {
          let s = v4.to_string();
          if !v4.is_loopback() && !v4.is_link_local() && !out.contains(&s) {
            out.push(s);
          }
        }
      }
    }
  }
  out
}

/// a QR code of `text` as an SVG (black on white, with its quiet zone)
#[tauri::command]
pub fn remote_qr(text: String) -> Result<String, String> {
  qr_svg(&text)
}

fn qr_svg(text: &str) -> Result<String, String> {
  let code = qrcode::QrCode::new(text.as_bytes()).map_err(|e| e.to_string())?;
  let w = code.width();
  let colors = code.to_colors();
  let q = 4; // quiet zone
  let size = w + 2 * q;
  let mut path = String::new();
  for y in 0..w {
    for x in 0..w {
      if colors[y * w + x] == qrcode::Color::Dark {
        path.push_str(&format!("M{} {}h1v1h-1z", x + q, y + q));
      }
    }
  }
  Ok(format!(
    r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}" shape-rendering="crispEdges"><rect width="{size}" height="{size}" fill="#fff"/><path d="{path}" fill="#000"/></svg>"##
  ))
}

#[cfg(test)]
mod tests {
  use super::*;

  fn key(id: &str, role: &str, token: &str) -> RemoteKey {
    RemoteKey { id: id.into(), name: id.into(), role: role.into(), token: token.into() }
  }

  #[test]
  fn keys_are_matched_exactly_and_short_ones_refused() {
    let keys = vec![key("a", "operate", "abcdefghijklmnopqrstuv"), key("b", "view", "short")];
    assert_eq!(find_key(&keys, "abcdefghijklmnopqrstuv").map(|k| k.id), Some("a".into()));
    assert!(find_key(&keys, "abcdefghijklmnopqrstuw").is_none());
    assert!(find_key(&keys, "abcdefghijklmnopqrstu").is_none());
    // a key too short to be one of ours never matches, even if set
    assert!(find_key(&keys, "short").is_none());
    assert!(find_key(&keys, "").is_none());
  }

  #[test]
  fn the_bucket_lets_a_burst_through_then_the_rate() {
    let mut b = Bucket::new();
    let passed = (0..1000).filter(|_| b.take()).count();
    assert!(passed >= (RATE * 2.0) as usize && passed <= (RATE * 2.0) as usize + 2, "{passed}");
  }

  #[test]
  fn qr_is_an_svg_with_modules() {
    let svg = qr_svg("http://192.168.1.20:7700/#k=abcdefghijklmnopqrstuv").unwrap();
    assert!(svg.starts_with("<svg") && svg.contains("h1v1h-1z"));
  }

  #[test]
  fn page_messages_parse() {
    assert!(matches!(serde_json::from_str::<FromPage>(r#"{"t":"hello","key":"x"}"#), Ok(FromPage::Hello { .. })));
    match serde_json::from_str::<FromPage>(r#"{"t":"osc","address":"/go"}"#) {
      Ok(FromPage::Osc { address, args }) => assert_eq!((address.as_str(), args.len()), ("/go", 0)),
      _ => panic!(),
    }
    assert!(serde_json::from_str::<FromPage>(r#"{"t":"other"}"#).is_err());
  }

  struct TestHost(Arc<Mutex<Vec<(String, Value)>>>);
  impl Host for TestHost {
    fn emit(&self, event: &str, payload: Value) {
      self.0.lock().unwrap().push((event.to_string(), payload));
    }
    fn asset(&self, path: &str) -> Option<(String, Vec<u8>)> {
      (path == "remote.html").then(|| ("text/html".to_string(), b"<html>remote</html>".to_vec()))
    }
    fn left(&self, _: &str) {}
  }

  /// a real socket: no key -> refused; a key -> welcome, its commands become `remote-in`
  #[test]
  fn a_page_needs_a_key() {
    apply_keys(vec![key("k1", "operate", "abcdefghijklmnopqrstuv")]);
    let got = Arc::new(Mutex::new(Vec::new()));
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop_tx, stop_rx) = watch::channel(false);
    let handle = rt.handle().clone();
    serve(listener, Box::new(TestHost(got.clone())), stop_rx, move |f| {
      handle.spawn(f);
    })
    .unwrap();
    rt.block_on(async {
      use tokio_tungstenite::tungstenite::Message as M;
      let url = format!("ws://127.0.0.1:{port}/ws");
      // wrong key
      let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
      ws.send(M::Text(r#"{"t":"hello","key":"zzzzzzzzzzzzzzzzzzzzzz"}"#.into())).await.unwrap();
      let m = ws.next().await.unwrap().unwrap();
      assert!(m.to_text().unwrap().contains("denied"));
      // right key
      let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
      ws.send(M::Text(r#"{"t":"hello","key":"abcdefghijklmnopqrstuv"}"#.into())).await.unwrap();
      let m = ws.next().await.unwrap().unwrap();
      assert!(m.to_text().unwrap().contains(r#""role":"operate""#));
      ws.send(M::Text(r#"{"t":"osc","address":"/go","args":[]}"#.into())).await.unwrap();
      ws.send(M::Text(r#"{"t":"ping"}"#.into())).await.unwrap();
      let m = ws.next().await.unwrap().unwrap();
      assert!(m.to_text().unwrap().contains("pong"));
      // a second device with the same key: the first one is told and closed
      let (mut ws2, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
      ws2.send(M::Text(r#"{"t":"hello","key":"abcdefghijklmnopqrstuv"}"#.into())).await.unwrap();
      let m = ws2.next().await.unwrap().unwrap();
      assert!(m.to_text().unwrap().contains("welcome"));
      let m = ws.next().await.unwrap().unwrap();
      assert!(m.to_text().unwrap().contains("replaced"));
      let ended = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
          match ws.next().await {
            None | Some(Err(_)) | Some(Ok(M::Close(_))) => break,
            _ => {}
          }
        }
      })
      .await;
      assert!(ended.is_ok());
      let ws = &mut ws2;
      // the key removed in Settings: the page is closed
      apply_keys(vec![]);
      let end = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
          match ws.next().await {
            None | Some(Err(_)) | Some(Ok(M::Close(_))) => break,
            _ => {}
          }
        }
      })
      .await;
      assert!(end.is_ok());
      // the server notices it is gone
      for _ in 0..100 {
        if got.lock().unwrap().iter().any(|(e, _)| e == "remote-left") {
          break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
      }
    });
    let events = got.lock().unwrap().clone();
    assert!(events.iter().any(|(e, p)| e == "remote-joined" && p["role"] == "operate"));
    assert!(events.iter().any(|(e, p)| e == "remote-in" && p["address"] == "/go" && p["role"] == "operate"));
    assert!(events.iter().any(|(e, _)| e == "remote-left"));
    let _ = stop_tx.send(true);
  }
}
