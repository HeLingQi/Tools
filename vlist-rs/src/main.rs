mod config;
mod listing;
use axum::{
    Router,
    extract::{ConnectInfo, Request, State},
    http::{HeaderValue, StatusCode as Code, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use config::{Settings, clean, under};
use listing::Resource;
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use std::{
    net::{SocketAddr, TcpListener},
    sync::Arc,
    time::Instant,
};
use subtle::ConstantTimeEq;
use tower_http::services::ServeFile;

async fn dispatch(cfg: Arc<Settings>, mut req: Request) -> Response {
    let Ok(decoded) = percent_decode_str(req.uri().path()).decode_utf8() else {
        return Code::BAD_REQUEST.into_response();
    };
    let Some(full) = clean(&decoded) else {
        return Code::NOT_FOUND.into_response();
    };
    let Some(path) = under(&full, &cfg.endpoint) else {
        return (Code::NOT_FOUND, "Not Found EndPoint! ").into_response();
    };
    let method = req.method().as_str();
    let allow = if cfg.webdav {
        "GET, HEAD, OPTIONS, PROPFIND"
    } else {
        "GET, HEAD, OPTIONS"
    };
    if method == "OPTIONS" {
        let mut res = (
            Code::NO_CONTENT,
            [
                (header::ALLOW, allow),
                (header::ACCESS_CONTROL_ALLOW_METHODS, allow),
            ],
        )
            .into_response();
        if cfg.webdav {
            res.headers_mut()
                .insert("dav", HeaderValue::from_static("1"));
        }
        return res;
    }
    let prop = method == "PROPFIND";
    if !(matches!(method, "GET" | "HEAD") || prop && cfg.webdav) {
        return (
            Code::METHOD_NOT_ALLOWED,
            [(header::ALLOW, allow)],
            "Method Not Allowed",
        )
            .into_response();
    }
    let headers = req.headers();
    let h = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    };
    if let Some((_, expected)) = cfg
        .auth
        .iter()
        .find(|(prefix, _)| under(path, prefix).is_some())
    {
        let valid = h("authorization")
            .split_once(' ')
            .filter(|(kind, _)| kind.eq_ignore_ascii_case("basic"))
            .and_then(|(_, v)| STANDARD.decode(v).ok())
            .is_some_and(|s| bool::from(s.ct_eq(expected.as_bytes())));
        if !valid {
            return (
                Code::UNAUTHORIZED,
                [(
                    header::WWW_AUTHENTICATE,
                    "Basic realm=\" \", charset=\"UTF-8\"",
                )],
            )
                .into_response();
        }
    }
    if let Some(location) = cfg.redirects.get(path) {
        return (Code::FOUND, [(header::LOCATION, location)]).into_response();
    }
    let dav = cfg.webdav
        && (prop
            || cfg.index.is_none()
            || h("content-type").starts_with("application/xml")
            || h("content-type").starts_with("text/xml"));
    let zero = dav && h("depth") == "0";
    let relative = path.to_owned();
    let result =
        tokio::task::spawn_blocking(move || listing::resolve(&cfg, &relative, dav, prop, zero))
            .await;
    let (file, modified, size) = match result {
        Ok(Some(Resource::Page(page))) => return page,
        Ok(Some(Resource::File(file, modified, size))) => (file, modified, size),
        Ok(None) => return (Code::NOT_FOUND, "Not Found! ").into_response(),
        Err(_) => return Code::INTERNAL_SERVER_ERROR.into_response(),
    };
    // ServeFile does not evaluate If-Range. A stale validator requires a full response.
    if let Some(value) = req.headers().get(header::IF_RANGE) {
        let date = value
            .to_str()
            .ok()
            .and_then(|s| httpdate::parse_http_date(s).ok());
        if !date.is_some_and(|t| modified.duration_since(t).is_ok_and(|d| d.as_secs() == 0)) {
            req.headers_mut().remove(header::RANGE);
        }
    }
    // ServeFile otherwise emits 0-0/0 on empty files and rejects oversized suffixes.
    if req.method() != "GET" || size == 0 {
        req.headers_mut().remove(header::RANGE);
    } else if req
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok()?.strip_prefix("bytes=-"))
        .is_some_and(|v| {
            v.bytes().all(|b| b.is_ascii_digit()) && v.parse::<u64>().is_ok_and(|n| n > size)
        })
    {
        req.headers_mut()
            .insert(header::RANGE, HeaderValue::from_static("bytes=0-"));
    }
    let mut preview = false;
    let mut force = false;
    for (name, v) in url::form_urlencoded::parse(req.uri().query().unwrap_or("").as_bytes()) {
        if v == "1" {
            match name.as_ref() {
                "preview" => preview = true,
                "raw" | "download" | "attachment" => force = true,
                _ => (),
            }
        }
    }
    let mut response = match ServeFile::new(&file).try_call(req).await {
        Ok(r) => r.into_response(),
        Err(_) => return Code::NOT_FOUND.into_response(),
    };
    // Files are untrusted documents, not part of the index application's origin.
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if !dav && (!preview || force) && response.status().is_success() {
        let name = file.file_name().unwrap().to_string_lossy();
        let encoded = utf8_percent_encode(&name, NON_ALPHANUMERIC);
        let disposition = format!("attachment; filename*=UTF-8''{encoded}");
        response.headers_mut().insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_str(&disposition).unwrap(),
        );
    }
    response
}
async fn handler(
    State(cfg): State<Arc<Settings>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    req: Request,
) -> Response {
    if cfg.quiet {
        return dispatch(cfg, req).await;
    }
    let start = Instant::now();
    let method = req.method().clone();
    let uri = req.uri().clone();
    let response = dispatch(cfg, req).await;
    println!(
        "{} {} {} {} {:?}",
        addr.ip(),
        method,
        uri.path(),
        response.status(),
        start.elapsed()
    );
    response
}

#[tokio::main]
async fn main() -> config::Result<()> {
    let cfg = config::load()?;
    if cfg.background && std::env::var_os("VLIST_CHILD").is_none() {
        use std::process::{Command, Stdio};
        let mut cmd = Command::new(std::env::current_exe()?);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        cmd.args(std::env::args_os().skip(1))
            .env("VLIST_CHILD", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        return Ok(());
    }
    let listener = TcpListener::bind((cfg.bind.as_str(), cfg.port))?;
    listener.set_nonblocking(true)?;
    let tls = if cfg.cert.is_file() {
        Some(axum_server::tls_rustls::RustlsConfig::from_pem_file(&cfg.cert, &cfg.key).await?)
    } else {
        None
    };
    if !cfg.quiet {
        println!(
            "Root: {}\nServer: {}\nEndpoint: {}\nWebDAV: {}",
            cfg.root.display(),
            listener.local_addr()?,
            cfg.endpoint,
            cfg.webdav
        );
    }
    let app = Router::new()
        .fallback(handler)
        .with_state(Arc::new(cfg))
        .into_make_service_with_connect_info::<SocketAddr>();
    let mut server = axum_server::from_tcp(listener)?;
    server
        .http_builder()
        .http1()
        .header_read_timeout(std::time::Duration::from_secs(10));
    if let Some(tls) = tls {
        server
            .acceptor(axum_server::tls_rustls::RustlsAcceptor::new(tls))
            .serve(app)
            .await?
    } else {
        server.serve(app).await?
    }
    Ok(())
}
