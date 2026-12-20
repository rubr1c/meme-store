//! The bot's live connection to Discord (the Gateway). Slash commands, button presses and
//! "someone posted" notices arrive here; answers go back as normal requests ([`Client`]).
//!
//! [`run`] keeps the connection up for as long as it can: it sends heartbeats, reconnects
//! after a drop and picks the old session up again (so nothing sent meanwhile is lost), and
//! only returns when Discord refuses the bot for good.

use crate::client::Client;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::protocol::Message as Ws;
use tokio_tungstenite::Connector;

/// Notices about new messages in servers.
pub const INTENT_GUILD_MESSAGES: u64 = 1 << 9;
/// What those messages hold (a switch in Discord's developer portal).
pub const INTENT_MESSAGE_CONTENT: u64 = 1 << 15;

#[derive(Debug, Clone)]
pub enum Event {
    /// Connected and listening. Sent again after every reconnect.
    Ready,
    /// The connection dropped and is being set up again.
    Reconnecting(String),
    /// A command, a request for suggestions or a button press (Discord's interaction object).
    Interaction(Value),
    /// Someone posted in a channel the bot can see.
    Message { channel_id: String, from_bot: bool },
}

/// Why the connection was given up.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Fatal {
    #[error("Discord rejected the bot token")]
    Unauthorized,
    #[error("Discord won't tell this bot about new messages (Message Content Intent is off)")]
    Intents,
    #[error("Discord closed the connection for good (code {0})")]
    Closed(u16),
    /// Nobody is listening for events any more.
    #[error("stopped")]
    Stopped,
}

struct Session {
    id: String,
    resume_url: String,
    seq: Option<u64>,
}

enum End {
    Fatal(Fatal),
    /// Connect again; `resume` picks the old session up, otherwise a new one starts.
    Retry { resume: bool, why: String },
}

fn retry(resume: bool, why: impl std::fmt::Display) -> End {
    End::Retry { resume, why: why.to_string() }
}

/// Stay connected to the gateway at `url` (from [`Client::gateway_url`]) and pass on what
/// arrives. `intents` says which notices to get; commands and buttons need none.
pub async fn run(client: &Client, url: &str, intents: u64, events: mpsc::UnboundedSender<Event>) -> Fatal {
    let mut session: Option<Session> = None;
    let mut wait = Duration::from_secs(1);
    loop {
        let target = session.as_ref().map(|s| s.resume_url.clone()).unwrap_or_else(|| url.to_string());
        let started = Instant::now();
        match connection(client.token(), &target, intents, &mut session, &events).await {
            End::Fatal(f) => return f,
            End::Retry { resume, why } => {
                if !resume {
                    session = None;
                }
                tracing::debug!("gateway: {why}; reconnecting");
                if events.send(Event::Reconnecting(why)).is_err() {
                    return Fatal::Stopped;
                }
            }
        }
        // A connection that held for a while was fine: start the waits over.
        if started.elapsed() > Duration::from_secs(60) {
            wait = Duration::from_secs(1);
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(Duration::from_secs(60));
    }
}

// ring is what the rest of the app (reqwest) uses for TLS.
#[allow(deprecated)]
fn tls() -> Connector {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Connector::Rustls(Arc::new(config))
}

/// A number from 0 to 1 that differs between runs (spreads out the first heartbeat).
fn jitter() -> f64 {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    f64::from(nanos % 1000) / 1000.0
}

/// One connection, from opening it until it ends.
async fn connection(
    token: &str,
    url: &str,
    intents: u64,
    session: &mut Option<Session>,
    events: &mpsc::UnboundedSender<Event>,
) -> End {
    let resuming = session.is_some();
    let full = format!("{}/?v=10&encoding=json", url.trim_end_matches('/'));
    let connect = tokio_tungstenite::connect_async_tls_with_config(full.as_str(), None, false, Some(tls()));
    let ws = match tokio::time::timeout(Duration::from_secs(20), connect).await {
        Ok(Ok((ws, _))) => ws,
        Ok(Err(e)) => return retry(resuming, format!("can't reach Discord: {e}")),
        Err(_) => return retry(resuming, "can't reach Discord: timed out"),
    };
    let (mut tx, mut rx) = ws.split();

    let mut seq: Option<u64> = session.as_ref().and_then(|s| s.seq);
    let mut beat_every: Option<Duration> = None;
    let mut next_beat = Instant::now() + Duration::from_secs(3600);
    // Discord answers every heartbeat; no answer by the next one means the line is dead.
    let mut answered = true;

    loop {
        tokio::select! {
            msg = rx.next() => {
                let text = match msg {
                    None => return retry(true, "connection closed"),
                    Some(Err(e)) => return retry(true, format!("connection lost: {e}")),
                    Some(Ok(Ws::Text(t))) => t,
                    Some(Ok(Ws::Close(frame))) => {
                        let code = frame.map(|f| u16::from(f.code)).unwrap_or(1006);
                        return match code {
                            4004 => End::Fatal(Fatal::Unauthorized),
                            4013 | 4014 => End::Fatal(Fatal::Intents),
                            4010..=4012 => End::Fatal(Fatal::Closed(code)),
                            // The session is over; start a new one.
                            1000 | 1001 | 4007 | 4009 => retry(false, format!("Discord closed the connection ({code})")),
                            _ => retry(true, format!("Discord closed the connection ({code})")),
                        };
                    }
                    Some(Ok(_)) => continue,
                };
                let Ok(p) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                match p["op"].as_u64() {
                    // Hello: start the heartbeat, then say who we are (or pick the session up).
                    Some(10) => {
                        let every = Duration::from_millis(p["d"]["heartbeat_interval"].as_u64().unwrap_or(41_250));
                        beat_every = Some(every);
                        next_beat = Instant::now() + every.mul_f64(jitter());
                        let hello = match session.as_ref() {
                            Some(s) => json!({ "op": 6, "d": { "token": token, "session_id": s.id, "seq": seq } }),
                            None => json!({ "op": 2, "d": {
                                "token": token,
                                "intents": intents,
                                "properties": { "os": std::env::consts::OS, "browser": "meme-store", "device": "meme-store" },
                            } }),
                        };
                        if let Err(e) = tx.send(Ws::Text(hello.to_string().into())).await {
                            return retry(resuming, format!("connection lost: {e}"));
                        }
                    }
                    Some(0) => {
                        if let Some(s) = p["s"].as_u64() {
                            seq = Some(s);
                            if let Some(sess) = session.as_mut() {
                                sess.seq = seq;
                            }
                        }
                        let d = &p["d"];
                        let event = match p["t"].as_str().unwrap_or("") {
                            "READY" => {
                                *session = Some(Session {
                                    id: d["session_id"].as_str().unwrap_or_default().to_string(),
                                    resume_url: d["resume_gateway_url"].as_str().unwrap_or(url).to_string(),
                                    seq,
                                });
                                Some(Event::Ready)
                            }
                            "RESUMED" => Some(Event::Ready),
                            "INTERACTION_CREATE" => Some(Event::Interaction(d.clone())),
                            "MESSAGE_CREATE" => Some(Event::Message {
                                channel_id: d["channel_id"].as_str().unwrap_or_default().to_string(),
                                from_bot: d["author"]["bot"].as_bool().unwrap_or(false),
                            }),
                            _ => None,
                        };
                        if let Some(e) = event {
                            if events.send(e).is_err() {
                                return End::Fatal(Fatal::Stopped);
                            }
                        }
                    }
                    // Discord wants a heartbeat right now.
                    Some(1) => {
                        answered = true;
                        next_beat = Instant::now();
                    }
                    Some(7) => return retry(true, "Discord asked to reconnect"),
                    Some(9) => {
                        let resumable = p["d"].as_bool().unwrap_or(false);
                        if !resumable {
                            // Discord asks for a short pause before a new session.
                            tokio::time::sleep(Duration::from_millis(1000 + (jitter() * 4000.0) as u64)).await;
                        }
                        return retry(resumable, "Discord ended the session");
                    }
                    Some(11) => answered = true,
                    _ => {}
                }
            }
            _ = tokio::time::sleep_until(next_beat), if beat_every.is_some() => {
                if !answered {
                    return retry(true, "Discord stopped answering");
                }
                if let Err(e) = tx.send(Ws::Text(json!({ "op": 1, "d": seq }).to_string().into())).await {
                    return retry(true, format!("connection lost: {e}"));
                }
                answered = false;
                next_beat = Instant::now() + beat_every.unwrap_or(Duration::from_secs(41));
            }
        }
    }
}
