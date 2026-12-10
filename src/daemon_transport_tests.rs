use super::*;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn socket_reconnect_acknowledges_replay_without_a_second_turn() {
    use tokio_tungstenite::{WebSocketStream, tungstenite::protocol::Role};
    let dir = tempfile::tempdir().unwrap();
    let cfg = Slack {
        app_token_env: "APP".into(),
        bot_token_env: "BOT".into(),
        allowed_users: vec!["U1".into()],
        allowed_channels: vec!["C1".into()],
    };
    let (tx, mut rx) = mpsc::channel(1);
    for run in 0..2 {
        let receipts =
            std::sync::Mutex::new(SlackReceipts::for_slack(dir.path(), "fixture").unwrap());
        let (a, b) = tokio::io::duplex(4096);
        let (client, mut server) = tokio::join!(
            WebSocketStream::from_raw_socket(a, Role::Client, None),
            WebSocketStream::from_raw_socket(b, Role::Server, None)
        );
        let monitor = Monitor::enabled();
        let status = monitor.channel("fixture", Channel::Slack);
        let envelopes = async {
            server
                .send(Message::Text(r#"{"type":"hello"}"#.into()))
                .await
                .unwrap();
            let envelope = format!("envelope-{run}");
            let message = json!({"type":"events_api","envelope_id":envelope,"payload":{"event_id":"Ev1","event":{"type":"app_mention","channel":"C1","user":"U1","ts":"1.0","text":"hello"}}});
            server
                .send(Message::Text(message.to_string().into()))
                .await
                .unwrap();
            let ack = server.next().await.unwrap().unwrap().into_text().unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&ack).unwrap(),
                json!({"envelope_id":envelope})
            );
            server
                .send(Message::Text(r#"{"type":"disconnect"}"#.into()))
                .await
                .unwrap();
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(
                slack_frames(client, &cfg, &receipts, &tx, &status),
                envelopes
            )
        })
        .await
        .unwrap();
        result.unwrap();
        assert_eq!(rx.try_recv().is_ok(), run == 0);
        let observed = serde_json::to_value(monitor.snapshot()).unwrap();
        assert_eq!(observed["fixture"]["slack"]["transport"], "ready");
        assert!(
            observed["fixture"]["slack"]["last_reply"].is_null(),
            "Socket handshake and ingress ACK are not reply evidence"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn polling_filters_unauthorized_updates_and_sends_one_direct_reply_after_restart() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let dir = tempfile::tempdir().unwrap();
    let mut model_calls = 0;
    let mut direct_replies = 0;
    let mut recall_replies = 0;
    for restart in [false, true] {
        let mut config: Config = toml::from_str(crate::EXAMPLE).unwrap();
        let (name, mut profile) = config.profiles.pop_first().unwrap();
        profile.api_key_env = None;
        profile.stream_replies = false;
        let provider = Provider {
            protocol: lauren::config::Protocol::OpenaiCompatible,
            base_url: base.clone(),
        };
        let settings = dir.path().join("lauren.toml");
        std::fs::write(&settings, crate::EXAMPLE).unwrap();
        if !restart {
            use crate::profile_state::fixture_note;
            fixture_note(&settings, &name).unwrap();
        }
        let cfg = Telegram {
            token_env: "FIXTURE".into(),
            allowed_users: vec![10, 11],
        };
        profile.telegram = Some(cfg.clone());
        profile.permissions.managers = vec!["telegram:10".into()];
        profile.permissions.reviewed_pins = true;
        let requester = crate::actions::Scope {
            actor: "telegram:11".into(),
            conversation: "telegram:11".into(),
            private: true,
        };
        let manager = crate::actions::Scope {
            actor: "telegram:10".into(),
            conversation: "telegram:10".into(),
            private: true,
        };
        let command = if !restart {
            let receipt = crate::actions::dispatch(
                dir.path(),
                &name,
                "/request pin pending",
                &requester,
                &profile,
            )
            .unwrap();
            format!("/approve {}", receipt.split_whitespace().nth(2).unwrap())
        } else {
            String::new()
        };
        let review_profile = profile.clone();
        let review_name = name.clone();
        let monitor = Monitor::enabled();
        let runtime = Runtime {
            name: name.clone(),
            providers: Arc::new(BTreeMap::from([(profile.provider.clone(), provider)])),
            profile,
            http: Client::builder().no_proxy().build().unwrap(),
            sessions: HashMap::new(),
            settings,
            monitor: monitor.clone(),
        };
        let receipts = crate::telegram_receipts::Receipts::open(dir.path(), 123).unwrap();
        let task = tokio::spawn(telegram_forever(
            name.clone(),
            runtime,
            cfg,
            format!("{base}/bot123:fixture"),
            receipts,
        ));
        let script = async {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                let path = line.split_whitespace().nth(1).unwrap().to_string();
                let mut size = 0;
                loop {
                    line.clear();
                    stream.read_line(&mut line).await.unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        size = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0u8; size];
                stream.read_exact(&mut body).await.unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                let response=match path.as_str() {
                    "/bot123:fixture/getUpdates" if body["offset"]==0 => {
                        let msg=|update_id,actor,text|json!({"update_id":update_id,"message":{"chat":{"type":"private","id":actor},"from":{"id":actor},"text":text}});
                        json!({"ok":true,"result":[msg(1,9,"denied"),msg(2,10,"allowed"),msg(3,10,"/recall fixture")]})
                    }
                    "/bot123:fixture/getUpdates" => {
                        assert_eq!(body["offset"],4);
                        break stream;
                    }
                    "/chat/completions" => {
                        assert!(!restart);
                        assert_eq!(body["messages"][1]["content"],"allowed");
                        model_calls+=1;
                        json!({"choices":[{"message":{"content":command}}]})
                    }
                    "/bot123:fixture/sendMessage" => {
                        assert!(!restart);
                        if body["text"] == command {
                            assert_eq!(body,telegram_payload(10,&command));
                            direct_replies+=1;
                        } else {
                            assert_eq!(body,telegram_payload(10,"[1 | fixture] fixture note"));
                            recall_replies+=1;
                        }
                        json!({"ok":true})
                    }
                    _=>panic!("unexpected fixture route"),
                }.to_string();
                let http = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                    response.len()
                );
                stream.write_all(http.as_bytes()).await.unwrap();
            }
        };
        // Keep the final long poll connected until the worker has stopped.
        // Dropping it first races the legitimate reconnect state transition.
        let pending_poll = tokio::time::timeout(Duration::from_secs(5), script)
            .await
            .unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        drop(pending_poll);
        let evidence = serde_json::to_value(monitor.snapshot()).unwrap();
        let item = &evidence[&name]["telegram"];
        assert_eq!(item["transport"], "ready");
        if restart {
            assert!(
                item["last_reply"].is_null(),
                "a replay after restart sends no reply"
            );
            assert!(
                item["last_inbound"].is_null(),
                "a replay is not new inbound activity"
            );
        } else {
            assert_eq!(item["last_reply"], "accepted");
            assert!(item["last_inbound"].is_u64());
        }
        if !restart {
            assert_eq!(
                crate::actions::dispatch(
                    dir.path(),
                    &review_name,
                    "/pins",
                    &requester,
                    &review_profile
                )
                .unwrap(),
                "No approved pins in this chat."
            );
            assert_eq!(
                crate::actions::dispatch(
                    dir.path(),
                    &review_name,
                    &command,
                    &manager,
                    &review_profile
                )
                .unwrap(),
                "Pin approved and saved."
            );
        }
    }
    assert_eq!((model_calls, direct_replies, recall_replies), (1, 1, 1));
}
