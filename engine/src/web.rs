use crate::{collector::Collector, memory, sync, usage};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use http_body_util::Full;
use hyper::{
    body::Bytes, header, server::conn::http1, service::service_fn, Method, Request, Response,
    StatusCode,
};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use std::{
    borrow::Cow,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{net::TcpListener, sync::Mutex};

const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; frame-ancestors 'none'";

/// Another site can POST to loopback, but adding this header needs a preflight, which is refused.
const SYNC_HEADER: &str = "x-chronicles-sync";

macro_rules! asset {
    ($file:literal, $mime:literal) => {
        Some(($mime, include_bytes!(concat!("../../src/web/", $file))))
    };
}

fn embedded(file: &str) -> Option<(&'static str, &'static [u8])> {
    match file {
        "index.html" => asset!("index.html", "text/html"),
        "app.js" => asset!("app.js", "text/javascript"),
        "combobox.js" => asset!("combobox.js", "text/javascript"),
        "calendar.js" => asset!("calendar.js", "text/javascript"),
        "analytics.mjs" => asset!("analytics.mjs", "text/javascript"),
        "style.css" => asset!("style.css", "text/css"),
        "shadcn.css" => asset!("shadcn.css", "text/css"),
        "favicon.png" => asset!("favicon.png", "image/png"),
        "Geist.woff2" => asset!("Geist.woff2", "font/woff2"),
        _ => None,
    }
}

fn embedded_text(file: &str) -> &'static str {
    std::str::from_utf8(embedded(file).expect("known web asset").1).expect("UTF-8 web asset")
}

pub fn demo_report() -> Value {
    let mut report: Value =
        serde_json::from_str(include_str!("../../examples/demo.json")).expect("valid demo");
    let fields = [
        "input",
        "output",
        "cacheRead",
        "cacheWrite",
        "requests",
        "costRequests",
    ];
    let mut hourly = Vec::new();
    let mut next_session = 0;
    for row in report["rows"].as_array_mut().expect("demo rows") {
        let first_session = next_session;
        let requests = row["requests"].as_u64().expect("demo requests");
        let count = requests.min(4);
        let mut spent = 0.0;
        for (index, hour) in [8, 11, 15, 20].into_iter().take(count as usize).enumerate() {
            let mut bucket = row.clone();
            for field in fields {
                if let Some(value) = row[field].as_u64() {
                    bucket[field] =
                        json!(value / count + u64::from((index as u64) < value % count));
                }
            }
            bucket["total"] = json!(fields[..4]
                .iter()
                .map(|field| bucket[field].as_u64().unwrap())
                .sum::<u64>());
            if let Some(cost) = row["cost"].as_f64() {
                let portion = if index as u64 == count - 1 {
                    cost - spent
                } else {
                    cost * bucket["requests"].as_f64().unwrap() / requests as f64
                };
                let portion = usage::round_cost(portion);
                spent += portion;
                bucket["cost"] = json!(portion);
            }
            let date = row["date"].as_str().unwrap();
            bucket["hour"] = json!(format!("{date}T{hour:02}:00:00+00:00"));
            let session_count = bucket["requests"].as_u64().unwrap().div_ceil(3);
            bucket["sessionKeys"] =
                json!((next_session..next_session + session_count).collect::<Vec<_>>());
            next_session += session_count;
            hourly.push(bucket);
        }
        row["sessionKeys"] = json!((first_session..next_session).collect::<Vec<_>>());
    }
    report["hourlyRows"] = json!(hourly);
    report
}

pub struct Site {
    collector: Option<Mutex<Collector>>,
    demo: bool,
    web_dir: Option<PathBuf>,
    /// The lock keeps simultaneous page loads from running SSH side by side.
    remote: Option<Mutex<sync::Remote>>,
}

pub async fn serve(
    port: u16,
    demo: bool,
    web_dir: Option<PathBuf>,
    collector: Option<Collector>,
    remote: Option<sync::Remote>,
) -> io::Result<()> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    println!("Chronicles: http://{}", listener.local_addr()?);
    let site = Arc::new(Site::new(demo, web_dir, collector, remote));
    loop {
        let (stream, _) = listener.accept().await?;
        let site = site.clone();
        tokio::spawn(async move {
            let handler = service_fn(move |request| {
                let site = site.clone();
                async move { site.respond(request).await }
            });
            let _ = http1::Builder::new()
                .keep_alive(false)
                .serve_connection(TokioIo::new(stream), handler)
                .await;
        });
    }
}

impl Site {
    pub fn new(
        demo: bool,
        web_dir: Option<PathBuf>,
        collector: Option<Collector>,
        remote: Option<sync::Remote>,
    ) -> Self {
        Self {
            collector: collector.map(Mutex::new),
            demo,
            web_dir,
            remote: remote.map(Mutex::new),
        }
    }

    /// Answers a request from the desktop app's own webview, which loads the dashboard
    /// through a custom URL scheme. Only that webview can reach the scheme, so the
    /// loopback Host check does not apply; the sync header check still does.
    pub async fn respond_in_app<B>(&self, request: Request<B>) -> Response<Vec<u8>> {
        let mut local = Request::builder()
            .method(request.method().clone())
            .uri(
                request
                    .uri()
                    .path_and_query()
                    .map_or("/", |path| path.as_str()),
            )
            .header(header::HOST, "localhost");
        if let Some(value) = request.headers().get(SYNC_HEADER) {
            local = local.header(SYNC_HEADER, value);
        }
        if let Some(value) = request.headers().get("x-chronicles-host") {
            local = local.header("x-chronicles-host", value);
        }
        let response = match local.body(()) {
            Ok(local) => self.respond(local).await,
            Err(problem) => Err(io::Error::other(problem)),
        };
        let response = response.unwrap_or_else(|problem| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &problem.to_string(),
                "Server got itself in trouble",
            )
        });
        let (parts, body) = response.into_parts();
        let body = match http_body_util::BodyExt::collect(body).await {
            Ok(body) => body.to_bytes().to_vec(),
            Err(never) => match never {},
        };
        Response::from_parts(parts, body)
    }

    async fn respond<B>(&self, request: Request<B>) -> io::Result<Response<Full<Bytes>>> {
        let syncing = request.method() == Method::POST && request.uri().path() == "/api/sync";
        if request.method() != Method::GET && !syncing {
            let method = request.method().as_str();
            return Ok(error(
                StatusCode::NOT_IMPLEMENTED,
                &format!("Unsupported method ('{method}')"),
                "Server does not support this operation",
            ));
        }
        let host = request
            .headers()
            .get(header::HOST)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(':').next());
        if !matches!(host, Some("localhost" | "127.0.0.1"))
            || (syncing && !request.headers().contains_key(SYNC_HEADER))
        {
            return Ok(error(
                StatusCode::FORBIDDEN,
                "Forbidden",
                "Request forbidden -- authorization will not help",
            ));
        }
        let path = request.uri().path();
        let path = if path.starts_with("//") {
            Cow::Owned(format!("/{}", path.trim_start_matches('/')))
        } else {
            Cow::Borrowed(path)
        };
        let path = if request.uri().scheme().is_some() {
            ""
        } else {
            path.as_ref()
        };
        let (content, mime) = match path {
            "/api/sync" if syncing => (
                Bytes::from(serde_json::to_vec(
                    &self
                        .sync(
                            request
                                .headers()
                                .get("x-chronicles-host")
                                .and_then(|v| v.to_str().ok()),
                        )
                        .await,
                )?),
                "application/json",
            ),
            "/api/ssh-hosts" => {
                let host = if self.demo { None } else if let Some(remote) = &self.remote { remote.lock().await.saved_host() } else { None };
                let mut hosts = if self.demo { Vec::new() } else { sync::ssh_aliases() };
                if let Some(saved) = &host { if !hosts.contains(saved) { hosts.push(saved.clone()); } }
                (Bytes::from(serde_json::to_vec(&json!({"hosts": hosts, "selected": host}))?), "application/json")
            },
            "/api/demo" | "/api/usage" | "/api/local" => {
                let report = if path == "/api/demo" || (self.demo && path != "/api/local") {
                    demo_report()
                } else if let Some(collector) = &self.collector {
                    collector.lock().await.collect().await
                } else {
                    return Ok(error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Usage scan failed",
                        "Server got itself in trouble",
                    ));
                };
                let content = Bytes::from(serde_json::to_vec(&report)?);
                drop(report);
                memory::release();
                (content, "application/json")
            }
            _ => {
                let file = if path == "/" {
                    "index.html"
                } else {
                    path.strip_prefix('/').unwrap_or("")
                };
                let Some((mime, bytes)) = embedded(file) else {
                    return Ok(error(
                        StatusCode::NOT_FOUND,
                        "Not Found",
                        "Nothing matches the given URI",
                    ));
                };
                let content = if let Some(dir) = &self.web_dir {
                    Bytes::from(std::fs::read(dir.join(file))?)
                } else {
                    Bytes::from_static(bytes)
                };
                (content, mime)
            }
        };
        Ok(Response::builder()
            .header(header::CONTENT_TYPE, format!("{mime}; charset=utf-8"))
            .header(header::CACHE_CONTROL, "no-store")
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header(header::CONTENT_SECURITY_POLICY, CSP)
            .header(header::CONTENT_LENGTH, content.len())
            .body(Full::new(content))
            .expect("valid response"))
    }

    async fn sync(&self, host: Option<&str>) -> Value {
        let Some(remote) = self.remote.as_ref().filter(|_| !self.demo) else {
            return json!({"synced": false});
        };
        let remote = remote.lock().await;
        let result = match host {
            Some(host) => remote.connect(host).await,
            None => remote.refresh().await,
        };
        match result {
            Ok(synced) => json!({"synced": synced}),
            Err(error) => json!({"synced": false, "error": error}),
        }
    }
}

fn error(status: StatusCode, message: &str, explanation: &str) -> Response<Full<Bytes>> {
    let code = status.as_u16();
    let page = format!("<!DOCTYPE HTML>\n<html lang=\"en\">\n    <head>\n        <meta charset=\"utf-8\">\n        <title>Error response</title>\n    </head>\n    <body>\n        <h1>Error response</h1>\n        <p>Error code: {code}</p>\n        <p>Message: {message}.</p>\n        <p>Error code explanation: {code} - {explanation}.</p>\n    </body>\n</html>\n");
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/html;charset=utf-8")
        .header(header::CONTENT_LENGTH, page.len())
        .body(Full::new(Bytes::from(page)))
        .expect("valid error response")
}

fn inline_styles(page: String, file: &str, styles: &str) -> String {
    page.replace(
        &format!("<link rel=\"stylesheet\" href=\"/{file}\" />"),
        &format!("<style>{styles}</style>"),
    )
}

fn without_import(module: &str) -> &str {
    if let Some(import) = module.strip_prefix("import ") {
        if let Some((_, body)) = import.split_once(";\n") {
            return body;
        }
    }
    module
}

pub fn export(path: &Path, report: &Value) -> io::Result<()> {
    let font = STANDARD.encode(embedded("Geist.woff2").unwrap().1);
    let styles = embedded_text("style.css")
        .replace("/Geist.woff2", &format!("data:font/woff2;base64,{font}"));
    let mut page = inline_styles(
        embedded_text("index.html").to_owned(),
        "shadcn.css",
        embedded_text("shadcn.css"),
    );
    page = inline_styles(page, "style.css", &styles);
    for file in ["combobox.js", "calendar.js"] {
        page = page.replace(
            &format!("<script src=\"/{file}\"></script>"),
            &format!("<script>{}</script>", embedded_text(file)),
        );
    }
    let analytics = without_import(embedded_text("analytics.mjs")).replace("export ", "");
    let app = without_import(embedded_text("app.js"));
    let json = report.to_string().replace('<', "\\u003c");
    page = page.replace("<script type=\"module\" src=\"/app.js\"></script>",
        &format!("<script>window.CHRONICLES_DATA={json};</script><script type=\"module\">{analytics}\n{app}</script>"));
    let favicon = STANDARD.encode(embedded("favicon.png").unwrap().1);
    page = page
        .replace("href=\"/\"", "href=\"#\"")
        .replace("/favicon.png", &format!("data:image/png;base64,{favicon}"));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn development_assets_are_read_from_disk_on_each_request() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("index.html");
        let site = Site {
            collector: None,
            demo: true,
            web_dir: Some(dir.path().into()),
            remote: None,
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            for version in ["first", "revised"] {
                std::fs::write(&file, version).unwrap();
                let request = Request::get("/")
                    .header(header::HOST, "localhost")
                    .body(())
                    .unwrap();
                let response = site.respond(request).await.unwrap();
                let body = http_body_util::BodyExt::collect(response.into_body())
                    .await
                    .unwrap()
                    .to_bytes();
                assert_eq!(body, version);
            }
            std::fs::write(dir.path().join("private.json"), "{}").unwrap();
            let request = Request::get("/private.json")
                .header(header::HOST, "localhost")
                .body(())
                .unwrap();
            assert_eq!(site.respond(request).await.unwrap().status(), 404);
        });
    }

    #[test]
    fn app_webview_requests_use_the_custom_scheme_path() {
        let site = Site::new(true, None, None, None);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let get = |uri| Request::get(uri).body(()).unwrap();
            for (uri, status) in [
                ("chronicles://localhost/", 200),
                ("chronicles://localhost/api/usage?refresh=1", 200),
                ("chronicles://localhost/private.json", 404),
            ] {
                let response = site.respond_in_app(get(uri)).await;
                assert_eq!(response.status(), status, "{uri}");
            }
            let index = site.respond_in_app(get("chronicles://localhost/")).await;
            assert_eq!(index.headers()[header::CONTENT_SECURITY_POLICY], CSP);
            assert_eq!(index.body().as_slice(), embedded("index.html").unwrap().1);
            for (header, status) in [(None, 403), (Some(SYNC_HEADER), 200)] {
                let mut request = Request::post("chronicles://localhost/api/sync");
                if let Some(name) = header {
                    request = request.header(name, "1");
                }
                let response = site.respond_in_app(request.body(()).unwrap()).await;
                assert_eq!(response.status(), status);
            }
        });
    }

    #[test]
    fn routes_check_host_and_serve_only_allowlisted_assets() {
        let site = Site {
            collector: None,
            demo: true,
            web_dir: None,
            remote: None,
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let request = |path, host| {
            Request::get(path)
                .header(header::HOST, host)
                .body(())
                .unwrap()
        };
        runtime.block_on(async {
            assert_eq!(
                site.respond(request("/", "invalid"))
                    .await
                    .unwrap()
                    .status(),
                403
            );
            assert_eq!(
                site.respond(request("/pricing.mjs", "localhost"))
                    .await
                    .unwrap()
                    .status(),
                404
            );
            assert_eq!(
                site.respond(request("/api/local", "localhost"))
                    .await
                    .unwrap()
                    .status(),
                500
            );
            let sync = |method: Method, header: Option<&str>| {
                let mut request = Request::builder()
                    .method(method)
                    .uri("/api/sync")
                    .header(header::HOST, "localhost");
                if let Some(name) = header {
                    request = request.header(name, "1");
                }
                request.body(()).unwrap()
            };
            for (method, header, status) in [
                (Method::POST, None, 403),
                (Method::GET, Some(SYNC_HEADER), 404),
                (Method::OPTIONS, Some(SYNC_HEADER), 501),
                (Method::POST, Some(SYNC_HEADER), 200),
            ] {
                let response = site.respond(sync(method, header)).await.unwrap();
                assert_eq!(response.status(), status);
            }
            for path in [
                "/",
                "/index.html",
                "/app.js",
                "/combobox.js",
                "/calendar.js",
                "/analytics.mjs",
                "/style.css",
                "/shadcn.css",
                "/favicon.png",
                "/Geist.woff2",
                "/api/demo",
                "/api/usage?refresh=1",
            ] {
                let response = site.respond(request(path, "127.0.0.1:8768")).await.unwrap();
                assert_eq!(response.status(), 200);
                assert_eq!(response.headers()[header::CONTENT_SECURITY_POLICY], CSP);
                assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
                assert_eq!(
                    response.headers()[header::X_CONTENT_TYPE_OPTIONS],
                    "nosniff"
                );
                assert!(response.headers()[header::CONTENT_TYPE]
                    .to_str()
                    .unwrap()
                    .ends_with("; charset=utf-8"));
            }
        });
    }
}
