//! The launcher's side of the live editor. The game side is a BepInEx plugin
//! (`bridge/`, shipped as `resources/TotosModLoader.LiveEditor.dll`) that the launcher
//! puts into a profile when it starts the game for editing. The plugin listens on
//! 127.0.0.1 and writes its port and a random password into the profile's BepInEx
//! folder; only someone who can read that folder can connect.
//!
//! Messages both ways: a 4-byte little-endian length, then 1 byte saying what
//! follows: 1 = UTF-8 JSON, 2 = a picture of the game (request id, then the bytes
//! the UI gets as is: header length, JSON header, JPEG). Pictures are streamed: the
//! game sends each frame it draws (id 0, up to [`PICTURE_RATE`] a second) while the
//! launcher keeps asking, and the UI gets the newest one.
//!
//! Two copies of the game, like Godot's Local and Remote scene trees:
//! - Local: the editing copy (editing.rs), the editor's own copy of the game, started
//!   when a mod project opens, from the launcher's editor profile (not the mod's). Its
//!   plugin writes `live-view.json`. It shows any room, and the mod's kept changes are
//!   made in it by the plugin itself ("local-edits"). A change made in it is also made in
//!   the played copy, if one runs (found by its scene and path: object ids differ).
//! - Remote: the played copy, started by Test in game. Changes made in it last for that
//!   run (the live editor keeps them in the mod only if asked).
//!
//! The UI says which copy each request is for ([`GameCopy`]).

use std::{
    collections::HashMap,
    io::{BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};
use tokio::sync::{Notify, oneshot};

const PLUGIN: &[u8] = include_bytes!("../resources/TotosModLoader.LiveEditor.dll");
const PLUGIN_FOLDER: &str = "TotosModLoader-LiveEditor";
const PLUGIN_FILE: &str = "TotosModLoader.LiveEditor.dll";
/// Where the plugin went before the app was renamed.
const OLD_PLUGIN_FOLDER: &str = "ModLauncher-LiveEditor";
const CONNECTION_FILE: &str = "live-editor.json";
/// The editing copy's (see editing.rs).
const VIEW_FILE: &str = "live-view.json";
/// What the live editor asks the copy it shows (Local or Remote).
const SHOWN_COMMANDS: &[&str] = &[
    "scenes",
    "children",
    "find",
    "resolve",
    "inspect",
    "set",
    "enable",
    "activate",
    "pick",
    "move",
    "assets",
    "create",
    "delete",
    "rename",
    "picture",
    "locate",
    "time",
    "script-outline",
];
/// What only the editing copy (Local) does.
const LOCAL_COMMANDS: &[&str] = &[
    "view-camera",
    "view-place",
    "view-player",
    "view-go",
    "view-frame",
    "view-title",
    "rooms",
    "saves",
    "local-edits",
];
/// Changes made in the editing copy that the played copy gets too.
const MIRRORED: &[&str] = &[
    "set", "enable", "activate", "rename", "delete", "create", "move",
];
const JSON_KIND: u8 = 1;
const FRAME_KIND: u8 = 2;
const MAX_MESSAGE: usize = 32 * 1024 * 1024;
/// Pictures a second the live editor shows.
const PICTURE_RATE: u32 = 60;
/// The game stops streaming this long after it was last asked (so a launcher that stops
/// looking doesn't keep it busy)…
const STREAM_LEASE: Duration = Duration::from_millis(1500);
/// …and is asked again this often while the UI wants pictures.
const STREAM_RENEW: Duration = Duration::from_millis(400);
/// The id of a streamed picture (requests start at 1).
const STREAM_ID: u32 = 0;

pub const NOT_RUNNING: &str = "The game isn't running with the live editor.";
/// While the editor's copy (Local) isn't connected.
pub const LOCAL_NOT_OPEN: &str = "The editor's copy of the game isn't open yet.";

/// Which copy of the game a request is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GameCopy {
    /// The editor's own copy (the editing copy).
    Local,
    /// The played copy.
    Remote,
}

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

/// The same for the editing copy.
pub fn clear_view_connection(profile_dir: &Path) {
    let _ = std::fs::remove_file(profile_dir.join("BepInEx").join(VIEW_FILE));
}

/// The editing copy's process id, from its connection file.
pub fn view_pid(profile_dir: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(profile_dir.join("BepInEx").join(VIEW_FILE)).ok()?;
    serde_json::from_str::<Value>(&text)
        .ok()?
        .get("pid")?
        .as_u64()
        .map(|p| p as u32)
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
    /// The editing copy, while it runs.
    view: Mutex<Option<Arc<Connection>>>,
}

struct Connection {
    /// The editing copy's connection (it says so when it closes).
    view: bool,
    profile: String,
    stream: Mutex<TcpStream>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Reply>>>,
    next_id: AtomicU64,
    open: AtomicBool,
    hello: Mutex<Value>,
    pictures: Mutex<Pictures>,
    /// A streamed picture came (or the connection closed).
    arrived: Notify,
}

#[derive(Default)]
struct Pictures {
    /// The newest streamed picture the UI hasn't had yet.
    latest: Option<Vec<u8>>,
    /// What the game was last asked to stream (width, selection), and when.
    asked: Option<(u32, Option<i64>, Instant)>,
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
        let connection = open(app, profile, &connection_file(profile_dir), false).await?;
        let hello = connection.hello.lock().expect("lock").clone();
        *self.current.lock().expect("lock") = Some(connection);
        Ok(hello)
    }

    /// Connects to the editor's copy (Local), started from the editor profile in
    /// `profile_dir`, if it runs. Returns whether it's connected.
    pub async fn connect_view(&self, app: &AppHandle, profile_dir: &Path) -> bool {
        if self.view_connection().is_some() {
            return true;
        }
        let file = profile_dir.join("BepInEx").join(VIEW_FILE);
        if !file.is_file() {
            return false;
        }
        match open(app, "editor", &file, true).await {
            Ok(connection) => {
                if let Some(old) = self.view.lock().expect("lock").replace(connection) {
                    old.close();
                }
                true
            }
            Err(_) => false,
        }
    }

    /// Lets go of the played copy (Remote); the editor's copy stays.
    pub fn disconnect(&self) {
        if let Some(c) = self.current.lock().expect("lock").take() {
            c.close();
        }
    }

    /// Lets go of the editor's copy too (it's closing).
    pub fn disconnect_view(&self) {
        if let Some(c) = self.view.lock().expect("lock").take() {
            c.close();
        }
    }

    /// Asks a copy of the game something. What the live editor shows goes to the copy it
    /// shows (`copy`, Local when not said); a change made in Local is made in the played
    /// copy too. The editing copy's own commands always go to Local, the rest (consoles,
    /// debugger) to the played copy.
    pub async fn request(
        &self,
        copy: Option<GameCopy>,
        cmd: &str,
        args: Value,
    ) -> Result<Value, String> {
        let copy = if LOCAL_COMMANDS.contains(&cmd) {
            GameCopy::Local
        } else if SHOWN_COMMANDS.contains(&cmd) {
            copy.unwrap_or(GameCopy::Local)
        } else {
            GameCopy::Remote
        };
        if copy == GameCopy::Remote {
            let c = self.connection().ok_or(NOT_RUNNING)?;
            return c.request(cmd, args, Duration::from_secs(15)).await;
        }
        let view = self.view_connection().ok_or(LOCAL_NOT_OPEN)?;
        let play = self.connection().filter(|_| MIRRORED.contains(&cmd));
        // Found before the change: a deleted object can't be found after.
        let play_ids = match &play {
            Some(play) => Some(mirror_ids(&view, play, &args).await),
            None => None,
        };
        let answer = view
            .request(cmd, args.clone(), Duration::from_secs(15))
            .await?;
        if let (Some(play), Some(ids)) = (play, play_ids) {
            mirror(&play, cmd, args, &answer, ids).await;
        }
        Ok(answer)
    }

    /// Whether each copy is connected: (Local, Remote).
    pub fn connected(&self) -> (bool, bool) {
        (
            self.view_connection().is_some(),
            self.connection().is_some(),
        )
    }

    /// Takes the editor's copy to the player's room, with its camera where the player's
    /// is. Returns where the player is.
    pub async fn to_player(&self) -> Result<Value, String> {
        let view = self.view_connection().ok_or(LOCAL_NOT_OPEN)?;
        let play = self.connection().ok_or(NOT_RUNNING)?;
        let short = Duration::from_secs(5);
        let played = play.request("view-state", json!({}), short).await?;
        if played.get("gameplay").and_then(Value::as_bool) != Some(true) {
            return Err(
                "Load a save in the game first: the player isn't in a room yet.".to_owned(),
            );
        }
        let mut go = json!({
            "slot": played.get("slot").cloned().unwrap_or(json!(0)),
            "scene": played.get("scene").cloned().unwrap_or(Value::Null),
            "gate": played.get("gate").cloned().unwrap_or(json!("")),
        });
        if let Some([x, y, z]) = played
            .get("camera")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
        {
            go["x"] = x.clone();
            go["y"] = y.clone();
            go["z"] = z.clone();
        }
        view.request("view-go", go, short).await?;
        Ok(played)
    }

    /// Where the played copy is (its room and camera), if it's connected.
    pub async fn remote_state(&self) -> Option<Value> {
        let play = self.connection()?;
        play.request("view-state", json!({}), Duration::from_secs(5))
            .await
            .ok()
    }

    /// Where the editor's copy is (its save, room, camera), if it's connected.
    pub async fn local_state(&self) -> Option<Value> {
        let view = self.view_connection()?;
        view.request("view-state", json!({}), Duration::from_secs(5))
            .await
            .ok()
    }

    fn view_connection(&self) -> Option<Arc<Connection>> {
        let mut current = self.view.lock().expect("lock");
        if current
            .as_ref()
            .is_some_and(|c| !c.open.load(Ordering::Relaxed))
        {
            *current = None;
        }
        current.clone()
    }
}

/// The played copy's ids for the objects a change names (`id`, and `parent` for new ones).
async fn mirror_ids(
    view: &Connection,
    play: &Connection,
    args: &Value,
) -> Vec<(&'static str, i64)> {
    let mut out = Vec::new();
    for key in ["id", "parent"] {
        let Some(id) = args.get(key).filter(|v| !v.is_null()) else {
            continue;
        };
        let short = Duration::from_secs(5);
        let Ok(at) = view.request("locate", json!({ "id": id }), short).await else {
            continue;
        };
        if let Ok(found) = play.request("resolve", at, short).await
            && let Some(found) = found.as_i64()
        {
            out.push((key, found));
        }
    }
    out
}

/// Makes a change the editing copy made in the played copy too, if it has the object
/// (`ids`: the played copy's ids for the objects the change names).
async fn mirror(
    play: &Connection,
    cmd: &str,
    mut args: Value,
    answer: &Value,
    ids: Vec<(&'static str, i64)>,
) {
    for key in ["id", "parent"] {
        if args.get(key).is_some_and(|v| !v.is_null()) {
            match ids.iter().find(|(k, _)| *k == key) {
                Some((_, id)) => args[key] = json!(id),
                // Not in the played copy (another room, or not made there).
                None => return,
            }
        }
    }
    let (cmd, args) = if cmd == "move" {
        // A drag is a series of moves by screen pixels, and the copies' screens differ:
        // the played copy gets the value it ended at.
        let (Some(type_name), Some(member)) = (answer.get("type"), answer.get("member")) else {
            return;
        };
        let value = answer.get("value").cloned().unwrap_or(Value::Null);
        let id = args.get("id").cloned().unwrap_or(Value::Null);
        (
            "set",
            json!({ "id": id, "type": type_name, "index": 0, "member": member, "value": value }),
        )
    } else {
        (cmd, args)
    };
    let _ = play.request(cmd, args, Duration::from_secs(5)).await;
}

/// Connects to a copy of the game by its connection file and says hello.
async fn open(
    app: &AppHandle,
    profile: &str,
    file: &Path,
    view: bool,
) -> Result<Arc<Connection>, String> {
    let text = std::fs::read_to_string(file).map_err(|_| NOT_RUNNING.to_owned())?;
    let info: ConnectionInfo = serde_json::from_str(&text).map_err(|_| NOT_RUNNING.to_owned())?;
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
        view,
        profile: profile.to_owned(),
        stream: Mutex::new(stream),
        pending: Mutex::new(HashMap::new()),
        next_id: AtomicU64::new(1),
        open: AtomicBool::new(true),
        hello: Mutex::new(Value::Null),
        pictures: Mutex::new(Pictures::default()),
        arrived: Notify::new(),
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
    *connection.hello.lock().expect("lock") = hello;
    Ok(connection)
}

impl Live {
    /// The next picture of a copy of the game, at most `width` pixels wide, with
    /// `select`'s box: the newest one it streamed since the last call, waiting for it if
    /// there's none yet.
    pub async fn frame(
        &self,
        copy: GameCopy,
        width: u32,
        select: Option<i64>,
    ) -> Result<Vec<u8>, String> {
        let c = match copy {
            GameCopy::Local => self.view_connection().ok_or(LOCAL_NOT_OPEN)?,
            GameCopy::Remote => self.connection().ok_or(NOT_RUNNING)?,
        };
        if !c.streams() {
            return c.one_frame(width, select).await;
        }
        c.keep_streaming(width, select).await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            // Waiting starts before looking, so a picture arriving in between isn't missed.
            let arrived = c.arrived.notified();
            if let Some(picture) = c.pictures.lock().expect("lock").latest.take() {
                return Ok(picture);
            }
            if !c.open.load(Ordering::Relaxed) {
                return Err(if c.view { LOCAL_NOT_OPEN } else { NOT_RUNNING }.to_owned());
            }
            if tokio::time::timeout_at(deadline, arrived).await.is_err() {
                return Err("The game took too long to send its picture.".to_owned());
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
    /// Whether the game streams pictures (an older live editor sends one per request).
    fn streams(&self) -> bool {
        self.hello
            .lock()
            .expect("lock")
            .get("stream")
            .and_then(Value::as_bool)
            == Some(true)
    }

    /// Asks the game to stream pictures like these, if it wasn't asked lately.
    async fn keep_streaming(&self, width: u32, select: Option<i64>) -> Result<(), String> {
        let first = {
            let mut pictures = self.pictures.lock().expect("lock");
            let first = match pictures.asked {
                Some((w, s, at)) if w == width && s == select && at.elapsed() < STREAM_RENEW => {
                    return Ok(());
                }
                // It stopped: what's left is old.
                Some((_, _, at)) if at.elapsed() >= STREAM_LEASE => {
                    pictures.latest = None;
                    false
                }
                Some(_) => false,
                None => true,
            };
            pictures.asked = Some((width, select, Instant::now()));
            first
        };
        let mut args = json!({
            "width": width,
            "fps": PICTURE_RATE,
            "seconds": STREAM_LEASE.as_secs_f64(),
        });
        if let Some(select) = select {
            args["select"] = json!(select);
        }
        if first {
            // Waited for the first time, so a problem shows.
            let started = self
                .request("stream", args, Duration::from_secs(5))
                .await
                .map(drop);
            if started.is_err() {
                self.pictures.lock().expect("lock").asked = None;
            }
            started
        } else {
            // Then not: the answer only says yes, and pictures keep coming meanwhile.
            self.send(&json!({ "id": STREAM_ID, "cmd": "stream", "args": args }))
        }
    }

    /// One picture, asked for and waited for (an older live editor's way).
    async fn one_frame(&self, width: u32, select: Option<i64>) -> Result<Vec<u8>, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().expect("lock").insert(id, tx);
        let mut args = json!({ "width": width });
        if let Some(select) = select {
            args["select"] = json!(select);
        }
        self.send(&json!({ "id": id, "cmd": "frame", "args": args }))?;
        match tokio::time::timeout(Duration::from_secs(5), rx).await {
            Ok(Ok(Reply::Frame(bytes))) => Ok(bytes),
            Ok(Ok(Reply::Json(Err(e)))) => Err(e),
            Ok(Ok(Reply::Json(Ok(_)))) => Err("The game sent no picture.".to_owned()),
            Ok(Err(_)) => Err(NOT_RUNNING.to_owned()),
            Err(_) => {
                self.pending.lock().expect("lock").remove(&id);
                Err("The game took too long to send its picture.".to_owned())
            }
        }
    }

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
                    body.drain(..5);
                    if id == STREAM_ID {
                        // Only the newest counts: one the UI didn't take yet is replaced.
                        self.pictures.lock().expect("lock").latest = Some(body);
                        self.arrived.notify_waiters();
                    } else {
                        self.answer(u64::from(id), Reply::Frame(body));
                    }
                }
                _ => {}
            }
        }
        self.close();
        self.arrived.notify_waiters();
        for (_, tx) in self.pending.lock().expect("lock").drain() {
            let _ = tx.send(Reply::Json(Err(NOT_RUNNING.to_owned())));
        }
        let _ = app.emit(
            "live-event",
            if self.view { "view-closed" } else { "closed" },
        );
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
