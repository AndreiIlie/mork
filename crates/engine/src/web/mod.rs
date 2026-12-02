//! Local HTTP and WebSocket bridge (fac-671): serves static UI assets and relays `/ws` to `mork.sock`.

pub mod assets;
mod composer;
pub mod frames;
pub mod http;
pub mod images;
pub mod key;
pub mod relay;

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::paths::Home;

/// Starts the localhost bridge on `127.0.0.1:port` in its own accept thread; logs and returns `None` on failure.
pub fn start(home: &Home, port: u16, assets: Option<PathBuf>) -> Option<SocketAddr> {
    let secret = match key::load_or_create(&home.web_key()) {
        Ok(k) => Arc::<str>::from(k),
        Err(e) => {
            report_error(home, &format!("web bridge key failed: {e}"));
            return None;
        }
    };
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            report_error(home, &format!("web bridge bind 127.0.0.1:{port} failed: {e}"));
            return None;
        }
    };
    let addr = match listener.local_addr() {
        Ok(a) => a,
        Err(e) => {
            report_error(home, &format!("web bridge address failed: {e}"));
            return None;
        }
    };
    crate::runtime::upkeep::log(home, &format!("web bridge listening on http://{addr}"));
    let assets = Arc::new(assets);
    let home = home.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let (secret, assets, home) = (Arc::clone(&secret), Arc::clone(&assets), home.clone());
            std::thread::spawn(move || handle(stream, &secret, assets.as_deref(), &home));
        }
    });
    Some(addr)
}

fn report_error(home: &Home, msg: &str) {
    eprintln!("mork: {msg}");
    crate::runtime::upkeep::log(home, msg);
}

/// The pages the bridge serves: `[mork] web_assets` whenever it is set, else the `web/dist` beside the running
/// binary (its build's, or a release's) when its `index.html` reads, else none.
pub fn resolve_assets(bin: &Path, configured: Option<&str>) -> Option<PathBuf> {
    if let Some(path) = configured {
        return Some(PathBuf::from(path));
    }
    let bundled = bin.parent()?.join("web").join("dist");
    assets::open_asset(&bundled, "/").is_some().then_some(bundled)
}

pub(crate) fn dashboard(assets: Option<&Path>, configured: bool) -> Result<(), &'static str> {
    let root = assets.ok_or("[mork] web_assets is unset and this build has no web/dist")?;
    let why = if configured {
        "web_assets has no readable dashboard index.html"
    } else {
        "this build's web/dist has no readable dashboard index.html"
    };
    assets::open_asset(root, "/").ok_or(why)?;
    Ok(())
}

/// Pure dispatch decision for one parsed HTTP request head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Ws(http::WsCheck),
    Upload,
    Image { head_only: bool },
    Static { head_only: bool },
    Status(u16, &'static str),
}

/// Routes `/ws` exclusively to the WebSocket handler, `/images/` to a message's image, which takes the key
/// (fac-696), and every other path to static pages.
pub fn route(head: &http::Head, secret: &str) -> Route {
    if head.path == "/ws" {
        return Route::Ws(http::check_ws_upgrade(head, secret));
    }
    if head.path.starts_with("/images/") {
        return match head.method.as_str() {
            _ if !http::bearer_matches(head, secret) => Route::Status(401, "Unauthorized"),
            _ if !http::origin_allowed(head.header("origin")) => Route::Status(403, "Forbidden"),
            "POST" if head.path == images::PASTE => Route::Upload,
            "GET" => Route::Image { head_only: false },
            "HEAD" => Route::Image { head_only: true },
            _ => Route::Status(405, "Method Not Allowed"),
        };
    }
    match head.method.as_str() {
        "GET" => Route::Static { head_only: false },
        "HEAD" => Route::Static { head_only: true },
        _ => Route::Status(405, "Method Not Allowed"),
    }
}

fn handle(mut stream: TcpStream, secret: &str, assets: Option<&Path>, home: &Home) {
    let Ok(Some((head, leftover))) = http::read_head(&mut stream) else { return };
    match route(&head, secret) {
        Route::Ws(http::WsCheck::Status(code, reason)) | Route::Status(code, reason) => {
            let _ = http::write_status(&mut stream, code, reason);
        }
        Route::Ws(http::WsCheck::Ok { ws_key }) => {
            let accept = frames::accept_key(&ws_key);
            if http::write_101(&mut stream, &accept).is_ok() {
                relay::serve(stream, leftover, home.mork_sock());
            }
        }
        Route::Upload => {
            let _ = images::upload(&mut stream, &head, leftover, home);
        }
        Route::Image { head_only } => match images::open_image(home, &head.path) {
            Some((file, content_type)) => {
                let _ = http::write_file(&mut stream, content_type, file, head_only);
            }
            None => {
                let _ = http::write_status(&mut stream, 404, "Not Found");
            }
        },
        Route::Static { head_only } => handle_static(&mut stream, &head.path, assets, head_only),
    }
}

fn handle_static(stream: &mut TcpStream, url_path: &str, assets: Option<&Path>, head_only: bool) {
    let Some(root) = assets else {
        let _ = http::write_status(stream, 404, "Not Found");
        return;
    };
    match assets::open_asset(root, url_path) {
        Some((file, content_type)) => {
            let _ = http::write_file(stream, content_type, file, head_only);
        }
        None => {
            let _ = http::write_status(stream, 404, "Not Found");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn head(raw: &str) -> http::Head {
        http::parse_head(raw.as_bytes()).unwrap()
    }

    #[test]
    fn an_image_takes_the_key() {
        let bare = head("GET /images/j/1-a.png HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert_eq!(route(&bare, KEY), Route::Status(401, "Unauthorized"));
        let in_url = head(&format!("GET /images/j/1-a.png?key={KEY} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"));
        assert_eq!(route(&in_url, KEY), Route::Status(401, "Unauthorized"));
        let keyed = head(&format!("GET /images/j/1-a.png HTTP/1.1\r\nAuthorization: Bearer {KEY}\r\n\r\n"));
        assert_eq!(route(&keyed, KEY), Route::Image { head_only: false });
    }

    #[test]
    fn paste_upload_checks_key_origin_and_method() {
        let post = |headers: &str| head(&format!("POST /images/pasted HTTP/1.1\r\n{headers}\r\n"));
        let auth = format!("Authorization: Bearer {KEY}\r\n");
        assert_eq!(route(&post(""), KEY), Route::Status(401, "Unauthorized"));
        assert_eq!(route(&post(&format!("{auth}Origin: null\r\n")), KEY), Route::Status(403, "Forbidden"));
        assert_eq!(route(&post(&auth), KEY), Route::Upload);
        let other = head(&format!("POST /images/j/file HTTP/1.1\r\n{auth}\r\n"));
        assert_eq!(route(&other, KEY), Route::Status(405, "Method Not Allowed"));
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mork-web-resolve-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(&dir).unwrap()
    }

    // A build folder: its binary, and its pages when given.
    fn build(base: &Path, name: &str, index: Option<&str>) -> PathBuf {
        let dir = base.join(name);
        std::fs::create_dir_all(dir.join("web/dist")).unwrap();
        std::fs::write(dir.join("mork"), "binary").unwrap();
        if let Some(text) = index {
            std::fs::write(dir.join("web/dist/index.html"), text).unwrap();
        }
        dir.join("mork")
    }

    #[test]
    fn resolve_assets_serves_the_running_builds_pages_unless_configured() {
        let base = scratch("serve");
        let (one, two) = (build(&base, "one", Some("one")), build(&base, "two", Some("two")));
        assert_eq!(resolve_assets(&one, None), Some(base.join("one/web/dist")));
        assert_eq!(resolve_assets(&two, None), Some(base.join("two/web/dist")));
        assert_eq!(resolve_assets(&one, None), Some(base.join("one/web/dist")));
        assert_eq!(resolve_assets(&one, Some("/nowhere/dist")), Some(PathBuf::from("/nowhere/dist")));
        assert_eq!(resolve_assets(&build(&base, "bare", None), None), None);
        let linked = build(&base, "linked", None);
        std::os::unix::fs::symlink(base.join("one/web/dist/index.html"), base.join("linked/web/dist/index.html"))
            .unwrap();
        assert_eq!(resolve_assets(&linked, None), None);
        std::fs::create_dir_all(base.join("folder")).unwrap();
        std::fs::write(base.join("folder/mork"), "binary").unwrap();
        std::fs::create_dir_all(base.join("folder/web")).unwrap();
        std::os::unix::fs::symlink(base.join("two/web/dist"), base.join("folder/web/dist")).unwrap();
        assert_eq!(resolve_assets(&base.join("folder/mork"), None), None);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn dashboard_says_which_pages_are_missing() {
        let base = scratch("dashboard");
        let bin = build(&base, "one", Some("one"));
        assert_eq!(dashboard(resolve_assets(&bin, None).as_deref(), false), Ok(()));
        assert_eq!(dashboard(None, false), Err("[mork] web_assets is unset and this build has no web/dist"));
        let broken = Path::new("/nowhere/dist");
        assert_eq!(dashboard(Some(broken), true), Err("web_assets has no readable dashboard index.html"));
        std::fs::remove_file(base.join("one/web/dist/index.html")).unwrap();
        let gone = dashboard(Some(&base.join("one/web/dist")), false);
        assert_eq!(gone, Err("this build's web/dist has no readable dashboard index.html"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn route_keeps_ws_exclusive_and_dispatches_static_methods() {
        let plain_ws = head(&format!("GET /ws?key={KEY} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"));
        assert_eq!(route(&plain_ws, KEY), Route::Ws(http::WsCheck::Status(426, "Upgrade Required")));

        let unauth_ws = head("GET /ws HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert_eq!(route(&unauth_ws, KEY), Route::Ws(http::WsCheck::Status(401, "Unauthorized")));

        let get_page = head("GET /cards/fac-671 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert_eq!(route(&get_page, KEY), Route::Static { head_only: false });

        let head_page = head("HEAD / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert_eq!(route(&head_page, KEY), Route::Static { head_only: true });

        let post_page = head("POST / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert_eq!(route(&post_page, KEY), Route::Status(405, "Method Not Allowed"));
    }
}
