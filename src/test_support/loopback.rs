use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use std::{env, io};

#[macro_export]
macro_rules! loopback_or_return {
    ($fixture:expr) => {
        match $fixture {
            Some(value) => value,
            None => return,
        }
    };
}

pub(crate) fn guard_loopback_bind(
    test_name: &str,
    bind_result: io::Result<TcpListener>,
    force: bool,
) -> Option<TcpListener> {
    match bind_result {
        Ok(listener) => Some(listener),
        Err(e) => {
            if force {
                panic!(
                    "[network-guard] {test_name}: bind failed and SCOUT_NETWORK_TESTS is set: {e}"
                );
            }
            super::warn_loopback_skip(test_name);
            None
        }
    }
}

pub(crate) fn bind_loopback(test_name: &str) -> Option<TcpListener> {
    let force = env::var("SCOUT_NETWORK_TESTS").is_ok();
    guard_loopback_bind(test_name, TcpListener::bind("127.0.0.1:0"), force)
}

pub(crate) type CountedServer = (String, Arc<AtomicUsize>, JoinHandle<io::Result<()>>);

pub(crate) fn spawn_accept_loop<F>(
    test_name: &str,
    accept_count: usize,
    respond: F,
) -> Option<CountedServer>
where
    F: Fn(&mut TcpStream) -> io::Result<()> + Send + 'static,
{
    let listener = bind_loopback(test_name)?;
    let addr = listener
        .local_addr()
        .expect("a bound listener reports its address");
    let counter = Arc::new(AtomicUsize::new(0));
    let counter_clone = Arc::clone(&counter);
    let handle = thread::spawn(move || -> io::Result<()> {
        let mut result = Ok(());
        for _ in 0..accept_count {
            let (mut stream, _) = listener.accept()?;
            counter_clone.fetch_add(1, Ordering::SeqCst);
            let mut wait_for_request_bytes_before_replying = [0u8; 4096];
            let _ = stream.read(&mut wait_for_request_bytes_before_replying);
            result = result.and(respond(&mut stream));
        }
        result
    });
    Some((format!("http://{addr}"), counter, handle))
}

pub(crate) fn join_server_thread(handle: JoinHandle<io::Result<()>>) {
    wait_for_server(&handle, Duration::from_secs(5));
    handle
        .join()
        .expect("server thread should not panic")
        .expect("server thread should not fail while writing the response");
}

pub(super) fn wait_for_server(handle: &JoinHandle<io::Result<()>>, deadline: Duration) {
    let started = Instant::now();
    while !handle.is_finished() {
        if started.elapsed() >= deadline {
            panic!(
                "server thread did not finish within {deadline:?}; likely cause: \
                 accept_count exceeds the number of client connections, so the \
                 thread blocks in listener.accept()"
            );
        }
        thread::sleep(Duration::from_millis(10));
    }
}
