use super::{HostConnectionTokens, LaunchTarget};
use achbit_kernel_abi::HOST_UI_TOKEN_HEADER;
use http_body_util::{BodyExt, Empty};
use hyper::{body::Bytes, Request};
use hyper_util::{client::legacy::Client, rt::TokioExecutor};
use serde::Serialize;
use std::sync::Mutex;
use tauri::{async_runtime::JoinHandle, ipc::Channel, State};

#[derive(Default)]
pub struct ConversationStream(Mutex<ActiveStream>);

#[derive(Default)]
struct ActiveStream {
    generation: u64,
    task: Option<JoinHandle<()>>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StreamMessage {
    Bytes(Vec<u8>),
    Error(String),
}

impl ConversationStream {
    pub fn stop(&self, generation: Option<u64>) {
        let mut active = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if generation.is_none_or(|value| value == active.generation) {
            if let Some(task) = active.task.take() {
                task.abort();
            }
        }
    }
}

#[tauri::command]
pub fn achbit_start_conversation_events(
    target: State<'_, LaunchTarget>,
    tokens: State<'_, HostConnectionTokens>,
    streams: State<'_, ConversationStream>,
    channel: Channel<StreamMessage>,
) -> Result<u64, String> {
    let host = target.host.trim_matches(['[', ']']);
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let url = format!("http://{host}:{}/api/conversation/events", target.port);
    let token = tokens.ui_token().to_owned();
    let mut active = streams.0.lock().unwrap_or_else(|error| error.into_inner());
    active.generation = active
        .generation
        .checked_add(1)
        .ok_or("conversation_stream_id_exhausted")?;
    if let Some(previous) = active.task.take() {
        previous.abort();
    }
    active.task = Some(tauri::async_runtime::spawn(async move {
        let result = read_events(&url, &token, |bytes| {
            channel
                .send(StreamMessage::Bytes(bytes))
                .map_err(|error| error.to_string())
        })
        .await;
        if let Err(error) = result {
            let _ = channel.send(StreamMessage::Error(error));
        }
    }));
    Ok(active.generation)
}

#[tauri::command]
pub fn achbit_stop_conversation_events(streams: State<'_, ConversationStream>, generation: u64) {
    streams.stop(Some(generation));
}

async fn read_events(
    url: &str,
    token: &str,
    mut send: impl FnMut(Vec<u8>) -> Result<(), String>,
) -> Result<(), String> {
    // The endpoint and credentials belong to the shell's private Host proxy, including SSH forwarding.
    let client = Client::builder(TokioExecutor::new()).build_http::<Empty<Bytes>>();
    let request = Request::get(url)
        .header(HOST_UI_TOKEN_HEADER, token)
        .header("accept", "text/event-stream")
        .body(Empty::new())
        .map_err(|error| error.to_string())?;
    let response = client
        .request(request)
        .await
        .map_err(|error| error.to_string())?;
    let status = response.status();
    if !status.is_success()
        || !response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("text/event-stream"))
    {
        let bytes = response
            .into_body()
            .collect()
            .await
            .map_err(|error| error.to_string())?
            .to_bytes();
        let detail = String::from_utf8_lossy(&bytes);
        let error = serde_json::from_str::<serde_json::Value>(&detail).ok();
        let message = error
            .as_ref()
            .and_then(|value| value.get("message").or_else(|| value.get("error")))
            .and_then(|value| value.as_str())
            .unwrap_or(&detail);
        return Err(if message.is_empty() {
            format!("conversation_events_failed:HTTP {}", status.as_u16())
        } else {
            message.to_owned()
        });
    }
    let mut body = response.into_body();
    while let Some(frame) = body.frame().await {
        if let Ok(bytes) = frame.map_err(|error| error.to_string())?.into_data() {
            send(bytes.to_vec())?;
        }
    }
    Err("conversation_events_closed".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        sync::mpsc,
        time::Duration,
    };

    #[test]
    fn authenticated_terminal_bytes_arrive_while_the_stream_stays_open_and_cancel_releases_it() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!(
            "http://{}/api/conversation/events",
            listener.local_addr().unwrap()
        );
        let frame = b"event: settled\ndata: {\"sessionId\":\"s\"}\n\n";
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut headers = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                headers.push_str(&line.to_ascii_lowercase());
            }
            assert!(headers.starts_with("get /api/conversation/events http/1.1\r\n"));
            assert!(headers.contains("x-achbit-host-ui-token: test-token\r\n"));
            assert!(headers.contains("accept: text/event-stream\r\n"));
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",frame.len()).unwrap();
            socket.write_all(frame).unwrap();
            socket.write_all(b"\r\n").unwrap();
            socket.flush().unwrap();
            let mut byte = [0];
            assert_eq!(reader.read(&mut byte).unwrap(), 0);
        });
        let (sent, received) = mpsc::channel();
        let task = tauri::async_runtime::spawn(async move {
            read_events(&url, "test-token", |bytes| {
                sent.send(bytes).map_err(|error| error.to_string())
            })
            .await
        });
        let mut observed = Vec::new();
        while observed.len() < frame.len() {
            observed.extend(received.recv_timeout(Duration::from_secs(2)).unwrap());
        }
        assert_eq!(observed, frame);
        task.abort();
        server.join().unwrap();
    }

    #[test]
    fn a_late_close_cannot_cancel_the_replacement() {
        let stream = ConversationStream::default();
        {
            let mut active = stream.0.lock().unwrap();
            active.generation = 2;
            active.task = Some(tauri::async_runtime::spawn(std::future::pending::<()>()));
        }
        stream.stop(Some(1));
        assert!(stream.0.lock().unwrap().task.is_some());
        stream.stop(Some(2));
        assert!(stream.0.lock().unwrap().task.is_none());
    }
}
