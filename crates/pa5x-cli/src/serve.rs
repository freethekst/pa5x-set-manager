//! Browser-preview bridge: the same `open` / `close` / `query` calls the desktop shell offers,
//! over HTTP on 127.0.0.1, answering only the local Vite dev server's origin.

use pa5x_engine::{open_set, session, OpenOptions, Workspace};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};

const ORIGIN: &str = "http://localhost:1420";

struct Sets {
    next: u32,
    open: HashMap<u32, Workspace>,
}

fn call(sets: &mut Sets, path: &str, body: &Value) -> Result<Value, String> {
    match path {
        "/open" => {
            let set = body["path"].as_str().ok_or("open needs a path")?;
            let (index, timings) = open_set(Path::new(set), &OpenOptions::default()).map_err(|e| e.to_string())?;
            let mut workspace = Workspace::new(index);
            sets.next += 1;
            let out = json!({ "handle": sets.next, "summary": session::call(&mut workspace, "summary", &Value::Null)?, "timings": timings });
            sets.open.insert(sets.next, workspace);
            Ok(out)
        }
        "/new" => {
            let path = pa5x_engine::new_scratch_set(body["name"].as_str().unwrap_or("New Set")).map_err(|e| e.to_string())?;
            let (index, timings) = open_set(&path, &OpenOptions { use_cache: false, cache_dir: None }).map_err(|e| e.to_string())?;
            let mut workspace = Workspace::new(index);
            sets.next += 1;
            let out = json!({ "handle": sets.next, "summary": session::call(&mut workspace, "summary", &Value::Null)?, "timings": timings });
            sets.open.insert(sets.next, workspace);
            Ok(out)
        }
        "/open_work" => {
            let mut work = session::open_work(Path::new(body["path"].as_str().ok_or("open_work needs a path")?))?;
            sets.next += 1;
            let out = json!({ "handle": sets.next, "summary": session::call(&mut work.workspace, "summary", &Value::Null)?, "timings": work.timings, "new": work.new, "donors": work.donors, "notes": work.notes, "partial": work.partial });
            sets.open.insert(sets.next, work.workspace);
            Ok(out)
        }
        "/close" => {
            sets.open.remove(&(body["handle"].as_u64().unwrap_or(0) as u32));
            Ok(Value::Null)
        }
        "/query" => {
            let handle = body["handle"].as_u64().unwrap_or(0) as u32;
            let mut args = body["args"].clone();
            // an import reads the other open set as it is on disk
            let donor = match session::donor_handle(&args) {
                Some(from) => Some(Arc::clone(&sets.open.get(&(from as u32)).ok_or("the set to import from is no longer open")?.source)),
                None => None,
            };
            let workspace = sets.open.get_mut(&handle).ok_or("that set is no longer open")?;
            if let Some(donor) = donor {
                session::attach_donor(workspace, donor, &mut args)?;
            }
            session::call(workspace, body["name"].as_str().unwrap_or(""), &args)
        }
        _ => Err(format!("unknown call {path}")),
    }
}

fn handle(stream: TcpStream, sets: &Mutex<Sets>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    let mut parts = request.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or("").to_string());
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                length = v.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = vec![0u8; length.min(1 << 20)];
    reader.read_exact(&mut body)?;
    let (status, payload) = if method == "OPTIONS" {
        ("204 No Content", String::new())
    } else {
        let args = serde_json::from_slice(&body).unwrap_or(Value::Null);
        match call(&mut sets.lock().unwrap_or_else(|e| e.into_inner()), &path, &args) {
            Ok(v) => ("200 OK", v.to_string()),
            Err(e) => ("400 Bad Request", json!({ "error": e }).to_string()),
        }
    };
    let mut out = stream;
    write!(
        out,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: {ORIGIN}\r\n\
         Access-Control-Allow-Headers: content-type\r\nAccess-Control-Allow-Methods: POST, OPTIONS\r\nConnection: close\r\n\r\n",
        payload.len()
    )?;
    out.write_all(payload.as_bytes())
}

pub fn run(port: u16) -> anyhow::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    println!("preview bridge on http://127.0.0.1:{port} (for {ORIGIN}); Ctrl+C to stop");
    let sets = Arc::new(Mutex::new(Sets { next: 0, open: HashMap::new() }));
    // one thread per connection: browsers open spare connections that send nothing for a while
    for stream in listener.incoming().flatten() {
        let sets = Arc::clone(&sets);
        std::thread::spawn(move || {
            let _ = handle(stream, &sets);
        });
    }
    Ok(())
}
