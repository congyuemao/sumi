#![cfg_attr(
    not(windows),
    allow(unused_imports, reason = "only Windows can attach")
)]
use rmcp::{ServerHandler, ServiceExt, model::CallToolRequestParams};
use sumi_mcp::{SumiServer, attach};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn relay_preserves_bytes_and_stops_on_either_eof() {
    for close_client in [true, false] {
        let (mut client, left) = tokio::io::duplex(32);
        let (right, mut server) = tokio::io::duplex(32);
        let relay = tokio::spawn(attach::relay(left, right));
        let message = b"{\"jsonrpc\":\"2.0\"}\n";
        client.write_all(message).await.unwrap();
        let mut received = vec![0; message.len()];
        server.read_exact(&mut received).await.unwrap();
        assert_eq!(received, message);
        server.write_all(b"reply\n").await.unwrap();
        let mut answer = [0; 6];
        client.read_exact(&mut answer).await.unwrap();
        assert_eq!(&answer, b"reply\n");
        if close_client {
            drop(client);
        } else {
            drop(server);
        }
        tokio::time::timeout(std::time::Duration::from_secs(2), relay)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
}

#[cfg(windows)]
#[tokio::test]
async fn real_pipe_relay_reconnect_and_disable() {
    let namespace = format!("integration-{}", std::process::id());
    assert!(attach::connect(Some(&namespace)).is_err());
    let mut host = attach::Host::start(Some(&namespace), || {}).unwrap();
    assert!(
        attach::Host::start(Some(&namespace), || {}).is_err(),
        "one owner of endpoint"
    );
    let server = SumiServer::new();
    for _ in 0..2 {
        let ns = namespace.clone();
        let mut client_job = tokio::spawn(async move {
            let pipe = attach::connect(Some(&ns)).unwrap();
            let (client_io, relay_io) = tokio::io::duplex(64 * 1024);
            let relay = tokio::spawn(attach::relay(relay_io, pipe));
            let client = ().serve(client_io).await.unwrap();
            assert!(
                client
                    .peer_info()
                    .unwrap()
                    .instructions
                    .as_ref()
                    .unwrap()
                    .contains("ATTACHED")
            );
            let tools = client.list_all_tools().await.unwrap();
            assert!(
                tools
                    .iter()
                    .find(|t| t.name == "new_document")
                    .unwrap()
                    .description
                    .as_ref()
                    .unwrap()
                    .contains("new tab")
            );
            for name in ["window_state", "set_window_colors", "set_window_swatches"] {
                assert!(tools.iter().any(|t| t.name == name));
            }
            for name in ["scratch_paint", "preview_brush", "save_brush_preset"] {
                let tool = tools.iter().find(|t| t.name == name).unwrap();
                assert_eq!(
                    tool.input_schema["$defs"]["BrushParams"]["properties"]["base"]["type"],
                    "string",
                    "{name}"
                );
            }
            let palette = tools
                .iter()
                .find(|t| t.name == "set_window_swatches")
                .unwrap();
            let cell = &palette.input_schema["$defs"]["SwatchCell"];
            assert!(
                cell["required"]
                    .as_array()
                    .unwrap()
                    .contains(&serde_json::json!("color"))
            );
            assert!(
                cell["properties"]["color"].to_string().contains("null"),
                "{cell}"
            );
            let result = client
                .call_tool(CallToolRequestParams::new("document_info"))
                .await
                .unwrap();
            assert_ne!(result.is_error, Some(true));
            client.cancel().await.unwrap();
            relay.await.unwrap().unwrap();
        });
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                tokio::select! {
                    result = &mut client_job => { result.unwrap(); break; },
                    request = host.requests.recv() => {
                        let request = request.unwrap();
                        assert!(host.connected());
                        let result = server.call_tool(request.params, request.context).await;
                        request.reply.send(result).unwrap();
                    }
                }
            }
            while host.connected() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }
    let live_client = attach::connect(Some(&namespace)).unwrap();
    drop(host);
    assert!(
        attach::connect(Some(&namespace)).is_err(),
        "disable closes even a connected pipe"
    );
    drop(live_client);
    let _restarted = attach::Host::start(Some(&namespace), || {}).unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn several_clients_share_one_window_up_to_the_limit() {
    use std::time::Duration;
    let namespace = format!("multi-{}", std::process::id());
    let mut host = attach::Host::start(Some(&namespace), || {}).unwrap();
    let wait_for = |n: usize, host: &attach::Host| {
        let clients = host.clients();
        clients.len() == n
    };
    let mut pipes = Vec::new();
    for _ in 0..attach::MAX_CLIENTS {
        pipes.push(attach::connect_waiting(Some(&namespace)).await.unwrap());
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        while !wait_for(attach::MAX_CLIENTS, &host) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{:?}", host.clients()));
    let full = attach::connect_waiting(Some(&namespace)).await.unwrap_err();
    assert_eq!(full.raw_os_error(), Some(231), "{full}");
    // A client leaving frees its slot for the next one.
    drop(pipes.pop());
    tokio::time::timeout(Duration::from_secs(5), async {
        while !wait_for(attach::MAX_CLIENTS - 1, &host) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    pipes.truncate(1);
    let a = pipes.pop().unwrap();
    let b = attach::connect_waiting(Some(&namespace)).await.unwrap();
    // Two clients call at once; each call says which client sent it.
    let server = SumiServer::new();
    let mut calls = tokio::spawn(async move {
        let (a, b) = (().serve(a).await.unwrap(), ().serve(b).await.unwrap());
        let (ra, rb) = tokio::join!(
            a.call_tool(CallToolRequestParams::new("document_info")),
            b.call_tool(CallToolRequestParams::new("document_info"))
        );
        assert_ne!(ra.unwrap().is_error, Some(true));
        assert_ne!(rb.unwrap().is_error, Some(true));
    });
    let mut senders = Vec::new();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            tokio::select! {
                result = &mut calls => { result.unwrap(); break; },
                request = host.requests.recv() => {
                    let request = request.unwrap();
                    senders.push(request.client);
                    let result = server.call_tool(request.params, request.context).await;
                    request.reply.send(result).unwrap();
                }
            }
        }
    })
    .await
    .unwrap();
    senders.sort();
    senders.dedup();
    assert_eq!(senders.len(), 2, "{senders:?}");
}
