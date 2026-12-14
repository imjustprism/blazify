//! The connection to Soloist's local WebSocket: one thread that sends
//! commands and reports events, asleep whenever neither has anything.

use std::net::Ipv4Addr;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_io::{Async, Timer};
use async_tungstenite::tungstenite::Message;
use async_tungstenite::tungstenite::protocol::WebSocketConfig;
use futures_lite::{StreamExt, future};

use crate::SoloistError;
use crate::protocol::{self, Control, SoloistEvent};

/// Largest event frame accepted, in bytes. A queue of ten tracks with all
/// their names and covers is a few KiB.
const MAX_FRAME_BYTES: usize = 1 << 20;
/// How long connecting to Soloist's local port and the WebSocket handshake may take.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Commands that may wait for the connection before a sender is refused.
const COMMAND_QUEUE_LEN: usize = 32;

/// What the connection thread woke up for.
enum Wake {
    /// A command to send, `None` when the owner dropped the link.
    Command(Option<Control>),
    /// A frame from Soloist, `None` when Soloist closed the connection.
    Frame(Option<Result<Message, async_tungstenite::tungstenite::Error>>),
}

/// The owner's end of the connection. Dropping it closes the connection.
#[derive(Debug)]
pub(crate) struct Link {
    /// Where commands for the connection thread go.
    commands: async_channel::Sender<Control>,
}

impl Link {
    /// Connects to Soloist on the loopback `port` and starts the thread that
    /// reports every event to `on_event`, [`SoloistEvent::Closed`] last.
    ///
    /// # Errors
    ///
    /// Fails when the thread cannot start. A connection that cannot be made
    /// is reported as [`SoloistEvent::Closed`].
    pub(crate) fn open(
        port: u16,
        mut on_event: impl FnMut(SoloistEvent) + Send + 'static,
    ) -> Result<Self, SoloistError> {
        let (commands, queued) = async_channel::bounded(COMMAND_QUEUE_LEN);
        thread::Builder::new()
            .name("blazify-soloist".to_owned())
            .spawn(move || {
                if let Err(error) = async_io::block_on(converse(port, &queued, &mut on_event)) {
                    eprintln!("blazify: the connection to soloist failed: {error}");
                }
                on_event(SoloistEvent::Closed);
            })
            .map_err(SoloistError::Thread)?;
        Ok(Self { commands })
    }

    /// Queues `control` for Soloist.
    ///
    /// # Errors
    ///
    /// Fails when the connection is gone or too many commands wait.
    pub(crate) fn send(&self, control: Control) -> Result<(), SoloistError> {
        self.commands
            .try_send(control)
            .map_err(|error| match error {
                async_channel::TrySendError::Full(_) => SoloistError::QueueFull,
                async_channel::TrySendError::Closed(_) => SoloistError::NotConnected,
            })
    }
}

/// Returns the wall clock in Unix milliseconds, 0 for a clock set before 1970.
fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Runs the connection until either side ends it.
async fn converse(
    port: u16,
    commands: &async_channel::Receiver<Control>,
    on_event: &mut impl FnMut(SoloistEvent),
) -> Result<(), SoloistError> {
    let handshake = async {
        let stream = Async::<std::net::TcpStream>::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .map_err(SoloistError::Connect)?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_FRAME_BYTES))
            .max_frame_size(Some(MAX_FRAME_BYTES));
        let address = format!("ws://{}:{port}", Ipv4Addr::LOCALHOST);
        async_tungstenite::client_async_with_config(address, stream, Some(config))
            .await
            .map_err(SoloistError::Socket)
    };
    let too_late = async {
        Timer::after(HANDSHAKE_TIMEOUT).await;
        Err(SoloistError::HandshakeTimeout {
            seconds: HANDSHAKE_TIMEOUT.as_secs(),
        })
    };
    let (socket, _) = future::or(handshake, too_late).await?;
    let (mut sender, mut receiver) = socket.split();
    loop {
        let command = async { Wake::Command(commands.recv().await.ok()) };
        let frame = async { Wake::Frame(receiver.next().await) };
        match future::or(command, frame).await {
            Wake::Command(None) | Wake::Frame(None | Some(Ok(Message::Close(_)))) => return Ok(()),
            Wake::Command(Some(control)) => {
                for frame in control.frames() {
                    sender
                        .send(Message::text(frame))
                        .await
                        .map_err(SoloistError::Socket)?;
                }
            }
            Wake::Frame(Some(Err(error))) => return Err(SoloistError::Socket(error)),
            Wake::Frame(Some(Ok(Message::Text(text)))) => {
                match protocol::parse(text.as_str(), now_unix_ms()) {
                    Ok(Some(event)) => on_event(event),
                    Ok(None) => {}
                    Err(error) => eprintln!("blazify: soloist sent an unreadable event: {error}"),
                }
            }
            Wake::Frame(Some(Ok(
                Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_),
            ))) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::time::Duration;

    use blazify_model::DurationMs;

    use super::*;

    /// Longest wait for the other side in a test.
    const PATIENCE: Duration = Duration::from_secs(10);

    #[test]
    fn events_arrive_and_commands_leave_over_one_connection() {
        let listener = Async::<TcpListener>::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.get_ref().local_addr().unwrap().port();
        let (got_command, commands_seen) = mpsc::channel();
        let server = thread::spawn(move || {
            async_io::block_on(async {
                let (stream, _) = listener.accept().await.unwrap();
                let mut socket = async_tungstenite::accept_async(stream).await.unwrap();
                let hello =
                    r#"{"type":"auth_state","logged_in":true,"is_active":true,"device_name":"x"}"#;
                socket.send(Message::text(hello)).await.unwrap();
                socket.send(Message::text("not json")).await.unwrap();
                let command = socket.next().await.unwrap().unwrap();
                got_command
                    .send(command.into_text().unwrap().to_string())
                    .unwrap();
                socket.close(None).await.unwrap();
            });
        });

        let (events, seen) = mpsc::channel();
        let link = Link::open(port, move |event| events.send(event).unwrap()).unwrap();
        assert_eq!(
            seen.recv_timeout(PATIENCE).unwrap(),
            SoloistEvent::Session {
                is_logged_in: true,
                is_active: true
            }
        );
        link.send(Control::Seek(DurationMs::new(1_500))).unwrap();
        let sent: serde_json::Value =
            serde_json::from_str(&commands_seen.recv_timeout(PATIENCE).unwrap()).unwrap();
        assert_eq!(
            sent,
            serde_json::json!({ "type": "command", "command": "seek", "position_ms": 1500 })
        );
        assert_eq!(seen.recv_timeout(PATIENCE).unwrap(), SoloistEvent::Closed);
        server.join().unwrap();
    }

    #[test]
    fn a_port_nobody_listens_on_reports_closed() {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let (events, seen) = mpsc::channel();
        let _link = Link::open(port, move |event| events.send(event).unwrap()).unwrap();
        assert_eq!(seen.recv_timeout(PATIENCE).unwrap(), SoloistEvent::Closed);
    }
}
