//! The launcher's side of the live editor. The game side is a BepInEx plugin
//! (`bridge/`, shipped as `resources/TotosModLoader.LiveEditor.dll`) that the launcher
//! puts into a profile when it starts the game for editing. The plugin listens on
//! 127.0.0.1 and writes its port and a random password into the profile's BepInEx
//! folder; only someone who can read that folder can connect.
//!
//! Messages both ways: a 4-byte little-endian length, then 1 byte saying what
//! follows: 1 = UTF-8 JSON, 2 = a picture of the game (request id, then the bytes
//! the UI gets as is: header length, JSON header, JPEG).

use std::{
    collections::HashMap,
    io::{BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;

const PLUGIN: &[u8] = include_bytes!("../resources/TotosModLoader.LiveEditor.dll");
const PLUGIN_FOLDER: &str = "TotosModLoader-LiveEditor";
const PLUGIN_FILE: &str = "TotosModLoader.LiveEditor.dll";
/// Where the plugin went before the app was renamed.
const OLD_PLUGIN_FOLDER: &str = "ModLauncher-LiveEditor";
const CONNECTION_FILE: &str = "live-editor.json";
const JSON_KIND: u8 = 1;
const FRAME_KIND: u8 = 2;
const MAX_MESSAGE: usize = 32 * 1024 * 1024;

pub const NOT_RUNNING: &str = "The game isn't running with the live editor.";

/// Puts the live editor's plugin into a profile (or updates it).
pub fn add_plugin(profile_dir: &Path) -> Result<(), String> {
    remove_old_plugin(profile_dir);
    let dir = plugin_dir(profile_dir);
    let file = dir.join(PLUGIN_FILE);
    if std::fs::read(&file).is_ok_and(|bytes| bytes == PLUGIN) {
        return Ok(());
    }
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&file, PLUGIN))
        .map_err(|e| format!("Couldn't add the live editor to the profile: {e}"))
}

/// Takes the plugin out again: normal play shouldn't carry a developer tool.
pub fn remove_plugin(profile_dir: &Path) {
    let _ = std::fs::remove_dir_all(plugin_dir(profile_dir));
    remove_old_plugin(profile_dir);
}

/// A copy under the old name would load as a second live editor.
fn remove_old_plugin(profile_dir: &Path) {
    let old = profile_dir
        .join("BepInEx")
        .join("plugins")
        .join(OLD_PLUGIN_FOLDER);
    let _ = std::fs::remove_dir_all(old);
}

/// Forgets the last game's connection details before a new start.
pub fn clear_connection(profile_dir: &Path) {
    let _ = std::fs::remove_file(connection_file(profile_dir));
}

fn plugin_dir(profile_dir: &Path) -> PathBuf {
    profile_dir
        .join("BepInEx")
        .join("plugins")
        .join(PLUGIN_FOLDER)
}

fn connection_file(profile_dir: &Path) -> PathBuf {
    profile_dir.join("BepInEx").join(CONNECTION_FILE)
}

#[derive(Deserialize)]
struct ConnectionInfo {
    port: u16,
    token: String,
}

enum Reply {
    Json(Result<Value, String>),
    Frame(Vec<u8>),
}

#[derive(Default)]
pub struct Live {
    current: Mutex<Option<Arc<Connection>>>,
}

struct Connection {
    profile: String,
    stream: Mutex<TcpStream>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Reply>>>,
    next_id: AtomicU64,
    open: AtomicBool,
    hello: Mutex<Value>,
}

impl Live {
    /// Connects to the game started with `profile`, if it runs the live editor.
    /// Returns what the game says about itself (Unity version, screen size…).
    pub async fn connect(
        &self,
        app: &AppHandle,
        profile: &str,
        profile_dir: &Path,
    ) -> Result<Value, String> {
        if let Some(c) = self.connection()
            && c.profile == profile
        {
            return Ok(c.hello.lock().expect("lock").clone());
        }
        self.disconnect();
        let text = std::fs::read_to_string(connection_file(profile_dir))
            .map_err(|_| NOT_RUNNING.to_owned())?;
        let info: ConnectionInfo =
            serde_json::from_str(&text).map_err(|_| NOT_RUNNING.to_owned())?;
        let address = SocketAddr::from(([127, 0, 0, 1], info.port));
        let stream = tauri::async_runtime::spawn_blocking(move || {
            TcpStream::connect_timeout(&address, Duration::from_millis(800))
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|_| NOT_RUNNING.to_owned())?;
        let _ = stream.set_nodelay(true);
        let reader = stream.try_clone().map_err(|e| e.to_string())?;
        let connection = Arc::new(Connection {
            profile: profile.to_owned(),
            stream: Mutex::new(stream),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            open: AtomicBool::new(true),
            hello: Mutex::new(Value::Null),
        });
        {
            let connection = connection.clone();
            let app = app.clone();
            std::thread::spawn(move || connection.read_loop(BufReader::new(reader), &app));
        }
        let hello = connection
            .request(
                "hello",
                json!({ "token": info.token }),
                Duration::from_secs(5),
            )
            .await?;
        *connection.hello.lock().expect("lock") = hello.clone();
        *self.current.lock().expect("lock") = Some(connection);
        Ok(hello)
    }

    pub fn disconnect(&self) {
        if let Some(c) = self.current.lock().expect("lock").take() {
            c.close();
        }
    }

    pub async fn request(&self, cmd: &str, args: Value) -> Result<Value, String> {
        let c = self.connection().ok_or(NOT_RUNNING)?;
        c.request(cmd, args, Duration::from_secs(15)).await
    }

    /// A picture of the game, at most `width` pixels wide, with `select`'s box.
    pub async fn frame(&self, width: u32, select: Option<i64>) -> Result<Vec<u8>, String> {
        let c = self.connection().ok_or(NOT_RUNNING)?;
        let id = c.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        c.pending.lock().expect("lock").insert(id, tx);
        let mut args = json!({ "width": width });
        if let Some(select) = select {
            args["select"] = json!(select);
        }
        c.send(&json!({ "id": id, "cmd": "frame", "args": args }))?;
        match tokio::time::timeout(Duration::from_secs(5), rx).await {
            Ok(Ok(Reply::Frame(bytes))) => Ok(bytes),
            Ok(Ok(Reply::Json(Err(e)))) => Err(e),
            Ok(Ok(Reply::Json(Ok(_)))) => Err("The game sent no picture.".to_owned()),
            Ok(Err(_)) => Err(NOT_RUNNING.to_owned()),
            Err(_) => {
                c.pending.lock().expect("lock").remove(&id);
                Err("The game took too long to send its picture.".to_owned())
            }
        }
    }

    fn connection(&self) -> Option<Arc<Connection>> {
        let mut current = self.current.lock().expect("lock");
        if current
            .as_ref()
            .is_some_and(|c| !c.open.load(Ordering::Relaxed))
        {
            *current = None;
        }
        current.clone()
    }
}

impl Connection {
    async fn request(&self, cmd: &str, args: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().expect("lock").insert(id, tx);
        self.send(&json!({ "id": id, "cmd": cmd, "args": args }))?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Reply::Json(result))) => result,
            Ok(Ok(Reply::Frame(_))) => Err("Unexpected answer from the game.".to_owned()),
            Ok(Err(_)) => Err(NOT_RUNNING.to_owned()),
            Err(_) => {
                self.pending.lock().expect("lock").remove(&id);
                Err("The game took too long to answer.".to_owned())
            }
        }
    }

    fn send(&self, message: &Value) -> Result<(), String> {
        let body = serde_json::to_vec(message).map_err(|e| e.to_string())?;
        let mut packet = Vec::with_capacity(body.len() + 5);
        packet.extend_from_slice(&(body.len() as u32 + 1).to_le_bytes());
        packet.push(JSON_KIND);
        packet.extend_from_slice(&body);
        let written = self.stream.lock().expect("lock").write_all(&packet);
        written.map_err(|_| {
            // After the lock is released: closing takes it too.
            self.close();
            NOT_RUNNING.to_owned()
        })
    }

    fn close(&self) {
        if self.open.swap(false, Ordering::Relaxed) {
            let _ = self
                .stream
                .lock()
                .expect("lock")
                .shutdown(std::net::Shutdown::Both);
        }
    }

    fn read_loop(&self, mut reader: impl Read, app: &AppHandle) {
        let mut length = [0u8; 4];
        while self.open.load(Ordering::Relaxed) {
            if reader.read_exact(&mut length).is_err() {
                break;
            }
            let size = u32::from_le_bytes(length) as usize;
            if size == 0 || size > MAX_MESSAGE {
                break;
            }
            let mut body = vec![0u8; size];
            if reader.read_exact(&mut body).is_err() {
                break;
            }
            match body[0] {
                JSON_KIND => {
                    let Ok(message) = serde_json::from_slice::<Value>(&body[1..]) else {
                        continue;
                    };
                    if let Some(id) = message.get("id").and_then(Value::as_u64) {
                        let reply = match message.get("error").and_then(Value::as_str) {
                            Some(error) => Err(error.to_owned()),
                            None => Ok(message.get("ok").cloned().unwrap_or(Value::Null)),
                        };
                        self.answer(id, Reply::Json(reply));
                    } else if let Some(event) = message.get("event").and_then(Value::as_str) {
                        let _ = app.emit("live-event", event);
                    }
                }
                FRAME_KIND if body.len() >= 5 => {
                    let id = u32::from_le_bytes([body[1], body[2], body[3], body[4]]);
                    self.answer(u64::from(id), Reply::Frame(body[5..].to_vec()));
                }
                _ => {}
            }
        }
        self.close();
        for (_, tx) in self.pending.lock().expect("lock").drain() {
            let _ = tx.send(Reply::Json(Err(NOT_RUNNING.to_owned())));
        }
        let _ = app.emit("live-event", "closed");
    }

    fn answer(&self, id: u64, reply: Reply) {
        if let Some(tx) = self.pending.lock().expect("lock").remove(&id) {
            let _ = tx.send(reply);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_and_removes_the_plugin() {
        let dir = std::env::temp_dir().join(format!("live-plugin-test-{}", std::process::id()));
        let old = dir.join("BepInEx/plugins/ModLauncher-LiveEditor/ModLauncher.LiveEditor.dll");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, b"old").unwrap();
        add_plugin(&dir).unwrap();
        assert!(!old.exists(), "the copy under the old name goes");
        let file =
            dir.join("BepInEx/plugins/TotosModLoader-LiveEditor/TotosModLoader.LiveEditor.dll");
        assert_eq!(std::fs::read(&file).unwrap(), PLUGIN);
        // Adding again leaves the same file.
        add_plugin(&dir).unwrap();
        remove_plugin(&dir);
        assert!(!file.exists());
        assert!(dir.join("BepInEx/plugins").is_dir());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
