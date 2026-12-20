//! The live connection against a small local gateway: it identifies, answers heartbeats,
//! passes events on, picks its session up after a drop and stops when the token is refused.

use futures_util::{SinkExt, StreamExt};
use meme_discord::gateway::{self, Event, Fatal};
use meme_discord::Client;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Message as Ws};
use tokio_tungstenite::{accept_async, WebSocketStream};

type Socket = WebSocketStream<TcpStream>;

async fn send(ws: &mut Socket, v: Value) {
    ws.send(Ws::Text(v.to_string().into())).await.unwrap();
}

/// The next payload from the bot with this opcode (heartbeats may come in between).
async fn expect(ws: &mut Socket, op: u64) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("bot went quiet").unwrap().unwrap();
        if let Ws::Text(t) = msg {
            let v: Value = serde_json::from_str(t.as_str()).unwrap();
            if v["op"].as_u64() == Some(op) {
                return v;
            }
        }
    }
}

#[tokio::test]
async fn identifies_heartbeats_resumes_and_stops_on_a_bad_token() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let resume_url = url.clone();

    let server = tokio::spawn(async move {
        // First connection: a new session, one command, then the line drops.
        let (s, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(s).await.unwrap();
        send(&mut ws, json!({ "op": 10, "d": { "heartbeat_interval": 150 } })).await;
        let ident = expect(&mut ws, 2).await;
        assert_eq!(ident["d"]["token"], "tok");
        assert_eq!(ident["d"]["intents"], 33280);
        send(&mut ws, json!({ "op": 0, "t": "READY", "s": 1, "d": { "session_id": "s1", "resume_gateway_url": resume_url } })).await;
        send(&mut ws, json!({ "op": 0, "t": "INTERACTION_CREATE", "s": 2, "d": { "id": "i1" } })).await;
        let beat = expect(&mut ws, 1).await;
        assert_eq!(beat["d"], 2, "a heartbeat carries the last event number");
        send(&mut ws, json!({ "op": 11 })).await;
        drop(ws);

        // Second connection: the bot picks the session up where it stopped.
        let (s, _) = listener.accept().await.unwrap();
        let mut ws = accept_async(s).await.unwrap();
        send(&mut ws, json!({ "op": 10, "d": { "heartbeat_interval": 150 } })).await;
        let resume = expect(&mut ws, 6).await;
        assert_eq!(resume["d"]["session_id"], "s1");
        assert_eq!(resume["d"]["seq"], 2);
        send(&mut ws, json!({ "op": 0, "t": "RESUMED", "s": 3, "d": {} })).await;
        send(&mut ws, json!({ "op": 0, "t": "MESSAGE_CREATE", "s": 4, "d": { "channel_id": "c1", "author": { "id": "u1" } } })).await;
        // Discord refuses the token: the bot must give up, not hammer the gateway.
        ws.close(Some(CloseFrame { code: CloseCode::from(4004), reason: "".into() })).await.unwrap();
        while let Some(Ok(_)) = ws.next().await {}
    });

    let client = Client::with_base("tok", "http://127.0.0.1:9").unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let intents = gateway::INTENT_GUILD_MESSAGES | gateway::INTENT_MESSAGE_CONTENT;
    let fatal = tokio::time::timeout(Duration::from_secs(15), gateway::run(&client, &url, intents, tx)).await.expect("gateway kept running");
    assert_eq!(fatal, Fatal::Unauthorized);
    server.await.unwrap();

    let mut seen = Vec::new();
    while let Ok(e) = rx.try_recv() {
        seen.push(match e {
            Event::Ready => "ready".to_string(),
            Event::Reconnecting(_) => "reconnecting".to_string(),
            Event::Interaction(v) => format!("interaction {}", v["id"].as_str().unwrap()),
            Event::Message { channel_id, from_bot } => format!("message {channel_id} {from_bot}"),
        });
    }
    assert_eq!(seen, ["ready", "interaction i1", "reconnecting", "ready", "message c1 false"]);
}

/// Against the real Discord (run with `--ignored`): the secure connection comes up and a
/// made-up token is refused for good, without retrying.
#[tokio::test]
#[ignore]
async fn real_gateway_refuses_a_made_up_token() {
    let client = Client::with_base("not-a-real-token", "http://127.0.0.1:9").unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let fatal = tokio::time::timeout(Duration::from_secs(30), gateway::run(&client, "wss://gateway.discord.gg", 0, tx)).await.expect("no answer from Discord");
    assert_eq!(fatal, Fatal::Unauthorized);
}
