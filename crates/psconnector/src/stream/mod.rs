//! Takion stream (UDP 9296).
//!
//! **Only this task writes to the socket.** Button and stick commands arrive over a channel and are sent
//! in order. In pyremoteplay the stick thread and button calls shared key_pos without a lock, so concurrent
//! sends could make the PS5 decrypt garbage (e.g. a PS button press nobody made).

use std::time::Duration;

use crate::error::{Error, Result};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use log::{debug, info, warn};
use prost::Message;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, MissedTickBehavior, interval, sleep_until};

use crate::VideoCodec;
use crate::audio::{self, AudioConfig, AudioMsg, AudioTx, Reorder};
use crate::controller::{Button, EventHistory, Sticks};
use crate::crypto::gkcrypt::{Ecdh, StreamCipher};
use crate::crypto::rpcrypt::SessionCipher;
use crate::net::proto::{self, PayloadType, TakionMessage};
use crate::net::takion::{self, chunk, header};
use crate::video::{self, Assembled, Assembler};

mod diagnostics;
mod stats;

use diagnostics::{XorShift, damage, damage_rate, drop_rate, dump_unit, skew_keystream_now};
use stats::{ArrivalStats, InputStats};

pub const PORT: u16 = 9296;
const TAG_LOCAL: u32 = 1;
const DATA_ACK_LENGTH: usize = 29;
/// The stick state is re-sent at this interval even when unchanged (as chiaki does).
const STATE_INTERVAL: Duration = Duration::from_millis(200);
/// UDP receive buffer for the stream (the macOS default is about 0.8 MB)
const RECV_BUFFER: usize = 4 << 20;
const CONGESTION_INTERVAL: Duration = Duration::from_millis(500);
/// Delay before re-sending a button event packet unchanged. Guards against losing the last event
/// (usually a release).
const EVENT_RESEND: Duration = Duration::from_millis(30);
/// A discontinuity this long can leave an inter-frame decoder returning a concealed old picture even when
/// subsequent decode callbacks succeed. Ask the encoder for an independent picture after one.
const VIDEO_RESYNC_GAP: Duration = Duration::from_millis(250);

fn video_gap_needs_resync(gap: Duration) -> bool {
    gap >= VIDEO_RESYNC_GAP
}

#[derive(Clone, Debug)]
pub struct StreamConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

impl Default for StreamConfig {
    /// 720p at 60 fps (enough for screen checks, cheap to decode)
    fn default() -> Self {
        Self { width: 1280, height: 720, fps: 60, bitrate_kbps: 10000 }
    }
}

impl StreamConfig {
    /// When video is not needed: the lowest quality
    pub fn minimal() -> Self {
        Self { width: 640, height: 360, fps: 30, bitrate_kbps: 2000 }
    }
}

/// Where decoded-to-be video and audio go (None = not wanted)
pub(crate) struct Outputs {
    pub video: Option<(crate::video::decode::UnitTx, crate::video::decode::KeyRequest)>,
    pub audio: Option<AudioTx>,
    pub video_codec: VideoCodec,
    /// rumble, trigger effects and light bar colour from the console
    pub pad: tokio::sync::broadcast::Sender<crate::controller::PadFeedback>,
    /// DualSense haptics: 16-bit stereo PCM at 3000 Hz, a chunk per unit
    pub haptics: std::sync::mpsc::SyncSender<Vec<i16>>,
}

/// Haptic units arrive like audio (with copies of the previous ones for loss); each new one goes out once.
struct HapticsState {
    tx: std::sync::mpsc::SyncSender<Vec<i16>>,
    /// the newest frame passed on, and when the packet with it came
    last: Option<u16>,
    arrived: Option<Instant>,
    // since the last report in the log: frames passed on, those that were copies, jumps in the frame numbers
    // and the frames they left out, frames in order that came late, the longest such wait, and frames the
    // listener had no room for
    units: u32,
    copies: u32,
    jumps: u32,
    missing: u32,
    late: u32,
    max_gap: Duration,
    refused: u32,
    since: Instant,
    /// The newest audio frame (10 ms each, sent without pauses, so it is the console's clock), and what it
    /// was when the last haptics frame came
    audio_frame: Option<u16>,
    audio_at_last: Option<u16>,
    /// Frames in order by how long after the one before they came (arrival, bounds in GAP_MS), those the
    /// console sent right after the one before and those it sent after a pause (by its audio clock)
    gaps_sent_on: [u32; GAP_MS.len() + 1],
    gaps_paused: [u32; GAP_MS.len() + 1],
}

/// Upper bounds of the haptics gap counts, ms.
const GAP_MS: [u128; 6] = [5, 15, 20, 25, 30, 60];

impl HapticsState {
    fn new(tx: std::sync::mpsc::SyncSender<Vec<i16>>) -> Self {
        Self {
            tx,
            last: None,
            arrived: None,
            units: 0,
            copies: 0,
            jumps: 0,
            missing: 0,
            late: 0,
            max_gap: Duration::ZERO,
            refused: 0,
            since: Instant::now(),
            audio_frame: None,
            audio_at_last: None,
            gaps_sent_on: Default::default(),
            gaps_paused: Default::default(),
        }
    }
}

/// The units of a haptics packet to pass on, oldest first, as (frame, unit in the packet, is a copy): the
/// `fec` copies of the frames before `frame` (they follow the `src` new ones in the packet) fill what was
/// lost, and whatever was passed on already, or is older, is left out. Frame numbers wrap around.
fn haptic_units(last: Option<u16>, frame: u16, src: u8, fec: u8) -> Vec<(u16, usize, bool)> {
    let (src, fec) = (u16::from(src), u16::from(fec));
    let copies = (0..fec).map(|i| (frame.wrapping_sub(fec).wrapping_add(i), usize::from(src + i), true));
    let new = (0..src).map(|i| (frame.wrapping_add(i), usize::from(i), false));
    copies
        .chain(new)
        .filter(|&(f, _, copy)| match last {
            Some(l) => f.wrapping_sub(l).wrapping_sub(1) < 0x8000,
            // the first packet: nothing was lost yet
            None => !copy,
        })
        .collect()
}

struct AudioState {
    tx: AudioTx,
    reorder: Reorder,
    /// Frames lost (filled by concealment) and received since the last report
    lost: u32,
    frames: u32,
    since: Instant,
    /// Longest wait between two audio packets since the last report
    last_packet: Option<Instant>,
    max_gap: Duration,
}

struct VideoState {
    rng: XorShift,
    tx: crate::video::decode::UnitTx,
    /// Set by the decoder when it needs a key frame to recover
    need_key: crate::video::decode::KeyRequest,
    assembler: Option<Assembler>,
    last_corrupt: Option<Instant>,
    /// When an IDR request was last sent
    last_idr: Option<Instant>,
    arrival: ArrivalStats,
}

#[derive(Debug)]
pub enum Cmd {
    Button {
        button: Button,
        pressed: bool,
        queued_at: std::time::Instant,
    },
    Stick {
        right: bool,
        x: f32,
        y: f32,
        queued_at: std::time::Instant,
    },
    Touch {
        id: u8,
        down: bool,
        x: u16,
        y: u16,
    },
    /// How far L2 (`right` false) or R2 is pulled, 0-255
    Trigger {
        right: bool,
        value: u8,
    },
    /// The pad's motion sensors
    Motion(crate::controller::Motion),
    Stop,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Connecting,
    Ready,
    Closed(String),
}

fn launch_spec(cfg: &StreamConfig, handshake_key: &[u8; 16], codec: VideoCodec) -> String {
    let (video_codec, dynamic_range) = codec.launch_values();
    format!(
        concat!(
            r#"{{"sessionId":"sessionId4321","streamResolutions":[{{"resolution":{{"width":{},"height":{}}},"maxFps":{},"score":10}}],"#,
            r#""network":{{"bwKbpsSent":{},"bwLoss":0.001000,"mtu":1454,"rtt":1,"ports":[53,2053]}},"slotId":1,"#,
            r#""appSpecification":{{"minFps":30,"minBandwidth":0,"extTitleId":"ps3","version":1,"timeLimit":1,"startTimeout":100,"afkTimeout":100,"afkTimeoutDisconnect":100}},"#,
            r#""konan":{{"ps3AccessToken":"accessToken","ps3RefreshToken":"refreshToken"}},"#,
            r#""requestGameSpecification":{{"model":"bravia_tv","platform":"android","audioChannels":"5.1","language":"sp","acceptButton":"X","connectedControllers":["xinput","ds3","ds4"],"yuvCoefficient":"bt709","videoEncoderProfile":"hw4.1","audioEncoderProfile":"audio1","adaptiveStreamMode":"resize"}},"#,
            r#""userProfile":{{"onlineId":"psnId","npId":"npId","region":"US","languagesUsed":["en","jp"]}},"#,
            r#""videoCodec":"{}","dynamicRange":"{}","handshakeKey":"{}"}}"#,
        ),
        cfg.width,
        cfg.height,
        cfg.fps,
        cfg.bitrate_kbps,
        video_codec,
        dynamic_range,
        B64.encode(handshake_key),
    )
}

struct Stream {
    sock: UdpSocket,
    tsn: u32,
    tag_remote: u32,
    cipher: Option<StreamCipher>,
    ecdh: Ecdh,
    events: EventHistory,
    state_seq: u16,
    sticks: Sticks,
    av_received: u16,
    phase: watch::Sender<Phase>,
    video: Option<VideoState>,
    audio: Option<AudioState>,
    pad: tokio::sync::broadcast::Sender<crate::controller::PadFeedback>,
    haptics: HapticsState,
}

impl Stream {
    async fn send(&self, pkt: &[u8]) {
        if let Err(e) = self.sock.send(pkt).await {
            warn!("UDP send failed: {e}");
        }
    }

    async fn control(&mut self, chunk_type: u8, payload: &[u8], advance_by: usize) {
        let pkt = takion::control(chunk_type, 0, self.tag_remote, payload, self.cipher.as_mut(), advance_by);
        self.send(&pkt).await;
    }

    async fn send_data(&mut self, data: &[u8], channel: u16, proto: bool) {
        if self.cipher.is_some() {
            self.tsn += 1;
        }
        let payload = takion::data_payload(self.tsn, channel, data);
        let advance_by = if proto { data.len() } else { 0 };
        let pkt = takion::control(chunk::DATA, 1, self.tag_remote, &payload, self.cipher.as_mut(), advance_by);
        self.send(&pkt).await;
    }

    /// After our Disconnect is confirmed the console sends its own ("Client Shutdown", about 0.3-1 s later).
    /// Waits for it (at most 1.5 s) and does not answer it: in a capture of the official app the console's
    /// Disconnect came 0.87 s after ours was confirmed, the app sent nothing more on the stream, and the
    /// console did not send it again. Other messages still in flight are acknowledged, or the console resends
    /// them every 200 ms until it gives up (seen in a capture of ours).
    async fn wait_console_disconnect(&mut self, buf: &mut [u8]) {
        let end = Instant::now() + Duration::from_millis(1500);
        while let Ok(Ok(n)) = tokio::time::timeout_at(end, self.sock.recv(buf)).await {
            let Some(ctl) = takion::parse_control(&buf[..n]) else { continue };
            if ctl.chunk_type != chunk::DATA {
                continue;
            }
            let Some((tsn, _, data)) = takion::parse_data(ctl.payload) else { continue };
            let disconnect = TakionMessage::decode(data).is_ok_and(|m| m.r#type == PayloadType::Disconnect as i32);
            if !disconnect {
                self.control(chunk::DATA_ACK, &takion::data_ack_payload(tsn), DATA_ACK_LENGTH).await;
                continue;
            }
            log::info!("console sent its Disconnect");
            return;
        }
    }

    /// Tells the console the session is over and waits (briefly) until it confirms. A Disconnect that
    /// goes missing leaves the console holding the session, and the next connection is refused with
    /// "another Remote Play session is connected" until the console times it out, which took minutes.
    async fn disconnect(&mut self, buf: &mut [u8]) {
        const TRIES: u32 = 5;
        const WAIT: Duration = Duration::from_millis(200);
        let data = proto::disconnect();
        if self.cipher.is_some() {
            self.tsn += 1;
        }
        let tsn = self.tsn;
        let started = Instant::now();
        for attempt in 1..=TRIES {
            // the same chunk (same TSN) each time: a repeat is a duplicate to the console, not a new message
            let payload = takion::data_payload(tsn, 1, &data);
            let pkt = takion::control(chunk::DATA, 1, self.tag_remote, &payload, self.cipher.as_mut(), 0);
            self.send(&pkt).await;
            let deadline = Instant::now() + WAIT;
            while let Ok(Ok(n)) = tokio::time::timeout_at(deadline, self.sock.recv(buf)).await {
                let Some(ctl) = takion::parse_control(&buf[..n]) else { continue };
                if ctl.chunk_type == chunk::DATA_ACK && ctl.payload.get(..4) == Some(&tsn.to_be_bytes()[..]) {
                    log::info!(
                        "console confirmed the disconnect after {} ms (attempt {attempt})",
                        started.elapsed().as_millis()
                    );
                    self.wait_console_disconnect(buf).await;
                    return;
                }
            }
        }
        warn!("console did not confirm the disconnect ({TRIES} tries); the next connection may wait for it");
    }

    async fn send_state(&mut self) {
        let Some(c) = self.cipher.as_mut() else { return };
        let pkt = takion::feedback(header::FEEDBACK_STATE, self.state_seq, &self.sticks.state_data(), c);
        self.state_seq = self.state_seq.wrapping_add(1);
        self.send(&pkt).await;
    }

    /// Sends a button event and returns the packet so it can be re-sent once.
    async fn send_event(&mut self, button: Button, pressed: bool) -> Option<Vec<u8>> {
        self.cipher.as_ref()?;
        let data = self.events.push(button, pressed);
        self.send_history(data).await
    }

    /// Sends a touch event (5 bytes) in the same event history as the buttons.
    async fn send_touch(&mut self, id: u8, down: bool, x: u16, y: u16) -> Option<Vec<u8>> {
        self.cipher.as_ref()?;
        let data = self.events.push_raw(crate::controller::touch_event(id, down, x, y).to_vec());
        self.send_history(data).await
    }

    /// Sends how far a trigger is pulled, in the same event history as the buttons.
    async fn send_trigger(&mut self, right: bool, value: u8) -> Option<Vec<u8>> {
        self.cipher.as_ref()?;
        let data = self.events.push_raw(crate::controller::trigger_event(right, value).to_vec());
        self.send_history(data).await
    }

    async fn send_history(&mut self, data: Vec<u8>) -> Option<Vec<u8>> {
        let c = self.cipher.as_mut()?;
        let pkt = takion::feedback(header::FEEDBACK_EVENT, self.events.sequence, &data, c);
        self.events.sequence = self.events.sequence.wrapping_add(1);
        self.send(&pkt).await;
        Some(pkt)
    }

    /// Handles a received protobuf message. Returns false to end the stream.
    async fn handle_proto(&mut self, data: &[u8]) -> Result<bool> {
        let msg = match TakionMessage::decode(data) {
            Ok(m) => m,
            Err(e) => {
                debug!("cannot decode protobuf: {e}");
                return Ok(true);
            }
        };
        match PayloadType::try_from(msg.r#type) {
            Ok(PayloadType::Bang) if self.cipher.is_none() => {
                let bang = msg.bang_payload.unwrap_or_default();
                if bang.version_accepted != Some(true) {
                    return Err(Error::Rejected("client version not accepted".into()));
                }
                if bang.encrypted_key_accepted != Some(true) {
                    return Err(Error::Rejected("encrypted key not accepted".into()));
                }
                let secret = self
                    .ecdh
                    .shared_secret(&bang.ecdh_pub_key.unwrap_or_default(), &bang.ecdh_sig.unwrap_or_default())?;
                self.cipher = Some(StreamCipher::new(&secret, &self.ecdh.handshake_key));
                info!("stream ready (key exchange done)");
                let _ = self.phase.send(Phase::Ready);
            }
            Ok(PayloadType::StreamInfo) => {
                debug!("got STREAMINFO → ACK");
                if let Some(a) = &self.audio {
                    let cfg = msg
                        .stream_info_payload
                        .as_ref()
                        .and_then(|i| i.audio_header.as_deref())
                        .and_then(AudioConfig::parse);
                    match cfg {
                        Some(cfg) => {
                            info!("audio: {} Hz, {} channels", cfg.rate, cfg.channels);
                            let _ = a.tx.send(AudioMsg::Config(cfg));
                        }
                        None => warn!("STREAMINFO has no usable audio header"),
                    }
                }
                if let Some(v) = self.video.as_mut() {
                    let header = msg
                        .stream_info_payload
                        .and_then(|i| i.resolution.into_iter().next())
                        .and_then(|r| r.video_header)
                        .unwrap_or_default();
                    // the console sends this again when it changes the stream (resolution, after adapting to
                    // the network); frame numbers start over then, so start a fresh assembler
                    if v.assembler.is_some() {
                        info!("stream changed: new {}-byte video header", header.len());
                    } else {
                        info!("got {}-byte video header", header.len());
                    }
                    debug!(
                        "video header: {}",
                        header.iter().map(|byte| format!("{byte:02x}")).collect::<Vec<_>>().join("")
                    );
                    v.assembler = Some(Assembler::new(header));
                }
                self.send_data(&proto::simple(PayloadType::StreamInfoAck), 9, true).await;
                self.send_data(&proto::controller_connection(), 1, true).await;
            }
            Ok(PayloadType::Heartbeat) => {
                self.send_data(&proto::simple(PayloadType::Heartbeat), 1, true).await;
            }
            Ok(PayloadType::Disconnect) => {
                let reason = msg.disconnect_payload.and_then(|d| d.reason).unwrap_or_default();
                info!("console disconnected: {reason}");
                let _ = self.phase.send(Phase::Closed(format!("console disconnected: {reason}")));
                return Ok(false);
            }
            Ok(t) => debug!("received message {t:?}"),
            Err(_) => debug!("received message type {}", msg.r#type),
        }
        Ok(true)
    }

    /// Audio packet: decrypt → put frames in order → decoder.
    fn handle_audio(&mut self, pkt: &[u8]) {
        let Some(p) = audio::parse(pkt) else { return };
        if p.haptics {
            self.handle_haptics(&p);
            return;
        }
        let (Some(c), Some(a)) = (self.cipher.as_mut(), self.audio.as_mut()) else { return };
        let now = Instant::now();
        if let Some(prev) = a.last_packet {
            a.max_gap = a.max_gap.max(now - prev);
        }
        a.last_packet = Some(now);
        self.haptics.audio_frame = Some(p.frame);
        let mut data = p.data.to_vec();
        c.decrypt(p.key_pos, &mut data);
        for frame in a.reorder.push(p.frame, p.src, p.fec, p.unit_size, &data) {
            a.frames += 1;
            if frame.is_none() {
                a.lost += 1;
            }
            let _ = a.tx.send(AudioMsg::Frame(frame));
        }
        if a.since.elapsed() >= Duration::from_secs(10) {
            if a.lost > 0 || a.max_gap > Duration::from_millis(250) {
                info!(
                    "audio: {} of {} frames lost in 10 s (concealed), longest wait between packets {} ms",
                    a.lost,
                    a.frames,
                    a.max_gap.as_millis()
                );
            }
            (a.lost, a.frames, a.since, a.max_gap) = (0, 0, Instant::now(), Duration::ZERO);
        }
    }

    /// Haptics packet: decrypt, pass each new unit on as samples (nothing listening is fine).
    fn handle_haptics(&mut self, p: &audio::AudioPacket<'_>) {
        let Some(c) = self.cipher.as_mut() else { return };
        let h = &mut self.haptics;
        let mut data = p.data.to_vec();
        c.decrypt(p.key_pos, &mut data);
        let now = Instant::now();
        let mut first = true;
        for (frame, unit, copy) in haptic_units(h.last, p.frame, p.src, p.fec) {
            if let Some(last) = h.last {
                let jump = frame.wrapping_sub(last);
                if jump > 1 {
                    h.jumps += 1;
                    h.missing += u32::from(jump - 1);
                } else if first && let Some(at) = h.arrived {
                    // the next frame in order: how late it came (a frame is 10 ms)
                    let gap = now - at;
                    h.late += u32::from(gap > Duration::from_millis(30));
                    h.max_gap = h.max_gap.max(gap);
                    let slot = GAP_MS.iter().position(|&ms| gap.as_millis() < ms).unwrap_or(GAP_MS.len());
                    // audio and haptics go out side by side: up to two audio frames between is no pause
                    let sent_after = match (h.audio_frame, h.audio_at_last) {
                        (Some(now), Some(then)) => now.wrapping_sub(then),
                        _ => 0,
                    };
                    let paused = (3..0x8000).contains(&sent_after);
                    (if paused { &mut h.gaps_paused } else { &mut h.gaps_sent_on })[slot] += 1;
                }
            }
            first = false;
            h.last = Some(frame);
            h.units += 1;
            h.copies += u32::from(copy);
            let unit = &data[unit * p.unit_size..(unit + 1) * p.unit_size];
            let samples = unit.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
            if matches!(h.tx.try_send(samples), Err(std::sync::mpsc::TrySendError::Full(_))) {
                h.refused += 1;
            }
        }
        if !first {
            h.arrived = Some(now);
            h.audio_at_last = h.audio_frame;
        }
        if h.since.elapsed() >= Duration::from_secs(10) {
            if h.units > 0 {
                info!(
                    "haptics: {} frames of {} bytes in 10 s ({} from copies); {} jumps in their numbers ({} missing); \
                     {} in order but over 30 ms late (longest {} ms); {} not taken",
                    h.units,
                    p.unit_size,
                    h.copies,
                    h.jumps,
                    h.missing,
                    h.late,
                    h.max_gap.as_millis(),
                    h.refused,
                );
            }
            if h.units > 0 {
                info!(
                    "haptics: frames by wait since the one before (under {GAP_MS:?} ms, longer): sent on {:?}, after \
                     a pause of the console {:?}",
                    h.gaps_sent_on, h.gaps_paused
                );
            }
            (h.gaps_sent_on, h.gaps_paused) = Default::default();
            (h.units, h.copies, h.jumps, h.missing, h.late, h.refused) = (0, 0, 0, 0, 0, 0);
            (h.max_gap, h.since) = (Duration::ZERO, now);
        }
    }

    /// Video packet: decrypt → assemble → decoder. Requests a key frame when frames are lost.
    async fn handle_video(&mut self, pkt: &[u8]) {
        let (Some(c), Some(v)) = (self.cipher.as_mut(), self.video.as_mut()) else { return };
        let Some(asm) = v.assembler.as_mut() else { return };
        let Some(p) = video::parse(pkt) else { return };
        // diagnostics: PSCONNECTOR_DROP_VIDEO=0.02 drops that share of video units to exercise FEC recovery
        if let Some(rate) = drop_rate()
            && v.rng.next() < rate
        {
            return;
        }
        if skew_keystream_now() {
            warn!("decrypting 4 GiB off from now on (PSCONNECTOR_SKEW_KEYSTREAM)");
            c.skew(1 << 32);
        }
        let mut data = p.data.to_vec();
        c.decrypt(p.key_pos, &mut data);
        dump_unit(&p, &data);
        let mut out = Vec::new();
        asm.push(p.frame, p.unit, p.src_units(), p.total, data, &mut out);
        let mut lost = None;
        for a in out {
            match a {
                Assembled::Frame(i, mut h264) => {
                    if let Some(rate) = damage_rate()
                        && v.rng.next() < rate
                    {
                        damage(&mut h264);
                    }
                    let now = std::time::Instant::now();
                    if v.arrival.frame(now).is_some_and(video_gap_needs_resync) {
                        warn!(
                            "video paused for at least {} ms; asking for an independent frame",
                            VIDEO_RESYNC_GAP.as_millis()
                        );
                        v.need_key.ask_key_frame();
                    }
                    let _ = v.tx.send(crate::video::decode::AccessUnit { index: i, queued: now, data: h264 });
                }
                Assembled::Lost(start, end) => {
                    v.arrival.lost(start, end);
                    lost = Some((start, end));
                }
            }
        }
        // the decoder's request: damaged from a frame up to the newest one here, or no frame known
        if lost.is_none()
            && let Some(from) = v.need_key.take()
        {
            lost = Some((from.unwrap_or(p.frame), p.frame));
        }
        let corrupt = lost.filter(|_| v.last_corrupt.is_none_or(|t| t.elapsed() > Duration::from_millis(200)));
        if corrupt.is_some() {
            v.last_corrupt = Some(Instant::now());
            v.arrival.key_requested();
        }
        // the decoder has no pictures left (a fresh one after a reset): only a key frame restarts the picture
        let idr = v.need_key.take_key_frame() && v.last_idr.is_none_or(|t| t.elapsed() > Duration::from_secs(1));
        if idr {
            v.last_idr = Some(Instant::now());
            v.arrival.key_frame_requested();
        }
        if let Some((start, end)) = corrupt {
            debug!("lost frames {start}..={end} → reporting them as corrupt");
            self.send_data(&proto::corrupt(start as u32, end as u32), 2, true).await;
        }
        if idr {
            debug!("decoder has no pictures → asking for a key frame (IDR)");
            self.send_data(&proto::idr_request(), 2, true).await;
        }
    }
}

pub async fn run(
    host: String,
    session_id: String,
    launch: SessionCipher,
    cfg: StreamConfig,
    mut cmd: mpsc::UnboundedReceiver<Cmd>,
    phase: watch::Sender<Phase>,
    out: Outputs,
) -> Result<()> {
    let sock = UdpSocket::bind("0.0.0.0:0").await?;
    // video key frames arrive as bursts of hundreds of packets; a bigger receive buffer keeps the OS from
    // dropping some of them while this task is busy
    if let Err(e) = socket2::SockRef::from(&sock).set_recv_buffer_size(RECV_BUFFER) {
        debug!("cannot enlarge the UDP receive buffer: {e}");
    }
    sock.connect((host.as_str(), PORT)).await?;
    let video_codec = out.video_codec;
    let mut s = Stream {
        sock,
        tsn: 1,
        tag_remote: 0,
        cipher: None,
        ecdh: Ecdh::new(),
        events: EventHistory::new(),
        state_seq: 0,
        sticks: Sticks::default(),
        av_received: 0,
        phase,
        video: out.video.map(|(tx, need_key)| VideoState {
            rng: XorShift(0x9E37_79B9_7F4A_7C15),
            tx,
            need_key,
            assembler: None,
            last_corrupt: None,
            last_idr: None,
            arrival: ArrivalStats::default(),
        }),
        pad: out.pad,
        haptics: HapticsState::new(out.haptics),
        audio: out.audio.map(|tx| AudioState {
            tx,
            reorder: Reorder::default(),
            lost: 0,
            frames: 0,
            since: Instant::now(),
            last_packet: None,
            max_gap: Duration::ZERO,
        }),
    };
    s.control(chunk::INIT, &takion::init_payload(TAG_LOCAL, s.tsn), 0).await;

    let mut buf = vec![0u8; 2048];
    let mut state_tick = interval(STATE_INTERVAL);
    state_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut congestion_tick = interval(CONGESTION_INTERVAL);
    let mut resend: Option<(Instant, Vec<u8>)> = None;
    let far = Instant::now() + Duration::from_secs(3600 * 24);
    let started = Instant::now();
    let mut recv_errors = 0u8;
    // A non-stick command found while coalescing stick motion. Keeping it here preserves the FIFO boundary
    // between state changes and ordered button events.
    let mut pending_cmd = None;
    let mut input_stats = InputStats::default();

    loop {
        let resend_at = resend.as_ref().map(|r| r.0).unwrap_or(far);
        tokio::select! {
            r = s.sock.recv(&mut buf) => {
                let n = match r {
                    Ok(n) => {
                        recv_errors = 0;
                        n
                    }
                    Err(e) => {
                        recv_errors += 1;
                        if recv_errors >= 5 {
                            let _ = s.phase.send(Phase::Closed(format!("UDP receive failed repeatedly: {e}")));
                            return Err(e.into());
                        }
                        warn!("UDP receive error ({recv_errors}/5): {e}");
                        // Some socket errors can be returned immediately. A short delay prevents a hot loop;
                        // repeated failures terminate the session above instead of hiding a dead socket.
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        continue;
                    }
                };
                let pkt = &buf[..n];
                if let Some(t) = takion::av_type(pkt) {
                    s.av_received = s.av_received.wrapping_add(1);
                    if t == header::VIDEO {
                        let pkt = pkt.to_vec();
                        let t0 = std::time::Instant::now();
                        s.handle_video(&pkt).await;
                        if let Some(v) = s.video.as_mut() {
                            v.arrival.packet(t0.elapsed());
                            v.arrival.report();
                        }
                    } else {
                        s.handle_audio(pkt);
                    }
                    continue;
                }
                let Some(ctl) = takion::parse_control(pkt) else { continue };
                match ctl.chunk_type {
                    chunk::INIT_ACK => {
                        let Some((tag, cookie)) = takion::parse_init_ack(ctl.payload) else { continue };
                        s.tag_remote = tag;
                        let cookie = cookie.to_vec();
                        s.control(chunk::COOKIE, &cookie, 0).await;
                    }
                    chunk::COOKIE_ACK => {
                        let spec = launch_spec(&cfg, &s.ecdh.handshake_key, video_codec);
                        let mut spec = spec.into_bytes();
                        spec.push(0);
                        let ks = launch.encrypt_at(0, &vec![0u8; spec.len()]);
                        let spec_xor: Vec<u8> = spec.iter().zip(&ks).map(|(a, b)| a ^ b).collect();
                        let big = proto::big(
                            session_id.clone(),
                            B64.encode(spec_xor),
                            s.ecdh.public_key.clone(),
                            s.ecdh.public_sig.clone(),
                        );
                        s.send_data(&big, 1, false).await;
                    }
                    chunk::DATA => {
                        let Some((tsn, _channel, kind, data)) = takion::parse_data_typed(ctl.payload) else { continue };
                        let data = data.to_vec();
                        s.control(chunk::DATA_ACK, &takion::data_ack_payload(tsn), DATA_ACK_LENGTH).await;
                        if kind != takion::data_type::PROTOBUF {
                            match crate::controller::PadFeedback::parse(kind, &data) {
                                // nobody listening is fine
                                Some(f) => drop(s.pad.send(f)),
                                None => debug!("data type {kind}, {} bytes: not understood", data.len()),
                            }
                            continue;
                        }
                        match s.handle_proto(&data).await {
                            Ok(true) => {}
                            Ok(false) => return Ok(()),
                            Err(e) => {
                                let _ = s.phase.send(Phase::Closed(e.to_string()));
                                return Err(e);
                            }
                        }
                    }
                    chunk::DATA_ACK => {}
                    other => debug!("unhandled chunk {other}"),
                }
            }
            c = async {
                match pending_cmd.take() {
                    Some(c) => Some(c),
                    None => cmd.recv().await,
                }
            } => match c {
                Some(Cmd::Button { button, pressed, queued_at }) => {
                    let dequeued_at = std::time::Instant::now();
                    if let Some(pkt) = s.send_event(button, pressed).await {
                        resend = Some((Instant::now() + EVENT_RESEND, pkt));
                    } else {
                        warn!("stream not ready, ignoring button {}", button.name());
                    }
                    input_stats.button(queued_at, dequeued_at);
                    input_stats.report();
                }
                Some(Cmd::Touch { id, down, x, y }) => {
                    if let Some(pkt) = s.send_touch(id, down, x, y).await {
                        resend = Some((Instant::now() + EVENT_RESEND, pkt));
                    }
                }
                Some(Cmd::Motion(m)) => {
                    s.sticks.motion = m;
                    // the pad reports often; only the newest motion goes out
                    loop {
                        match cmd.try_recv() {
                            Ok(Cmd::Motion(m)) => s.sticks.motion = m,
                            Ok(other) => {
                                pending_cmd = Some(other);
                                break;
                            }
                            Err(mpsc::error::TryRecvError::Empty) => break,
                            Err(mpsc::error::TryRecvError::Disconnected) => {
                                pending_cmd = Some(Cmd::Stop);
                                break;
                            }
                        }
                    }
                    s.send_state().await;
                }
                Some(Cmd::Trigger { right, value }) => {
                    if let Some(pkt) = s.send_trigger(right, value).await {
                        resend = Some((Instant::now() + EVENT_RESEND, pkt));
                    }
                }
                Some(Cmd::Stick { right, x, y, queued_at }) => {
                    if right { s.sticks.right = (x, y) } else { s.sticks.left = (x, y) }
                    input_stats.stick_event(queued_at);
                    let mut latest_at = queued_at;
                    // Axis events can arrive much faster than the network task under video load. Merge only
                    // consecutive stick commands; stop at a button/Stop so their relative order is retained.
                    loop {
                        match cmd.try_recv() {
                            Ok(Cmd::Stick { right, x, y, queued_at }) => {
                                if right { s.sticks.right = (x, y) } else { s.sticks.left = (x, y) }
                                input_stats.stick_event(queued_at);
                                latest_at = queued_at;
                            }
                            Ok(other) => {
                                pending_cmd = Some(other);
                                break;
                            }
                            Err(mpsc::error::TryRecvError::Empty) => break,
                            Err(mpsc::error::TryRecvError::Disconnected) => {
                                pending_cmd = Some(Cmd::Stop);
                                break;
                            }
                        }
                    }
                    s.send_state().await;
                    input_stats.stick_packet(latest_at);
                    input_stats.report();
                }
                Some(Cmd::Stop) | None => {
                    if s.cipher.is_some() {
                        s.disconnect(&mut buf).await;
                    }
                    let _ = s.phase.send(Phase::Closed("closed by the client".into()));
                    return Ok(());
                }
            },
            _ = sleep_until(resend_at), if resend.is_some() => {
                if let Some((_, pkt)) = resend.take() {
                    s.send(&pkt).await;
                }
            }
            _ = state_tick.tick() => {
                if s.cipher.is_none() && started.elapsed() > Duration::from_secs(10) {
                    let _ = s.phase.send(Phase::Closed("stream setup timed out".into()));
                    return Err(Error::Timeout("stream setup (no reply to INIT/COOKIE/BANG)"));
                }
                s.send_state().await;
            }
            _ = congestion_tick.tick() => {
                if let Some(c) = s.cipher.as_mut() {
                    let pkt = takion::congestion(s.av_received, 0, c);
                    s.send(&pkt).await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Assembled, Assembler, VIDEO_RESYNC_GAP, haptic_units, video, video_gap_needs_resync};

    /// Incident "no picture data" (`.working/video-freeze/no-picture-data.md`, K1): the console's keystream
    /// position passes 4 GiB while its packet header carries only the low 32 bits. Runs the receive path
    /// (parse, decrypt, assemble) on packets the console would send there.
    #[test]
    fn video_still_decrypts_after_the_stream_passes_4_gib() {
        use crate::crypto::gkcrypt::StreamCipher;

        let secret = [7u8; 32];
        let handshake = [9u8; 16];
        // the console's side: encrypts with its full key position
        let console = StreamCipher::new(&secret, &handshake);
        let mut receiver = StreamCipher::new(&secret, &handshake);
        let mut asm = Assembler::new(vec![]);
        // a slice NAL (TRAIL_R) per frame, each unit prefixed by its 2-byte padding field
        let slice = |frame: u16| {
            let mut u = vec![0, 0, 0, 0, 0, 1, 0x02, 0x01];
            u.extend((0..200u16).map(|i| (i as u8) ^ (frame as u8)));
            u
        };
        let mut console_pos: u64 = (1 << 32) - 600;
        for frame in 0..4u16 {
            let plain = slice(frame);
            let mut enc = plain.clone();
            console.remote.xor(console_pos, &mut enc);
            // video header: type 2, frame index, one source unit and no FEC, key position's low 32 bits
            let mut pkt = vec![0x02, 0, frame as u8];
            pkt.extend(frame.to_be_bytes());
            pkt.extend(0u32.to_be_bytes()); // unit 0 of 1 total, 0 FEC
            pkt.extend([0; 5]);
            pkt.extend((console_pos as u32).to_be_bytes());
            pkt.extend([0; 3]);
            pkt.extend(&enc);
            console_pos += enc.len() as u64;

            let p = video::parse(&pkt).expect("video packet");
            let mut data = p.data.to_vec();
            receiver.decrypt(p.key_pos, &mut data);
            let mut out = Vec::new();
            asm.push(p.frame, p.unit, p.src_units(), p.total, data, &mut out);
            let Some(Assembled::Frame(_, unit)) = out.pop() else { panic!("frame {frame} not assembled") };
            assert_eq!(unit, plain[2..], "frame {frame} (key position {:#x})", console_pos);
        }
    }

    #[test]
    fn a_long_video_pause_requests_resynchronisation() {
        assert!(!video_gap_needs_resync(VIDEO_RESYNC_GAP - Duration::from_millis(1)));
        assert!(video_gap_needs_resync(VIDEO_RESYNC_GAP));
        assert!(video_gap_needs_resync(Duration::from_millis(409)));
    }

    #[test]
    fn haptic_copies_fill_what_was_lost() {
        // the first packet: its own frame only
        assert_eq!(haptic_units(None, 10, 1, 2), [(10, 0, false)]);
        // in order: the copies were passed on already
        assert_eq!(haptic_units(Some(10), 11, 1, 2), [(11, 0, false)]);
        // 12 and 13 lost: both are in 14's copies (after the new unit), oldest first
        assert_eq!(haptic_units(Some(11), 14, 1, 2), [(12, 1, true), (13, 2, true), (14, 0, false)]);
        // the same or an older packet again
        assert_eq!(haptic_units(Some(14), 14, 1, 2), []);
        assert_eq!(haptic_units(Some(14), 13, 1, 2), []);
        // frame numbers wrap around
        assert_eq!(haptic_units(Some(0xFFFE), 0, 1, 2), [(0xFFFF, 2, true), (0, 0, false)]);
    }
}
