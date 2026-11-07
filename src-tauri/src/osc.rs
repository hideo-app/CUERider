//! QLab-compatible OSC server (UDP + TCP/SLIP on port 53000 by default).
//!
//! Incoming messages are forwarded to the frontend as `osc-in` events; the frontend
//! decides what to do and answers with `osc_reply` / pushes updates with `osc_broadcast`.
//! Replies follow QLab: address `/reply/<original>` with one JSON string argument;
//! UDP replies go to the sender's IP on port 53001, TCP replies on the same connection.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rosc::{decoder, encoder, OscMessage, OscPacket, OscType};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::{mpsc, watch};

pub const REPLY_PORT: u16 = 53001;
const SLIP_END: u8 = 0xC0;
const SLIP_ESC: u8 = 0xDB;
const SLIP_ESC_END: u8 = 0xDC;
const SLIP_ESC_ESC: u8 = 0xDD;

#[derive(Default)]
struct Clients {
  tcp: HashMap<u64, mpsc::UnboundedSender<Vec<u8>>>,
  udp: Option<Arc<UdpSocket>>,
  /// connections that asked for /updates
  subscribers: HashSet<String>,
}

struct Running {
  port: u16,
  stop: watch::Sender<bool>,
}

#[derive(Default)]
pub struct OscState {
  running: Mutex<Option<Running>>,
  clients: Arc<Mutex<Clients>>,
  next_id: AtomicU64,
}

#[derive(Clone, serde::Serialize)]
struct OscIn {
  conn: String,
  address: String,
  args: Vec<Value>,
  /// a UDP datagram that is not OSC: its text (network triggers on plain strings)
  #[serde(skip_serializing_if = "Option::is_none")]
  text: Option<String>,
}

#[derive(serde::Serialize)]
pub struct OscStatus {
  running: bool,
  port: u16,
  tcp_clients: usize,
  subscribers: usize,
}

fn to_json(args: &[OscType]) -> Vec<Value> {
  args
    .iter()
    .map(|a| match a {
      OscType::Int(i) => Value::from(*i),
      OscType::Long(i) => Value::from(*i),
      OscType::Float(f) => Value::from(*f as f64),
      OscType::Double(f) => Value::from(*f),
      OscType::String(s) => Value::from(s.clone()),
      OscType::Bool(b) => Value::from(*b),
      _ => Value::Null,
    })
    .collect()
}

fn from_json(args: &[Value]) -> Vec<OscType> {
  args
    .iter()
    .map(|v| match v {
      Value::Bool(b) => OscType::Bool(*b),
      Value::Number(n) if n.is_i64() => OscType::Int(n.as_i64().unwrap_or(0) as i32),
      Value::Number(n) => OscType::Float(n.as_f64().unwrap_or(0.0) as f32),
      Value::String(s) => OscType::String(s.clone()),
      other => OscType::String(other.to_string()),
    })
    .collect()
}

fn messages(packet: OscPacket, out: &mut Vec<OscMessage>) {
  match packet {
    OscPacket::Message(m) => out.push(m),
    OscPacket::Bundle(b) => {
      for p in b.content {
        messages(p, out);
      }
    }
  }
}

/// what a packet holds: its OSC messages, or (UDP only) a plain text
fn incoming(conn: &str, data: &[u8]) -> Vec<OscIn> {
  if let Ok((_, packet)) = decoder::decode_udp(data) {
    let mut msgs = Vec::new();
    messages(packet, &mut msgs);
    return msgs.into_iter().map(|m| OscIn { conn: conn.to_string(), address: m.addr, args: to_json(&m.args), text: None }).collect();
  }
  if conn.starts_with("udp:") && !data.is_empty() && data[0] != b'/' && data[0] != b'#' {
    // plain text over UDP (a string from a console, a script, another playout)
    let text = String::from_utf8_lossy(data).trim_end_matches(['\0', '\r', '\n']).to_string();
    if !text.is_empty() {
      return vec![OscIn { conn: conn.to_string(), address: String::new(), args: Vec::new(), text: Some(text) }];
    }
  }
  Vec::new()
}

fn emit_packet<R: Runtime>(app: &AppHandle<R>, conn: &str, data: &[u8]) {
  for m in incoming(conn, data) {
    let _ = app.emit("osc-in", m);
  }
}

fn slip_encode(data: &[u8]) -> Vec<u8> {
  let mut out = Vec::with_capacity(data.len() + 2);
  out.push(SLIP_END);
  for &b in data {
    match b {
      SLIP_END => out.extend_from_slice(&[SLIP_ESC, SLIP_ESC_END]),
      SLIP_ESC => out.extend_from_slice(&[SLIP_ESC, SLIP_ESC_ESC]),
      _ => out.push(b),
    }
  }
  out.push(SLIP_END);
  out
}

fn encode(address: &str, args: Vec<OscType>) -> Option<Vec<u8>> {
  encoder::encode(&OscPacket::Message(OscMessage { addr: address.to_string(), args })).ok()
}

fn send_locked(clients: &Clients, conn: &str, bytes: &[u8]) {
  if let Some(id) = conn.strip_prefix("tcp:") {
    if let Some(tx) = id.parse::<u64>().ok().and_then(|id| clients.tcp.get(&id)) {
      let _ = tx.send(slip_encode(bytes));
    }
  } else if let Some(addr) = conn.strip_prefix("udp:") {
    if let (Some(sock), Ok(sa)) = (clients.udp.clone(), addr.parse::<SocketAddr>()) {
      let target = SocketAddr::new(sa.ip(), REPLY_PORT);
      let bytes = bytes.to_vec();
      tauri::async_runtime::spawn(async move {
        let _ = sock.send_to(&bytes, target).await;
      });
    }
  }
}

impl OscState {
  fn send_to(&self, conn: &str, bytes: &[u8]) {
    send_locked(&self.clients.lock().unwrap(), conn, bytes);
  }

  /// a remote page left: it no longer gets updates
  pub fn forget(&self, conn: &str) {
    self.clients.lock().unwrap().subscribers.remove(conn);
  }
}

pub fn start<R: Runtime>(app: &AppHandle<R>, port: u16) -> Result<u16, String> {
  let state = app.state::<OscState>();
  stop_inner(&state);
  let std_udp = std::net::UdpSocket::bind(SocketAddr::new(IpAddr::from([0, 0, 0, 0]), port)).map_err(|e| format!("UDP {port}: {e}"))?;
  std_udp.set_nonblocking(true).map_err(|e| e.to_string())?;
  let std_tcp = std::net::TcpListener::bind(SocketAddr::new(IpAddr::from([0, 0, 0, 0]), port)).map_err(|e| format!("TCP {port}: {e}"))?;
  std_tcp.set_nonblocking(true).map_err(|e| e.to_string())?;
  let (stop_tx, stop_rx) = watch::channel(false);
  *state.running.lock().unwrap() = Some(Running { port, stop: stop_tx });
  let clients = state.clients.clone();

  // ---- UDP ----
  {
    let app = app.clone();
    let clients = clients.clone();
    let mut stop = stop_rx.clone();
    tauri::async_runtime::spawn(async move {
      let Ok(sock) = UdpSocket::from_std(std_udp) else { return };
      let sock = Arc::new(sock);
      clients.lock().unwrap().udp = Some(sock.clone());
      let mut buf = vec![0u8; 65536];
      loop {
        tokio::select! {
          _ = stop.changed() => break,
          r = sock.recv_from(&mut buf) => {
            if let Ok((n, from)) = r {
              emit_packet(&app, &format!("udp:{from}"), &buf[..n]);
            }
          }
        }
      }
      clients.lock().unwrap().udp = None;
    });
  }

  // ---- TCP (SLIP framed, OSC 1.1) ----
  {
    let app = app.clone();
    let mut stop = stop_rx.clone();
    let next_id = Arc::new(AtomicU64::new(state.next_id.fetch_add(1000, Ordering::Relaxed) + 1));
    tauri::async_runtime::spawn(async move {
      let Ok(listener) = TcpListener::from_std(std_tcp) else { return };
      loop {
        tokio::select! {
          _ = stop.changed() => break,
          r = listener.accept() => {
            let Ok((stream, _)) = r else { continue };
            let id = next_id.fetch_add(1, Ordering::Relaxed);
            let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
            clients.lock().unwrap().tcp.insert(id, tx);
            let (mut rd, mut wr) = stream.into_split();
            let app = app.clone();
            let clients = clients.clone();
            let mut stop = stop.clone();
            tauri::async_runtime::spawn(async move {
              while let Some(bytes) = rx.recv().await {
                if wr.write_all(&bytes).await.is_err() { break; }
              }
            });
            tauri::async_runtime::spawn(async move {
              let conn = format!("tcp:{id}");
              let mut frame: Vec<u8> = Vec::new();
              let mut esc = false;
              let mut buf = [0u8; 8192];
              loop {
                let n = tokio::select! {
                  _ = stop.changed() => 0,
                  r = rd.read(&mut buf) => r.unwrap_or(0),
                };
                if n == 0 { break; }
                for &b in &buf[..n] {
                  if esc {
                    frame.push(match b { SLIP_ESC_END => SLIP_END, SLIP_ESC_ESC => SLIP_ESC, other => other });
                    esc = false;
                  } else if b == SLIP_ESC {
                    esc = true;
                  } else if b == SLIP_END {
                    if !frame.is_empty() {
                      emit_packet(&app, &conn, &frame);
                      frame.clear();
                    }
                  } else {
                    frame.push(b);
                  }
                }
              }
              let mut c = clients.lock().unwrap();
              c.tcp.remove(&id);
              c.subscribers.remove(&conn);
            });
          }
        }
      }
    });
  }
  Ok(port)
}

fn stop_inner(state: &OscState) {
  if let Some(r) = state.running.lock().unwrap().take() {
    let _ = r.stop.send(true);
  }
  let mut c = state.clients.lock().unwrap();
  c.tcp.clear();
  c.subscribers.clear();
}

#[tauri::command]
pub fn osc_start<R: Runtime>(app: AppHandle<R>, port: u16) -> Result<u16, String> {
  start(&app, port)
}

#[tauri::command]
pub fn osc_stop(state: tauri::State<'_, OscState>) {
  stop_inner(&state);
}

#[tauri::command]
pub fn osc_status(state: tauri::State<'_, OscState>) -> OscStatus {
  let running = state.running.lock().unwrap();
  let c = state.clients.lock().unwrap();
  OscStatus {
    running: running.is_some(),
    port: running.as_ref().map(|r| r.port).unwrap_or(0),
    tcp_clients: c.tcp.len(),
    subscribers: c.subscribers.len(),
  }
}

/// answer one client: `/reply<address>` with a JSON string
#[tauri::command]
pub fn osc_reply(state: tauri::State<'_, OscState>, conn: String, address: String, json: String) {
  // a remote page (remote.rs): the same answer, as JSON
  if conn.starts_with("ws:") {
    let data = serde_json::from_str::<Value>(&json).unwrap_or(Value::String(json));
    crate::remote::send(&conn, &serde_json::json!({ "t": "reply", "address": address, "reply": data }));
    return;
  }
  if let Some(bytes) = encode(&format!("/reply{address}"), vec![OscType::String(json)]) {
    state.send_to(&conn, &bytes);
  }
}

#[tauri::command]
pub fn osc_subscribe(state: tauri::State<'_, OscState>, conn: String, on: bool) {
  let mut c = state.clients.lock().unwrap();
  if on {
    c.subscribers.insert(conn);
  } else {
    c.subscribers.remove(&conn);
  }
}

/// push an update to every subscribed client
#[tauri::command]
pub fn osc_broadcast(state: tauri::State<'_, OscState>, address: String, args: Vec<Value>) {
  let c = state.clients.lock().unwrap();
  if c.subscribers.is_empty() {
    return;
  }
  let bytes = encode(&address, from_json(&args));
  for conn in &c.subscribers {
    if conn.starts_with("ws:") {
      crate::remote::send(conn, &serde_json::json!({ "t": "update", "address": address, "args": args }));
    } else if let Some(bytes) = &bytes {
      send_locked(&c, conn, bytes);
    }
  }
}

// ---------------------------------------------------------------- Network cues

#[tauri::command]
pub async fn net_osc(host: String, port: u16, address: String, args: Vec<Value>) -> Result<(), String> {
  let bytes = encode(&address, from_json(&args)).ok_or("invalid OSC message")?;
  let sock = UdpSocket::bind("0.0.0.0:0").await.map_err(|e| e.to_string())?;
  sock.send_to(&bytes, (host.as_str(), port)).await.map_err(|e| e.to_string())?;
  Ok(())
}

/// Network cue: a plain text datagram (consoles, routers, other playouts)
#[tauri::command]
pub async fn net_udp(host: String, port: u16, text: String) -> Result<(), String> {
  let sock = UdpSocket::bind("0.0.0.0:0").await.map_err(|e| e.to_string())?;
  sock.send_to(text.as_bytes(), (host.as_str(), port)).await.map_err(|e| e.to_string())?;
  Ok(())
}

#[tauri::command]
pub async fn net_http(method: String, url: String, body: String) -> Result<u16, String> {
  tauri::async_runtime::spawn_blocking(move || {
    let res = match method.as_str() {
      "POST" => ureq::post(&url).header("Content-Type", content_type(&body)).send(body.as_bytes()),
      "PUT" => ureq::put(&url).header("Content-Type", content_type(&body)).send(body.as_bytes()),
      _ => ureq::get(&url).call(),
    };
    match res {
      Ok(r) => Ok(r.status().as_u16()),
      Err(ureq::Error::StatusCode(code)) => Ok(code),
      Err(e) => Err(e.to_string()),
    }
  })
  .await
  .map_err(|e| e.to_string())?
}

fn content_type(body: &str) -> &'static str {
  let b = body.trim_start();
  if b.starts_with('{') || b.starts_with('[') {
    "application/json"
  } else {
    "text/plain; charset=utf-8"
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// what a console or a script sends, through a real UDP socket
  #[test]
  fn reads_osc_and_plain_text_from_the_network() {
    let rx = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let tx = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let to = rx.local_addr().unwrap();
    tx.send_to(&encode("/cuerider/jingle", vec![OscType::Int(1), OscType::String("on".into())]).unwrap(), to).unwrap();
    tx.send_to(b"GR START\r\n", to).unwrap();
    let mut buf = [0u8; 1500];
    let (n, from) = rx.recv_from(&mut buf).unwrap();
    let a = incoming(&format!("udp:{from}"), &buf[..n]);
    assert_eq!((a[0].address.as_str(), a[0].args.clone(), a[0].text.clone()), ("/cuerider/jingle", vec![serde_json::json!(1), serde_json::json!("on")], None));
    let (n, from) = rx.recv_from(&mut buf).unwrap();
    let b = incoming(&format!("udp:{from}"), &buf[..n]);
    assert_eq!(b[0].text.as_deref(), Some("GR START"));
    // over TCP a stray text is not taken
    assert!(incoming("tcp:1", b"GR START").is_empty());
  }
}
