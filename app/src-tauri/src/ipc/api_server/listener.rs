//! The task that listens on the API server's port.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use draggy_api::server::HOST;
use tauri::async_runtime::{JoinHandle, block_on, spawn};

/// How long a stopped task may take to let go of its port.
const LET_GO: Duration = Duration::from_secs(2);

type Task = (u16, JoinHandle<()>);

pub struct Listener(Mutex<Option<Task>>);

impl Listener {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// The port it listens on, while it does.
    pub fn port(&self) -> Option<u16> {
        self.task()
            .as_ref()
            .filter(|(_, task)| !task.inner().is_finished())
            .map(|(port, _)| *port)
    }

    /// Listens on `port`, and answers false when it already does. Answers being written go on to their end.
    /// Waits for the old port, so never call it from async code.
    pub fn listen(
        &self,
        port: u16,
        router: impl FnOnce() -> axum::Router,
    ) -> std::io::Result<bool> {
        if self.port() == Some(port) {
            return Ok(false);
        }
        self.stop();
        let socket = std::net::TcpListener::bind((HOST, port))?;
        socket.set_nonblocking(true)?;
        let router = router();
        let task = spawn(async move {
            if let Ok(socket) = tokio::net::TcpListener::from_std(socket) {
                let _ = axum::serve(socket, router).await;
            }
        });
        *self.task() = Some((port, task));
        Ok(true)
    }

    /// Stops listening, and returns once the port is free. Never call it from async code.
    pub fn stop(&self) {
        let stopped = self.abort();
        if let Some((_, task)) = stopped {
            // The port is only free once the runtime has dropped the task.
            let _ = block_on(async { tokio::time::timeout(LET_GO, task).await });
        }
    }

    /// Stops listening without waiting for the port.
    pub fn abort(&self) -> Option<Task> {
        let running = self.task().take();
        if let Some((_, task)) = &running {
            task.abort();
        }
        running
    }

    fn task(&self) -> MutexGuard<'_, Option<Task>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::sync::mpsc;

    use axum::body::Body;
    use axum::routing::get;
    use futures_util::StreamExt;

    use super::*;

    const WAIT: Duration = Duration::from_secs(10);

    fn free_port() -> u16 {
        let socket = std::net::TcpListener::bind((HOST, 0)).expect("bind");
        socket.local_addr().expect("address").port()
    }

    /// Answers with `name` at `/name`.
    fn named(name: &'static str) -> axum::Router {
        axum::Router::new().route("/name", get(move || async move { name }))
    }

    /// A router whose `/slow` answer is written piece by piece as the test sends them.
    fn slow() -> (
        axum::Router,
        tokio::sync::mpsc::UnboundedSender<&'static str>,
    ) {
        let (send, receive) = tokio::sync::mpsc::unbounded_channel::<&'static str>();
        let pieces = std::sync::Arc::new(Mutex::new(Some(receive)));
        let answer = move || {
            let receive = pieces.lock().expect("pieces").take().expect("one request");
            async move {
                let pieces = futures_util::stream::unfold(receive, |mut receive| async move {
                    let piece = receive.recv().await?;
                    Some((piece, receive))
                });
                Body::from_stream(pieces.map(Ok::<_, std::io::Error>))
            }
        };
        (axum::Router::new().route("/slow", get(answer)), send)
    }

    fn ask(port: u16, path: &str) -> std::io::Result<TcpStream> {
        let mut stream = TcpStream::connect((HOST, port))?;
        stream.set_read_timeout(Some(WAIT))?;
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\n\r\n"
        )?;
        Ok(stream)
    }

    fn answer(port: u16, path: &str) -> std::io::Result<String> {
        let mut text = String::new();
        ask(port, path)?.read_to_string(&mut text)?;
        Ok(text)
    }

    /// Reads until `part` has come.
    fn read_up_to(stream: &mut TcpStream, part: &str) -> String {
        let mut text = Vec::new();
        let mut byte = [0u8; 1];
        while !String::from_utf8_lossy(&text).contains(part) {
            assert_eq!(stream.read(&mut byte).expect("read"), 1, "cut off");
            text.push(byte[0]);
        }
        String::from_utf8_lossy(&text).into_owned()
    }

    #[test]
    fn the_server_on_the_same_port_goes_on() {
        let listener = Listener::new();
        let port = free_port();
        assert!(listener.listen(port, || named("first")).expect("listen"));

        let again = listener.listen(port, || panic!("a second server was made"));

        assert!(!again.expect("listen"));
        assert!(answer(port, "/name").expect("answer").ends_with("first"));
        listener.stop();
    }

    #[test]
    fn switching_off_and_on_again_finds_the_port_free() {
        let listener = Listener::new();
        let port = free_port();
        for round in 0..100 {
            let on = listener.listen(port, || named("on"));
            assert!(on.is_ok(), "round {round}: {on:?}");
            listener.stop();
            assert_eq!(listener.port(), None);
        }
    }

    #[test]
    fn an_answer_being_written_ends_on_the_old_port_while_the_new_one_answers() {
        let listener = Listener::new();
        let (router, pieces) = slow();
        let (old, new) = (free_port(), free_port());
        listener.listen(old, || router).expect("listen");
        let mut reading = ask(old, "/slow").expect("asked");
        pieces.send("one ").expect("sent");
        read_up_to(&mut reading, "one ");

        assert!(listener.listen(new, || named("new")).expect("moved"));

        assert_eq!(listener.port(), Some(new));
        assert!(answer(new, "/name").expect("answer").ends_with("new"));
        assert!(TcpStream::connect((HOST, old)).is_err());
        pieces.send("two").expect("still written");
        read_up_to(&mut reading, "two");
        listener.stop();
    }

    #[test]
    fn it_listens_again_on_a_port_where_an_answer_is_still_being_written() {
        let listener = Listener::new();
        let (router, pieces) = slow();
        let port = free_port();
        listener.listen(port, || router).expect("listen");
        let mut reading = ask(port, "/slow").expect("asked");
        pieces.send("one ").expect("sent");
        read_up_to(&mut reading, "one ");

        listener.stop();
        assert!(listener.listen(port, || named("again")).expect("listen"));

        assert!(answer(port, "/name").expect("answer").ends_with("again"));
        pieces.send("two").expect("still written");
        read_up_to(&mut reading, "two");
        listener.stop();
    }

    #[test]
    fn a_taken_port_is_an_error_and_nothing_listens() {
        let taken = std::net::TcpListener::bind((HOST, 0)).expect("bind");
        let port = taken.local_addr().expect("address").port();
        let listener = Listener::new();

        let error = listener
            .listen(port, || named("never"))
            .expect_err("a taken port");

        assert_eq!(error.kind(), std::io::ErrorKind::AddrInUse);
        assert_eq!(listener.port(), None);
    }

    #[test]
    fn stopping_waits_from_a_thread_the_runtime_lends() {
        static LISTENER: Listener = Listener::new();
        let port = free_port();
        let (done, ended) = mpsc::channel();
        tauri::async_runtime::spawn_blocking(move || {
            LISTENER.listen(port, || named("on")).expect("listen");
            LISTENER.stop();
            let _ = done.send(LISTENER.listen(port, || named("on")).is_ok());
            LISTENER.stop();
        });

        assert_eq!(ended.recv_timeout(WAIT), Ok(true));
    }
}
