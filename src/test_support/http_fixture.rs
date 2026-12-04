use std::collections::HashSet;

use futures_util::{FutureExt, StreamExt, stream};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, body::Incoming};
use hyper_util::rt::TokioIo;
use serde_json::Value;
use tokio::net::TcpListener;
use tokio::sync::watch;

pub(crate) type Route<'a> = (&'a str, Value, &'a [&'a str]);

pub(crate) async fn with_routes<T>(routes: &[Route<'_>], run: impl AsyncFnOnce(String) -> T) -> T {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let uri = format!("http://{}", listener.local_addr().unwrap());
    let seen = watch::Sender::new(HashSet::new());
    let service = service_fn(async |request: Request<Incoming>| {
        let (route, body, dependencies) = routes
            .iter()
            .rfind(|(path, _, _)| *path == request.uri().path())
            .expect("unexpected fixture request");
        // Publish arrival before waiting. A cycle can finish only if its requests overlap.
        seen.send_if_modified(|paths| paths.insert(*route));
        seen.subscribe()
            .wait_for(|paths| dependencies.iter().all(|p| paths.contains(p)))
            .await
            .unwrap();
        Response::builder()
            .header("Content-Type", "application/json")
            .body(body.to_string())
    });
    let mut http = http1::Builder::new();
    http.keep_alive(false);
    let connections = stream::poll_fn(|cx| listener.poll_accept(cx).map(|r| Some(r.unwrap().0)));
    let serve = connections.for_each_concurrent(None, |socket| {
        http.serve_connection(TokioIo::new(socket), &service)
            .map(Result::unwrap)
    });
    tokio::select! {
        output = run(uri) => output,
        () = serve => unreachable!("fixture accepts until the command finishes"),
    }
}
