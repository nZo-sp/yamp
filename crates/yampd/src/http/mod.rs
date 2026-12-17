//! The HTTP server (D1, D8): every REST route in [`routes::ROUTES`] is one generic handler
//! that turns path, query and JSON body into a [`Method`] and runs it through the
//! [`Dispatcher`].

mod errors;
mod guard;
mod index;
pub mod routes;
mod ws;

use std::collections::BTreeMap;
use std::future::Future;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, RawPathParams, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodFilter, MethodRouter};
use axum::{Json, middleware};
use serde_json::{Map, Value};
use yamp_proto::{ApiError, ErrorCode, Method};

pub use errors::HttpError;
use routes::{In, ROUTES, Route, Ty, Verb};

use crate::dispatch::Dispatcher;

/// The full app: REST routes, JSON 404 fallback, Host/Origin guard.
pub fn router(d: Dispatcher) -> Router {
    let mut by_path: BTreeMap<&'static str, MethodRouter<Dispatcher>> = BTreeMap::new();
    for route in ROUTES {
        let handler = move |State(d): State<Dispatcher>,
                            path: RawPathParams,
                            Query(query): Query<Vec<(String, String)>>,
                            body: Bytes| async move {
            let path = path.iter().map(|(k, v)| (k.to_owned(), v.to_owned()));
            handle(route, &d, path.collect(), query, &body).await
        };
        let methods = by_path.remove(route.path).unwrap_or_default();
        by_path.insert(route.path, methods.on(filter(route.verb), handler));
    }
    let mut app = Router::new();
    for (path, methods) in by_path {
        app = app.route(path, methods);
    }
    let settings = d.settings().get();
    let base = match settings.bind.parse::<std::net::IpAddr>() {
        Ok(ip) => format!("http://{}", std::net::SocketAddr::new(ip, settings.port)),
        Err(_) => format!("http://127.0.0.1:{}", settings.port),
    };
    let markdown_base = base.clone();
    let markdown_dispatcher = d.clone();
    let markdown = move || {
        let base = markdown_base.clone();
        let d = markdown_dispatcher.clone();
        async move {
            let instruction = d.settings().get().agent_instruction;
            let md = index::markdown(&base, &instruction);
            (
                [(
                    axum::http::header::CONTENT_TYPE,
                    "text/markdown; charset=utf-8",
                )],
                md,
            )
        }
    };
    let api = index::openapi(&base);
    let openapi = move || {
        let api = api.clone();
        async move { Json(api) }
    };
    app.route("/", axum::routing::get(markdown.clone()))
        .route("/llms.txt", axum::routing::get(markdown))
        .route("/openapi.json", axum::routing::get(openapi))
        .route("/ws", axum::routing::get(ws::handler))
        .fallback(not_found)
        .layer(middleware::from_fn(guard::local_only))
        .with_state(d)
}

/// Serves until `shutdown` resolves.
pub async fn serve(
    listener: tokio::net::TcpListener,
    d: Dispatcher,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    axum::serve(listener, router(d))
        .with_graceful_shutdown(shutdown)
        .await
}

fn filter(v: Verb) -> MethodFilter {
    match v {
        Verb::Get => MethodFilter::GET,
        Verb::Post => MethodFilter::POST,
        Verb::Put => MethodFilter::PUT,
        Verb::Patch => MethodFilter::PATCH,
        Verb::Delete => MethodFilter::DELETE,
    }
}

async fn not_found() -> HttpError {
    HttpError(ApiError::new(
        ErrorCode::NotFound,
        "no such endpoint (see GET / for the list)",
    ))
}

async fn handle(
    route: &'static Route,
    d: &Dispatcher,
    path: Vec<(String, String)>,
    query: Vec<(String, String)>,
    body: &[u8],
) -> Response {
    let result = async {
        let params = build_params(route, path, query, body)?;
        let method = Method::from_parts(route.method, params)?;
        d.dispatch(method).await
    }
    .await;
    match result {
        Ok(v) => Json(v).into_response(),
        Err(e) => HttpError(e).into_response(),
    }
}

/// Merges the JSON body object, query and path params (in that order; later wins) into
/// the method's params. Path and query strings are converted to the declared type.
fn build_params(
    route: &Route,
    path: Vec<(String, String)>,
    query: Vec<(String, String)>,
    body: &[u8],
) -> Result<Value, ApiError> {
    let mut params = Map::new();
    if !body.trim_ascii().is_empty() {
        match serde_json::from_slice(body) {
            Ok(Value::Object(obj)) => params = obj,
            Ok(_) => return Err(invalid_request("the body must be a JSON object")),
            Err(e) => return Err(invalid_request(format!("invalid JSON body: {e}"))),
        }
    }
    for (name, value) in query {
        let param = route
            .params
            .iter()
            .find(|p| p.loc == In::Query && p.name == name)
            .ok_or_else(|| ApiError::invalid_params(format!("unknown query parameter `{name}`")))?;
        params.insert(name, convert(param.name, param.ty, &value)?);
    }
    for (name, value) in path {
        let ty = route
            .params
            .iter()
            .find(|p| p.loc == In::Path && p.name == name)
            .map_or(Ty::Str, |p| p.ty);
        let v = convert(&name, ty, &value)?;
        params.insert(name, v);
    }
    Ok(Value::Object(params))
}

fn invalid_request(msg: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, msg)
}

/// Converts a path/query string. Lists are comma-separated.
fn convert(name: &str, ty: Ty, s: &str) -> Result<Value, ApiError> {
    let int = |s: &str| {
        s.trim()
            .parse::<i64>()
            .map(Value::from)
            .map_err(|_| ApiError::invalid_params(format!("`{name}` must be an integer")))
    };
    Ok(match ty {
        Ty::Str => Value::from(s),
        Ty::Int => int(s)?,
        Ty::Num => s
            .trim()
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .ok_or_else(|| ApiError::invalid_params(format!("`{name}` must be a number")))?,
        Ty::Bool => match s {
            "true" | "1" => Value::Bool(true),
            "false" | "0" => Value::Bool(false),
            _ => {
                return Err(ApiError::invalid_params(format!(
                    "`{name}` must be true or false"
                )));
            }
        },
        Ty::IntList => s.split(',').map(int).collect::<Result<Vec<_>, _>>()?.into(),
        Ty::StrList => s.split(',').map(Value::from).collect::<Vec<_>>().into(),
        Ty::Object | Ty::ObjList => {
            return Err(ApiError::invalid_params(format!(
                "`{name}` must be a JSON body field"
            )));
        }
    })
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
#[cfg(test)]
#[path = "ws_tests.rs"]
mod ws_tests;
