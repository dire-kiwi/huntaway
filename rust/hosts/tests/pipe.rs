//! Two websockets piped (apps/server/src/hosts/pipe.test.ts): frames go both ways in order, a close's code and reason
//! are passed on, a frame into a peer's listener is cut when the pipe splits, and a reader that doesn't read slows the
//! sender rather than the pipe holding what it sent (docs/plan/08-hosts.md, To check early 2).

use futures_util::{SinkExt, StreamExt};
use huntaway_hosts::pipe::{End, Frame, PipeOptions, dial, end_of, pipe};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

/// A websocket server on loopback that hands each socket it accepts to the test.
async fn listener() -> (String, mpsc::UnboundedReceiver<End>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", l.local_addr().unwrap());
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = l.accept().await {
            let ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            if tx.send(end_of(ws)).is_err() {
                return;
            }
        }
    });
    (url, rx)
}

/// A client's socket and a host's, with a pipe between them: (client, host).
async fn piped(options: PipeOptions) -> (End, End) {
    let (hub_url, mut hub_accepted) = listener().await;
    let (host_url, mut host_accepted) = listener().await;
    let client = dial(&hub_url, &[]).await.unwrap();
    let from_client = hub_accepted.recv().await.unwrap();
    let to_host = dial(&host_url, &[]).await.unwrap();
    let host = host_accepted.recv().await.unwrap();
    tokio::spawn(pipe(from_client, to_host, options));
    (client, host)
}

#[tokio::test]
async fn frames_go_both_ways_in_order_and_a_close_is_passed_on() {
    let (mut client, mut host) = piped(PipeOptions::default()).await;
    for i in 0..200 {
        client
            .tx
            .send(Frame::Text(format!("up {i}")))
            .await
            .unwrap();
        host.tx.send(Frame::Binary(vec![i as u8; 3])).await.unwrap();
    }
    for i in 0..200 {
        assert_eq!(
            host.rx.next().await.unwrap().unwrap(),
            Frame::Text(format!("up {i}"))
        );
        assert_eq!(
            client.rx.next().await.unwrap().unwrap(),
            Frame::Binary(vec![i as u8; 3])
        );
    }
    host.tx
        .send(Frame::Close(4001, "bye".into()))
        .await
        .unwrap();
    assert_eq!(
        client.rx.next().await.unwrap().unwrap(),
        Frame::Close(4001, "bye".into())
    );
}

#[tokio::test]
async fn an_rpc_sockets_frames_into_a_peers_listener_are_cut() {
    // The pipe splits frames going into its first end, the client's here.
    let (mut client, mut host) = piped(PipeOptions { split: Some(4) }).await;
    host.tx
        .send(Frame::Text("abcdefghij".into()))
        .await
        .unwrap();
    let mut got = String::new();
    while got.len() < 10 {
        let Frame::Text(t) = client.rx.next().await.unwrap().unwrap() else {
            panic!("not text")
        };
        assert!(t.len() <= 4);
        got.push_str(&t);
    }
    assert_eq!(got, "abcdefghij");
}

#[tokio::test]
async fn a_reader_that_does_not_read_slows_the_sender() {
    let (mut client, mut host) = piped(PipeOptions::default()).await;
    const MIB: usize = 1024 * 1024;
    const TOTAL: usize = 96;
    // The client sends 96 MiB to a host that doesn't read: its sends stop being taken long before the end.
    let sender = tokio::spawn(async move {
        let (sent_tx, sent_rx) = tokio::sync::watch::channel(0usize);
        let sending = tokio::spawn(async move {
            for i in 0..TOTAL {
                client
                    .tx
                    .send(Frame::Binary(vec![i as u8; MIB]))
                    .await
                    .unwrap();
                sent_tx.send_replace(i + 1);
            }
            client
        });
        (sending, sent_rx)
    });
    let (sending, mut sent) = sender.await.unwrap();
    // Wait until the sends stall: no progress for a while is all a test can see of a pause.
    let mut last = 0;
    while let Ok(Ok(())) =
        tokio::time::timeout(std::time::Duration::from_millis(500), sent.changed()).await
    {
        last = *sent.borrow();
    }
    assert!(
        last < TOTAL / 2,
        "the pipe took {last} MiB of {TOTAL} from a sender whose reader doesn't read"
    );
    // Once the host reads, everything arrives, in order.
    for i in 0..TOTAL {
        let Frame::Binary(b) = host.rx.next().await.unwrap().unwrap() else {
            panic!("not binary")
        };
        assert_eq!((b.len(), b[0]), (MIB, i as u8));
    }
    sending.await.unwrap();
}
