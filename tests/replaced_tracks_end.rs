//! A receiver has one track at a time. When a renegotiation names another track on its section,
//! `on_track` hands that one over, and the one it replaces ends rather than waiting for the
//! connection to close.

use rtc::media_stream::MediaStreamTrack;
use rtc::rtp_transceiver::rtp_sender::{
    RTCRtpCodec, RTCRtpCodingParameters, RTCRtpEncodingParameters, RtpCodecKind,
};
use std::sync::Arc;
use std::time::Duration;

use webrtc::media_stream::track_local::TrackLocal;
use webrtc::media_stream::track_local::static_rtp::TrackLocalStaticRTP;
use webrtc::media_stream::track_remote::TrackRemote;
use webrtc::peer_connection::{
    MediaEngine, PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler,
    RTCIceGatheringState, RTCSessionDescription,
};
use webrtc::runtime::{Sender, channel};

mod common;
use common::{block_on, runtime, sleep, timeout};

const SSRC: u32 = 1234;

struct Handler {
    gathered: Sender<()>,
    tracks: Sender<Arc<dyn TrackRemote>>,
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Handler {
    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        if state == RTCIceGatheringState::Complete {
            let _ = self.gathered.try_send(());
        }
    }

    async fn on_track(&self, track: Arc<dyn TrackRemote>) {
        let _ = self.tracks.try_send(track);
    }
}

fn video() -> Arc<TrackLocalStaticRTP> {
    Arc::new(TrackLocalStaticRTP::new(MediaStreamTrack::new(
        "stream".to_owned(),
        "video-1".to_owned(),
        "video".to_owned(),
        RtpCodecKind::Video,
        vec![RTCRtpEncodingParameters {
            rtp_coding_parameters: RTCRtpCodingParameters {
                ssrc: Some(SSRC),
                ..Default::default()
            },
            codec: RTCRtpCodec {
                mime_type: "video/VP8".to_owned(),
                clock_rate: 90000,
                ..Default::default()
            },
            ..Default::default()
        }],
    )))
}

#[test]
fn a_track_that_another_replaces_ends() {
    block_on(async {
        let mut media_engine = MediaEngine::default();
        media_engine.register_default_codecs().unwrap();
        let (tracks, mut opened) = channel(8);
        let build = |gathered, tracks| {
            PeerConnectionBuilder::new()
                .with_media_engine(media_engine.clone())
                .with_handler(Arc::new(Handler { gathered, tracks }))
                .with_runtime(runtime())
                .with_udp_addrs(vec!["127.0.0.1:0".to_owned()])
                .build()
        };
        let (gathered, mut offerer_gathered) = channel(1);
        let offerer = build(gathered, tracks.clone()).await.unwrap();
        let (gathered, mut answerer_gathered) = channel(1);
        let answerer = build(gathered, tracks).await.unwrap();
        let track = video();
        offerer.add_track(track.clone()).await.unwrap();

        let mut sequence_number = 0;
        let mut previous: Option<Arc<dyn TrackRemote>> = None;
        for round in 0..3 {
            let offer = offerer.create_offer(None).await.unwrap();
            offerer.set_local_description(offer).await.unwrap();
            if round == 0 {
                timeout(Duration::from_secs(5), offerer_gathered.recv())
                    .await
                    .unwrap();
            }
            let name = format!("name-{round}");
            let sdp = offerer.local_description().await.unwrap().sdp;
            let sdp = sdp.replace(" video-1", &format!(" {name}"));
            answerer
                .set_remote_description(RTCSessionDescription::offer(sdp).unwrap())
                .await
                .unwrap();
            let answer = answerer.create_answer(None).await.unwrap();
            answerer.set_local_description(answer).await.unwrap();
            if round == 0 {
                timeout(Duration::from_secs(5), answerer_gathered.recv())
                    .await
                    .unwrap();
            }
            let answer = answerer.local_description().await.unwrap();
            offerer.set_remote_description(answer).await.unwrap();

            let mut now = None;
            for _ in 0..500 {
                sequence_number += 1;
                let mut packet = rtc::rtp::Packet::default();
                packet.header.version = 2;
                packet.header.ssrc = SSRC;
                packet.header.payload_type = 96;
                packet.header.sequence_number = sequence_number;
                packet.payload = vec![0x10; 20].into();
                let _ = track.write_rtp(packet).await;
                if let Ok(opened) = timeout(Duration::from_millis(20), opened.recv()).await {
                    now = opened;
                    break;
                }
                sleep(Duration::from_millis(1)).await;
            }
            let now = now.expect("the track opens");
            assert_eq!(now.track_id().await, name);
            if let Some(previous) = previous.replace(now) {
                let end = async { while previous.poll().await.is_some() {} };
                timeout(Duration::from_secs(5), end)
                    .await
                    .expect("the track it replaced ends");
            }
        }
        offerer.close().await.unwrap();
        answerer.close().await.unwrap();
    });
}
