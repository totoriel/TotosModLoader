//! Code suggestions and live errors for the editor, from csharp-ls (an open-source
//! C# language server, MIT licensed) speaking LSP over its stdin/stdout. It reads
//! the mod's project, so it knows BepInEx, Unity and the game's own classes.
//!
//! One server runs at a time, for the project open in the workspace.

use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::oneshot;

use crate::dotnet::{self, Sdk};

const TOOL: &str = "csharp-ls";
/// The last csharp-ls release built for .NET 10 (newer ones need .NET 11).
const TOOL_VERSION: &str = "0.28.0";

/// Sent as "code-status" so the workspace can say what suggestions are doing.
#[derive(Clone, Serialize)]
struct Status<'a> {
    project: &'a str,
    /// "installing", "starting", "loading", "ready" or "failed".
    state: &'a str,
    message: String,
}

/// Sent as "code-diagnostics": the errors and warnings in one file, as you type.
#[derive(Clone, Serialize)]
struct Diagnostics {
    project: String,
    file: String,
    problems: Vec<LiveProblem>,
}

#[derive(Clone, Serialize)]
struct LiveProblem {
    line: u32,
    col: u32,
    severity: &'static str,
    code: String,
    message: String,
}

#[derive(Serialize)]
pub struct Suggestion {
    label: String,
    /// LSP CompletionItemKind (2 = method, 7 = class, …).
    kind: u8,
    insert: String,
    /// For fetching details (signature, docs) when the suggestion is highlighted.
    key: Option<String>,
}

#[derive(Default)]
pub struct CodeIntel {
    current: Mutex<Option<Arc<Session>>>,
}

struct Session {
    project: String,
    dir: PathBuf,
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>,
    next_id: AtomicU64,
    /// Open documents: uri → (version, hash of the text the server has).
    documents: Mutex<HashMap<String, (i64, u64)>>,
    /// The latest suggestions' raw items, for resolving details.
    items: Mutex<HashMap<String, Value>>,
}

impl CodeIntel {
    /// Starts suggestions for a project (stopping any other project's server).
    pub async fn start(&self, app: &AppHandle, project: &str, dir: PathBuf) -> Result<(), String> {
        if self.session_for(project).is_some() {
            return Ok(());
        }
        self.stop();
        let status = |state: &str, message: String| {
            let _ = app.emit(
                "code-status",
                Status {
                    project,
                    state,
                    message,
                },
            );
        };
        let result = async {
            let sdk = dotnet::find(app).ok_or("Set up modding first.")?;
            let exe = tool_exe(app)?;
            if !exe.is_file()
                || !tool_dir(app)?
                    .join(".store")
                    .join(TOOL)
                    .join(TOOL_VERSION)
                    .is_dir()
            {
                status(
                    "installing",
                    "Getting code suggestions ready (one-time download)…".to_owned(),
                );
                let (app2, sdk2) = (app.clone(), sdk.clone());
                tauri::async_runtime::spawn_blocking(move || install_tool(&app2, &sdk2))
                    .await
                    .map_err(|e| e.to_string())??;
            }
            status("starting", "Reading your project…".to_owned());
            let session = Session::spawn(app, &sdk, &exe, project, &dir)?;
            session.initialize().await?;
            Ok::<_, String>(session)
        }
        .await;
        match result {
            Ok(session) => {
                *self.current.lock().expect("lock") = Some(session.clone());
                // Suggestions already work (the server queues them), but errors only
                // show once the project has loaded, so say "ready" only then.
                status("loading", "Loading your project…".to_owned());
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    session.wait_until_loaded().await;
                    let intel = app.state::<CodeIntel>();
                    if intel
                        .current
                        .lock()
                        .expect("lock")
                        .as_ref()
                        .is_some_and(|s| Arc::ptr_eq(s, &session))
                    {
                        let _ = app.emit(
                            "code-status",
                            Status {
                                project: &session.project,
                                state: "ready",
                                message: "Code suggestions are on.".to_owned(),
                            },
                        );
                    }
                });
                Ok(())
            }
            Err(e) => {
                status("failed", e.clone());
                Err(e)
            }
        }
    }

    /// Stops the running server, if any.
    pub fn stop(&self) {
        if let Some(session) = self.current.lock().expect("lock").take() {
            session.shut_down();
        }
    }

    fn session_for(&self, project: &str) -> Option<Arc<Session>> {
        let mut current = self.current.lock().expect("lock");
        match current.as_ref() {
            Some(s) if s.project == project && s.is_alive() => Some(s.clone()),
            Some(s) if !s.is_alive() => {
                *current = None;
                None
            }
            _ => None,
        }
    }

    /// Suggestions at a position (0-based line and UTF-16 column). Empty if the
    /// server isn't running, so the editor falls back to simpler suggestions.
    pub async fn complete(
        &self,
        project: &str,
        file: &str,
        text: &str,
        line: u32,
        character: u32,
        invoked: bool,
    ) -> Result<Option<Vec<Suggestion>>, String> {
        let Some(session) = self.session_for(project) else {
            return Ok(None);
        };
        let uri = session.sync(file, text)?;
        let context = if invoked {
            json!({ "triggerKind": 1 })
        } else {
            json!({ "triggerKind": 2, "triggerCharacter": "." })
        };
        let result = session
            .request(
                "textDocument/completion",
                json!({ "textDocument": { "uri": uri }, "position": { "line": line, "character": character }, "context": context }),
                Duration::from_secs(20),
            )
            .await?;
        let raw = match result {
            Value::Array(items) => items,
            Value::Object(mut list) => match list.remove("items") {
                Some(Value::Array(items)) => items,
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        let mut stored = session.items.lock().expect("lock");
        stored.clear();
        let suggestions = raw
            .into_iter()
            .enumerate()
            .filter_map(|(i, item)| {
                let label = item.get("label")?.as_str()?.to_owned();
                let insert = item
                    .get("textEdit")
                    .and_then(|e| e.get("newText"))
                    .or_else(|| item.get("insertText"))
                    .and_then(Value::as_str)
                    .unwrap_or(&label)
                    .to_owned();
                let kind = item.get("kind").and_then(Value::as_u64).unwrap_or(1) as u8;
                let key = item.get("data").is_some().then(|| i.to_string());
                if let Some(key) = &key {
                    stored.insert(key.clone(), item);
                }
                Some(Suggestion {
                    label,
                    kind,
                    insert,
                    key,
                })
            })
            .collect();
        Ok(Some(suggestions))
    }

    /// A suggestion's signature and documentation, as plain text.
    pub async fn details(&self, project: &str, key: &str) -> Result<Option<String>, String> {
        let Some(session) = self.session_for(project) else {
            return Ok(None);
        };
        let Some(item) = session.items.lock().expect("lock").get(key).cloned() else {
            return Ok(None);
        };
        let resolved = session
            .request("completionItem/resolve", item, Duration::from_secs(10))
            .await?;
        let detail = resolved
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let docs = match resolved.get("documentation") {
            Some(Value::String(text)) => text.as_str(),
            Some(Value::Object(doc)) => {
                doc.get("value").and_then(Value::as_str).unwrap_or_default()
            }
            _ => "",
        };
        let text = [detail.trim(), docs.trim()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        Ok((!text.is_empty()).then_some(text))
    }

    /// Tells the server a file's current text, so it reports errors as you type.
    pub fn update(&self, project: &str, file: &str, text: &str) -> Result<(), String> {
        if let Some(session) = self.session_for(project) {
            session.sync(file, text)?;
        }
        Ok(())
    }
}

fn tool_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map(|dir| dir.join("tools"))
        .map_err(|e| e.to_string())
}

fn tool_exe(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(tool_dir(app)?.join(format!("{TOOL}{}", std::env::consts::EXE_SUFFIX)))
}

/// Installs csharp-ls as a .NET tool in the launcher's own folder.
fn install_tool(app: &AppHandle, sdk: &Sdk) -> Result<(), String> {
    let dir = tool_dir(app)?;
    let verb = if tool_exe(app)?.is_file() {
        "update"
    } else {
        "install"
    };
    let output = dotnet::command(app, sdk)
        .args(["tool", verb, TOOL, "--version", TOOL_VERSION, "--tool-path"])
        .arg(&dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't install code suggestions: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let text = String::from_utf8_lossy(&output.stdout);
        Err(format!(
            "Couldn't install code suggestions: {}",
            text.lines().last().unwrap_or("unknown error")
        ))
    }
}

impl Session {
    fn spawn(
        app: &AppHandle,
        sdk: &Sdk,
        exe: &Path,
        project: &str,
        dir: &Path,
    ) -> Result<Arc<Self>, String> {
        let mut command = dotnet::tool_command(app, sdk, exe);
        command
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // The server logs a lot to stderr; nobody reads it, so don't let it fill a pipe.
            .stderr(Stdio::null());
        let mut child = command
            .spawn()
            .map_err(|e| format!("Couldn't start code suggestions: {e}"))?;
        let stdin = child.stdin.take().ok_or("No stdin.")?;
        let stdout = child.stdout.take().ok_or("No stdout.")?;
        let session = Arc::new(Self {
            project: project.to_owned(),
            dir: dir.to_owned(),
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            documents: Mutex::new(HashMap::new()),
            items: Mutex::new(HashMap::new()),
        });
        let reader = session.clone();
        let app = app.clone();
        std::thread::spawn(move || reader.read_loop(BufReader::new(stdout), &app));
        Ok(session)
    }

    async fn initialize(&self) -> Result<(), String> {
        let root = path_to_uri(&self.dir);
        self.request(
            "initialize",
            json!({
                "processId": std::process::id(),
                "rootUri": root,
                "workspaceFolders": [{ "uri": root, "name": self.project }],
                "capabilities": {
                    "textDocument": {
                        "completion": { "completionItem": { "snippetSupport": false, "documentationFormat": ["plaintext"] } },
                        "publishDiagnostics": {},
                        "synchronization": { "didSave": false }
                    },
                    "workspace": { "configuration": true, "workspaceFolders": true }
                }
            }),
            Duration::from_secs(60),
        )
        .await?;
        self.notify("initialized", json!({}))
    }

    /// Waits until the server has read the project. A symbol search waits for that
    /// and then finds the project's classes; asking again covers a server that
    /// answers early with nothing.
    async fn wait_until_loaded(&self) {
        for _ in 0..20 {
            if !self.is_alive() {
                return;
            }
            let found = self
                .request(
                    "workspace/symbol",
                    json!({ "query": "" }),
                    Duration::from_secs(180),
                )
                .await
                .map(|r| r.as_array().is_some_and(|symbols| !symbols.is_empty()));
            if found.unwrap_or(false) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    fn is_alive(&self) -> bool {
        self.child
            .lock()
            .expect("lock")
            .try_wait()
            .is_ok_and(|status| status.is_none())
    }

    /// Makes sure the server has `text` for `file`; returns the file's URI.
    fn sync(&self, file: &str, text: &str) -> Result<String, String> {
        let path = crate::projects::inside(&self.dir, file)?;
        let uri = path_to_uri(&path);
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        let hash = hasher.finish();
        let mut documents = self.documents.lock().expect("lock");
        match documents.get_mut(&uri) {
            None => {
                documents.insert(uri.clone(), (1, hash));
                self.notify(
                    "textDocument/didOpen",
                    json!({ "textDocument": { "uri": uri, "languageId": "csharp", "version": 1, "text": text } }),
                )?;
            }
            Some((version, known)) if *known != hash => {
                *version += 1;
                *known = hash;
                self.notify(
                    "textDocument/didChange",
                    json!({ "textDocument": { "uri": uri, "version": *version }, "contentChanges": [{ "text": text }] }),
                )?;
            }
            Some(_) => {}
        }
        Ok(uri)
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().expect("lock").insert(id, tx);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("Code suggestions stopped.".to_owned()),
            Err(_) => {
                self.pending.lock().expect("lock").remove(&id);
                Err("Code suggestions took too long.".to_owned())
            }
        }
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    fn send(&self, message: &Value) -> Result<(), String> {
        let body = serde_json::to_vec(message).map_err(|e| e.to_string())?;
        let mut stdin = self.stdin.lock().expect("lock");
        write!(stdin, "Content-Length: {}\r\n\r\n", body.len())
            .and_then(|()| stdin.write_all(&body))
            .and_then(|()| stdin.flush())
            .map_err(|_| "Code suggestions stopped.".to_owned())
    }

    fn read_loop(&self, mut reader: impl BufRead, app: &AppHandle) {
        while let Some(message) = read_message(&mut reader) {
            let id = message.get("id").and_then(Value::as_u64);
            let method = message.get("method").and_then(Value::as_str);
            match (id, method) {
                // A reply to one of our requests.
                (Some(id), None) => {
                    if let Some(tx) = self.pending.lock().expect("lock").remove(&id) {
                        let result = match message.get("error") {
                            Some(error) => Err(error
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("Code suggestions failed.")
                                .to_owned()),
                            None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                        };
                        let _ = tx.send(result);
                    }
                }
                // A request from the server: answer what's needed, null for the rest.
                (Some(_), Some(method)) => {
                    let result = if method == "workspace/configuration" {
                        let count = message
                            .pointer("/params/items")
                            .and_then(Value::as_array)
                            .map_or(0, Vec::len);
                        Value::Array(vec![Value::Null; count])
                    } else {
                        Value::Null
                    };
                    let reply = json!({ "jsonrpc": "2.0", "id": message["id"], "result": result });
                    let _ = self.send(&reply);
                }
                (None, Some("textDocument/publishDiagnostics")) => {
                    self.publish(&message["params"], app)
                }
                _ => {}
            }
        }
        // The server exited: fail anything still waiting.
        for (_, tx) in self.pending.lock().expect("lock").drain() {
            let _ = tx.send(Err("Code suggestions stopped.".to_owned()));
        }
    }

    fn publish(&self, params: &Value, app: &AppHandle) {
        let Some(path) = params
            .get("uri")
            .and_then(Value::as_str)
            .and_then(uri_to_path)
        else {
            return;
        };
        let dir = self.dir.to_string_lossy().to_lowercase();
        let full = path.to_string_lossy().into_owned();
        let Some(file) = full.to_lowercase().strip_prefix(&dir).map(|_| {
            full[dir.len()..]
                .trim_start_matches(['\\', '/'])
                .replace('\\', "/")
        }) else {
            return;
        };
        let problems = params
            .get("diagnostics")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|d| {
                // Only errors and warnings; hints like "unnecessary using" would be noise.
                let severity = match d.get("severity").and_then(Value::as_u64) {
                    Some(1) => "error",
                    Some(2) => "warning",
                    _ => return None,
                };
                let start = d.pointer("/range/start")?;
                Some(LiveProblem {
                    line: start.get("line")?.as_u64()? as u32 + 1,
                    col: start.get("character")?.as_u64()? as u32 + 1,
                    severity,
                    code: match d.get("code") {
                        Some(Value::String(code)) => code.clone(),
                        Some(Value::Number(code)) => code.to_string(),
                        _ => String::new(),
                    },
                    message: d.get("message")?.as_str()?.to_owned(),
                })
            })
            .collect();
        let _ = app.emit(
            "code-diagnostics",
            Diagnostics {
                project: self.project.clone(),
                file,
                problems,
            },
        );
    }

    /// Asks the server to exit, and makes sure it does.
    fn shut_down(&self) {
        let _ =
            self.send(&json!({ "jsonrpc": "2.0", "id": 0, "method": "shutdown", "params": null }));
        let _ = self.notify("exit", Value::Null);
        let mut child = self.child.lock().expect("lock");
        for _ in 0..20 {
            if child.try_wait().is_ok_and(|s| s.is_some()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
    }
}

/// One LSP message: "Content-Length: N" headers, a blank line, then N bytes of JSON.
fn read_message(reader: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; length?];
    reader.read_exact(&mut body).ok()?;
    Some(serde_json::from_slice(&body).unwrap_or(Value::Null))
}

fn path_to_uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut uri = String::from("file:///");
    for byte in text.trim_start_matches('/').bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                uri.push(byte as char)
            }
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file:///")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%' && i + 2 < bytes.len())
            .then(|| std::str::from_utf8(&bytes[i + 1..i + 3]).ok())
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    Some(PathBuf::from(
        String::from_utf8(out).ok()?.replace('/', "\\"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_paths_and_uris() {
        let path = Path::new(r"C:\Users\me\OneDrive\Documents\Silksong Mods\My Mod\Plugin.cs");
        let uri = path_to_uri(path);
        assert_eq!(
            uri,
            "file:///C:/Users/me/OneDrive/Documents/Silksong%20Mods/My%20Mod/Plugin.cs"
        );
        assert_eq!(uri_to_path(&uri).unwrap(), path);
        assert_eq!(
            uri_to_path("file:///c%3A/a%20b/x.cs").unwrap(),
            Path::new(r"c:\a b\x.cs")
        );
    }

    #[test]
    fn reads_lsp_messages() {
        let body = r#"{"jsonrpc":"2.0","id":1,"result":null}"#;
        let raw = format!(
            "Content-Length: {}\r\n\r\n{body}Content-Length: 2\r\n\r\n{{}}",
            body.len()
        );
        let mut reader = BufReader::new(raw.as_bytes());
        assert_eq!(read_message(&mut reader).unwrap()["id"], 1);
        assert_eq!(read_message(&mut reader).unwrap(), json!({}));
        assert!(read_message(&mut reader).is_none());
    }
}
