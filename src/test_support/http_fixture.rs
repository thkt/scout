use std::collections::{HashMap, HashSet};

use futures_util::{StreamExt, stream};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;

type Route = (&'static str, Value, &'static [&'static str]);

pub(crate) struct HttpFixture {
    pub(crate) uri: String,
    task: JoinHandle<()>,
}

impl HttpFixture {
    pub(crate) async fn start(routes: &[Route]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let uri = format!("http://{}", listener.local_addr().unwrap());
        let routes: HashMap<_, _> = routes
            .iter()
            .map(|(path, body, dependencies)| (*path, (body.to_string(), *dependencies)))
            .collect();
        let task = tokio::spawn(async move {
            let requests = &watch::Sender::new(HashSet::new());
            let routes = &routes;
            let connections =
                stream::poll_fn(|cx| listener.poll_accept(cx).map(|r| Some(r.unwrap().0)));
            connections.for_each_concurrent(None, |mut stream| async move {
                let mut input = BufReader::new(&mut stream);
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    if input.read_until(b'\n', &mut head).await.unwrap() == 0 {
                        return;
                    }
                }
                let start = str::from_utf8(&head).unwrap();
                let target = start.split_whitespace().nth(1).unwrap();
                let path = target.split('?').next().unwrap();
                let (&route, (body, dependencies)) =
                    routes.get_key_value(path).expect("unexpected fixture request");
                requests.send_modify(|seen| {
                    seen.insert(route);
                });
                requests.subscribe()
                    .wait_for(|seen| dependencies.iter().all(|path| seen.contains(path)))
                    .await.unwrap();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }).await;
        });
        Self { uri, task }
    }
}

impl Drop for HttpFixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
