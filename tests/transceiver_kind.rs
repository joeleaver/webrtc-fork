//! `RtpTransceiver::kind` names the kind of a transceiver that has sent and received nothing
//! (rinch #3276).
//!
//! A transceiver a remote offer made has no sender track (none was added) and no receiver yet
//! (the receiver here is filled in when the first media arrives), so neither can say whether it
//! is audio or video. An application that lists transceivers needs the kind before then, to add
//! a track of the right kind to it, for one.
use std::sync::Arc;

use rtc::peer_connection::configuration::media_engine::MediaEngine;
use rtc::rtp_transceiver::rtp_sender::RtpCodecKind;
use rtc::rtp_transceiver::{RTCRtpTransceiverDirection, RTCRtpTransceiverInit};
use webrtc::peer_connection::{PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler};

mod common;
use common::block_on;

struct NoopHandler;

#[async_trait::async_trait]
impl PeerConnectionEventHandler for NoopHandler {}

async fn build() -> impl PeerConnection {
    let mut media_engine = MediaEngine::default();
    media_engine
        .register_default_codecs()
        .expect("register default codecs");
    PeerConnectionBuilder::new()
        .with_media_engine(media_engine)
        .with_handler(Arc::new(NoopHandler))
        .with_udp_addrs(vec!["127.0.0.1:0".to_string()])
        .build()
        .await
        .expect("build peer connection")
}

#[test]
fn a_transceiver_made_by_a_remote_offer_knows_its_kind() {
    block_on(async {
        let (a, b) = (build().await, build().await);
        // A video and an audio section: a kind stuck on one default cannot pass for both.
        for kind in [RtpCodecKind::Video, RtpCodecKind::Audio] {
            a.add_transceiver_from_kind(
                kind,
                Some(RTCRtpTransceiverInit {
                    direction: RTCRtpTransceiverDirection::Recvonly,
                    streams: vec![],
                    send_encodings: vec![],
                }),
            )
            .await
            .expect("add transceiver");
        }
        let offer = a.create_offer(None).await.expect("offer");
        a.set_local_description(offer.clone())
            .await
            .expect("set local");
        b.set_remote_description(offer).await.expect("set remote");

        let made = b.get_transceivers().await;
        assert_eq!(made.len(), 2, "the offer made two transceivers");
        // By mid: `get_transceivers` has no set order, and the offer's sections are in the
        // order the offerer made them (mid 0 video, mid 1 audio).
        let mut kinds = Vec::new();
        for t in &made {
            assert!(
                t.sender().await.expect("sender").is_none()
                    && t.receiver().await.expect("receiver").is_none(),
                "nothing else on it can tell the kind"
            );
            let mid = t.mid().await.expect("mid").expect("a mid from the offer");
            kinds.push((mid, t.kind().await.expect("kind")));
        }
        kinds.sort_by(|x, y| x.0.cmp(&y.0));
        assert_eq!(
            kinds,
            [
                ("0".to_owned(), RtpCodecKind::Video),
                ("1".to_owned(), RtpCodecKind::Audio)
            ]
        );
        a.close().await.expect("close a");
        b.close().await.expect("close b");
    });
}
