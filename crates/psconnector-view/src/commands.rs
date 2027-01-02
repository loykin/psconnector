//! The command port (127.0.0.1:8650, one JSON object per line) used by macros and the MCP server.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use psconnector::Button;
use psconnector_protocol::{ButtonAction, Command, InputBench, OcrRegion, PictureChange, touch_point};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use crate::guide::{Offer, Source, Suggest};
use crate::macros::record::{self, Event};
use crate::ocr;
use crate::quality::Quality;
use crate::session::Shared;
use crate::video::{picture, presets};

pub(crate) enum Reply {
    Text(String),
    Bytes(Vec<u8>),
}

pub(crate) async fn serve(listener: TcpListener, shared: Arc<Shared>) {
    loop {
        let Ok((sock, _)) = listener.accept().await else { continue };
        let shared = shared.clone();
        tokio::spawn(async move {
            let (r, mut w) = sock.into_split();
            let mut lines = BufReader::new(r).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let out = match handle(&line, &shared).await {
                    Ok(Reply::Text(s)) => format!("{s}\n").into_bytes(),
                    Ok(Reply::Bytes(b)) => b,
                    Err(e) => format!("err {e}\n").into_bytes(),
                };
                if w.write_all(&out).await.is_err() {
                    break;
                }
            }
        });
    }
}

fn text(s: impl Into<String>) -> Result<Reply> {
    Ok(Reply::Text(s.into()))
}

fn image(width: usize, height: usize, rgb: &[u8]) -> Result<Reply> {
    let mut out = psconnector_protocol::image_header(width, height, rgb.len()).into_bytes();
    out.extend_from_slice(rgb);
    Ok(Reply::Bytes(out))
}

/// The pixels of `region` = [x, y, w, h], which is in 1280 × 720 coordinates whatever the picture's size. None when
/// nothing of it is in the picture.
pub(crate) fn part(width: usize, height: usize, rgb: &[u8], region: [u32; 4]) -> Option<(usize, usize, Vec<u8>)> {
    let [x, y, w, h] = region.map(|v| v as usize);
    let across = |v: usize| (v * width / 1280).min(width);
    let down = |v: usize| (v * height / 720).min(height);
    let (x0, x1, y0, y1) = (across(x), across(x + w), down(y), down(y + h));
    if x0 >= x1 || y0 >= y1 {
        return None;
    }
    let rows = (y0..y1).flat_map(|row| &rgb[(row * width + x0) * 3..(row * width + x1) * 3]);
    Some((x1 - x0, y1 - y0, rows.copied().collect()))
}

pub(crate) async fn handle(line: &str, sh: &Arc<Shared>) -> Result<Reply> {
    let command = Command::parse_line(line)?;
    let command_changes_guide = matches!(command, Command::GuideOpen(_));
    let c = &sh.client();
    let frame = || c.frame().ok_or_else(|| anyhow!("no frame yet"));
    match command {
        Command::Button { button, action } => match action {
            ButtonAction::Press => c.press(button),
            ButtonAction::Release => c.release(button),
            ButtonAction::Tap { hold } => c.tap(button, Duration::from_secs_f64(hold)).await,
        },
        Command::Stick { right, x, y } => c.stick(right, x, y),
        Command::Touch { id, down, x, y } => c.touch(id, down, x, y),
        Command::Swipe { from: (x0, y0), to: (x1, y1), ms } => {
            let steps = (ms / 16.0).ceil() as u32;
            let id = 0x40 | (sh.touch_ids.fetch_add(1, Ordering::Relaxed) & 0x3F) as u8;
            let at = |k: u32| {
                let f = f64::from(k) / f64::from(steps);
                touch_point(x0 + (x1 - x0) * f, y0 + (y1 - y0) * f)
            };
            for k in 0..=steps {
                let (x, y) = at(k);
                c.touch(id, true, x, y);
                tokio::time::sleep(Duration::from_secs_f64(ms / 1000.0 / f64::from(steps))).await;
            }
            let (x, y) = at(steps);
            c.touch(id, false, x, y);
        }
        Command::ReleaseAll => sh.release_all(),
        Command::Frame { region } => {
            let f = frame()?;
            let Some(region) = region else { return image(f.width, f.height, f.rgb()) };
            let (w, h, rgb) =
                part(f.width, f.height, f.rgb(), region).ok_or_else(|| anyhow!("nothing in that region"))?;
            return image(w, h, &rgb);
        }
        Command::Thumb { region } => {
            let f = frame()?;
            let region = region.unwrap_or(record::FULL);
            let rgb = tokio::task::spawn_blocking(move || record::downscale(&f, region, record::THUMB)).await?;
            let (w, h) = record::THUMB;
            return image(w, h, &rgb);
        }
        Command::Ocr { region, scale } => {
            let f = frame()?;
            let region = match region {
                OcrRegion::Pixels(r) => r,
                OcrRegion::Whole => [0, 0, f.width as u32, f.height as u32],
                OcrRegion::Fractions([x0, y0, x1, y1]) => {
                    let px = |v: f64, size: usize| (v.clamp(0.0, 1.0) * size as f64) as u32;
                    let (x0, y0, x1, y1) = (px(x0, f.width), px(y0, f.height), px(x1, f.width), px(y1, f.height));
                    [x0, y0, x1.saturating_sub(x0).max(1), y1.saturating_sub(y0).max(1)]
                }
            };
            let lines = tokio::task::spawn_blocking(move || {
                let (w, h, rgb) = ocr::crop_scale(&f, region, scale);
                ocr::read_text(&psconnector_protocol::png(w, h, &rgb, false)?).map_err(|e| anyhow!(e))
            })
            .await??;
            return text(format!("ok {}", serde_json::to_string(&lines)?));
        }
        Command::Snap(path) => {
            let f = frame()?;
            tokio::task::spawn_blocking(move || save_png(&path, f.width, f.height, f.rgb(), false)).await??;
        }
        Command::ScreenSnap(path) => {
            // Captures the composed viewport, including the GPU picture shader. `snap` and
            // `picture_snap` intentionally remain decoder-sized images for macro tooling.
            let ctx = sh.ctx.get().ok_or_else(|| anyhow!("window is not ready"))?.clone();
            let (tx, rx) = tokio::sync::oneshot::channel();
            ctx.request_screenshot(move |image| {
                let _ = tx.send(image);
            });
            let image = tokio::time::timeout(Duration::from_secs(3), rx)
                .await
                .context("window screenshot timed out")?
                .context("window screenshot was cancelled")?;
            tokio::task::spawn_blocking(move || {
                let rgba: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
                save_png(&path, image.width(), image.height(), &rgba, true)
            })
            .await??;
        }
        Command::PictureSnap(path) => {
            // Unlike `snap`, this captures the actual display adjustment. It is primarily for comparing and
            // tuning presets without pretending that the unadjusted macro/OCR frame is what the window shows.
            let f = frame()?;
            let adjustment = *sh.picture.lock().unwrap();
            tokio::task::spawn_blocking(move || {
                let mut rgb = Vec::new();
                picture::Lut::new(&adjustment).apply(f.rgb(), &mut rgb);
                save_png(&path, f.width, f.height, &rgb, false)
            })
            .await??;
        }
        Command::Play(path) => {
            if sh.playing.swap(true, Ordering::SeqCst) {
                bail!("already playing");
            }
            sh.stop_play.store(false, Ordering::SeqCst);
            let loaded = std::fs::read_to_string(&path)
                .map_err(anyhow::Error::from)
                .and_then(|t| serde_json::from_str::<Vec<Value>>(&t).map_err(anyhow::Error::from));
            match loaded {
                Ok(events) => {
                    tokio::spawn(play(events, sh.clone()));
                }
                Err(e) => {
                    sh.playing.store(false, Ordering::SeqCst);
                    bail!("cannot read the recording: {e}");
                }
            }
        }
        Command::Stop => sh.stop_play.store(true, Ordering::SeqCst),
        Command::LatencyProbe { button, back, count } => {
            if sh.playing.swap(true, Ordering::SeqCst) {
                bail!("already playing or benchmarking");
            }
            let result = latency_probe(sh, button, back, count).await;
            sh.playing.store(false, Ordering::SeqCst);
            return text(format!("ok {}", result?));
        }
        Command::InputBench(b) => {
            // Generates a small, repeatable command load so input queue latency can be measured without a
            // person moving the pad. Stick values default below the console dead zone and button events are
            // releases only.
            if sh.playing.swap(true, Ordering::SeqCst) {
                bail!("already playing or benchmarking");
            }
            sh.stop_play.store(false, Ordering::SeqCst);
            tokio::spawn(input_bench(sh.clone(), b));
            return text(format!(
                "ok input benchmark started ({:.1} s, {} ms interval, burst {})",
                b.seconds, b.interval_ms, b.burst
            ));
        }
        Command::Status => return text(if sh.playing.load(Ordering::SeqCst) { "ok playing" } else { "ok idle" }),
        Command::Osd(s) => *sh.osd.lock().unwrap() = s,
        Command::Standby => c.standby(),
        Command::Macros { reload } => {
            let mut r = sh.runner.lock().unwrap();
            if reload {
                r.reload();
            }
            return text(format!("ok {}", r.list_json()));
        }
        Command::MacroRun { name, options, at } => {
            let msg = sh.runner.lock().unwrap().run_named(&name, &options, at.as_deref()).map_err(|e| anyhow!(e))?;
            return text(format!("ok {msg}"));
        }
        Command::Quality(q) => {
            if let Some(q) = q {
                let q = Quality::parse(&q).ok_or_else(|| anyhow!("quality must be low, 720p or 1080p"))?;
                sh.set_quality(q).map_err(|e| anyhow!(e))?;
            }
            let f = c.frame();
            return text(format!(
                "ok {}",
                serde_json::json!({
                    "quality": sh.quality.lock().unwrap().name(),
                    "reconnecting": sh.reconnecting.lock().unwrap().clone(),
                    "width": f.as_ref().map(|f| f.width),
                    "height": f.as_ref().map(|f| f.height),
                })
            ));
        }
        Command::VideoCodec(Some(codec)) => {
            sh.set_video_codec(codec).map_err(|e| anyhow!(e))?;
            return text(format!("ok reconnecting {}", codec.name()));
        }
        Command::VideoCodec(None) => return text(format!("ok {}", sh.video_codec.lock().unwrap().name())),
        Command::VideoRange(range) => {
            if let Some(range) = range {
                sh.set_video_range(range);
            }
            return text(format!("ok {}", sh.video_range.lock().unwrap().name()));
        }
        Command::PictureSave(name) => {
            let name = name.trim();
            if name.is_empty() || name.eq_ignore_ascii_case("Original") {
                bail!("picture_save needs a name other than Original");
            }
            presets::save(name, *sh.picture.lock().unwrap(), *sh.video_range.lock().unwrap());
            sh.picture_base.lock().unwrap().preset = Some(name.to_string());
            return text(format!("ok saved {name}"));
        }
        Command::PictureDelete(name) => {
            let name = name.trim();
            if !presets::delete(name) {
                bail!("no saved picture preset named '{name}'");
            }
            return text(format!("ok deleted {name}"));
        }
        Command::Picture(change) => {
            match change {
                PictureChange::Values(v) => {
                    let p = sh.picture.lock().unwrap().merged(&Value::Object(v));
                    sh.set_picture(p);
                }
                PictureChange::Preset(name) => {
                    let preset = presets::all().into_iter().find(|p| p.name.eq_ignore_ascii_case(&name));
                    let p = preset.ok_or_else(|| anyhow!("no picture preset named '{name}'"))?;
                    // presets are named per game: the guide takes the name as the game
                    if p.name != presets::ORIGINAL {
                        sh.guide.lock().unwrap().set_game(&p.name, Source::Preset, 1.0);
                        repaint(sh);
                    }
                    sh.use_preset(&p);
                }
                PictureChange::Report => {}
            }
            return text(format!("ok {}", sh.picture.lock().unwrap().to_json()));
        }
        Command::Settings(changes) if changes.is_empty() => {
            let all: Vec<_> = crate::options::all(sh).iter().map(|i| i.to_json()).collect();
            return text(format!("ok {}", Value::from(all)));
        }
        Command::Settings(changes) => {
            let changed = crate::options::set(sh, &changes).map_err(|e| anyhow!(e))?;
            let reconnecting = changed.iter().any(|c| c.name.starts_with("stream."));
            return text(format!("ok {}", serde_json::json!({"changed": changed, "reconnecting": reconnecting})));
        }
        Command::ShouldStop => {
            let yes = sh.runner.lock().unwrap().should_stop();
            return text(if yes { "ok yes" } else { "ok no" });
        }
        Command::MacroStop => sh.runner.lock().unwrap().stop(),
        Command::MacroStatus { lines } => {
            return text(format!("ok {}", sh.runner.lock().unwrap().status_json(lines)));
        }
        Command::MacroRead { .. } | Command::MacroSave { .. } | Command::MacroDelete(_) | Command::MacroTest { .. } => {
            return write_macros(command, sh).await;
        }
        Command::GuideContext => return text(format!("ok {}", sh.guide.lock().unwrap().context_json())),
        Command::GuideOpen(url) => sh.guide.lock().unwrap().open_url(&url, 0.0).map_err(|e| anyhow!(e))?,
        Command::GuideSearch(words) => {
            let url = sh.guide.lock().unwrap().search(&words).map_err(|e| anyhow!(e))?;
            repaint(sh);
            return text(format!("ok {url}"));
        }
        Command::GuideDocs => {
            let names = docs(sh).await?.list();
            return text(format!("ok {}", serde_json::to_string(&names)?));
        }
        Command::GuideDocRead(name) => {
            let body = docs(sh).await?.read(&name).map_err(|e| anyhow!(e))?;
            return text(format!("ok {}", serde_json::json!({"name": name, "text": body})));
        }
        Command::GuideDocWrite { name, text: body } => return write_doc(sh, &name, &body, false).await,
        Command::GuideDocAppend { name, text: body } => return write_doc(sh, &name, &body, true).await,
        Command::GuideDocCheck { name, item, checked } => {
            let docs = docs(sh).await?;
            let on = docs.tick(&name, item, checked).map_err(|e| anyhow!(e))?;
            written(sh, &docs, &name);
            return text(if on { "ok checked" } else { "ok unchecked" });
        }
        Command::GuideBookmarks => {
            let list = sh.guide.lock().unwrap().bookmarks_json().map_err(|e| anyhow!(e))?;
            return text(format!("ok {list}"));
        }
        Command::GuideBookmarkAdd { url, title } => {
            let url = sh.guide.lock().unwrap().bookmark_add(&url, &title).map_err(|e| anyhow!(e))?;
            repaint(sh);
            return text(format!("ok kept {url}"));
        }
        Command::GuideBookmarkRemove(key) => {
            if !sh.guide.lock().unwrap().edit_bookmarks(|b| b.remove(&key)).map_err(|e| anyhow!(e))? {
                bail!("no bookmark {key}");
            }
            repaint(sh);
        }
        Command::GuideSuggestGame { name, confidence } => {
            let r = sh.guide.lock().unwrap().suggest_game(&name, confidence).map_err(|e| anyhow!(e))?;
            repaint(sh);
            return text(match r {
                Suggest::Shown(name) => format!("ok suggested {name}: the player confirms it in the guide panel"),
                Suggest::Chosen(game) => format!("ok not shown: the player chose {game}"),
                Suggest::Dismissed => "ok not shown: the player dismissed it this session".into(),
            });
        }
        Command::GuideSetPlace { place, confidence } => {
            let r = sh.guide.lock().unwrap().set_place(&place, Source::Ai, confidence);
            repaint(sh);
            return text(offer_reply(r, "the place"));
        }
    }
    if command_changes_guide {
        repaint(sh);
    }
    text("ok")
}

/// What is done with macros an AI writes. The window goes on meanwhile: a trial takes minutes.
#[cfg(feature = "ai-chat")]
async fn write_macros(command: Command, sh: &Arc<Shared>) -> Result<Reply> {
    use crate::macros::{keep::Kept, port::Desk, watch::Watches};
    let sh = sh.clone();
    let answer = tokio::task::spawn_blocking(move || {
        let game = sh.guide.lock().unwrap().profile().map(|p| p.id.clone());
        let stop = || sh.ended.load(Ordering::Acquire) || sh.leave.load(Ordering::Acquire);
        let (kept, watches) = (Kept::now(), Watches::usual());
        let desk = Desk { kept, watches, runner: &sh.runner, changed: &|r| r.reload(), game, stop: &stop };
        let answer = desk.answer(&command);
        repaint(&sh);
        answer
    });
    text(format!("ok {}", answer.await??))
}

#[cfg(not(feature = "ai-chat"))]
async fn write_macros(_: Command, _: &Arc<Shared>) -> Result<Reply> {
    bail!("this PsConnector was built without AI Chat, which these commands are part of")
}

/// The current game's documents, once they are read. The guide is not held meanwhile: the window draws it.
async fn docs(sh: &Shared) -> Result<crate::guide::docs::Docs> {
    let docs = sh.guide.lock().unwrap().docs().map_err(|e| anyhow!(e))?;
    let waiting = docs.clone();
    tokio::task::spawn_blocking(move || waiting.wait()).await?.map_err(|e| anyhow!(e))?;
    Ok(docs)
}

/// Marks a document an AI wrote, unless the player chose another game meanwhile.
fn written(sh: &Shared, docs: &crate::guide::docs::Docs, name: &str) {
    let mut g = sh.guide.lock().unwrap();
    if g.docs().is_ok_and(|now| now.place() == docs.place()) {
        g.written_by_ai(name);
    }
    drop(g);
    repaint(sh);
}

/// `guide_doc_write` / `guide_doc_append`: a document of the current game, by an AI.
async fn write_doc(sh: &Shared, name: &str, body: &str, append: bool) -> Result<Reply> {
    let docs = docs(sh).await?;
    let name = crate::guide::docs::doc_name(name).map_err(|e| anyhow!(e))?;
    if append { docs.append(&name, body) } else { docs.write(&name, body) }.map_err(|e| anyhow!(e))?;
    written(sh, &docs, &name);
    text(format!("ok {} {name}", if append { "appended to" } else { "wrote" }))
}

/// Wakes the window, so a change to the guide shows now.
fn repaint(sh: &Shared) {
    if let Some(ctx) = sh.ctx.get() {
        ctx.request_repaint();
    }
}

/// The reply to `guide_set_place`: whether it was taken.
fn offer_reply(r: Offer, what: &str) -> String {
    match r {
        Offer::Refused => format!("ok kept: the player set {what}"),
        Offer::Same => "ok same".into(),
        Offer::Changed => "ok set".into(),
    }
}

/// Plays an old-style recording: a list of [`record::Event`]s (checkpoints are ignored).
async fn play(events: Vec<Value>, sh: Arc<Shared>) {
    let c = sh.client();
    let t0 = tokio::time::Instant::now();
    let mut held: HashSet<Button> = HashSet::new();
    for (t, ev) in events.iter().filter_map(record::read_event) {
        if sh.stop_play.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep_until(t0 + Duration::from_secs_f64(t.max(0.0))).await;
        match ev {
            Event::Input(Command::Button { button, action }) => {
                if action == ButtonAction::Press {
                    c.press(button);
                    held.insert(button);
                } else {
                    c.release(button);
                    held.remove(&button);
                }
            }
            Event::Input(Command::Stick { right, x, y }) => c.stick(right, x, y),
            Event::Input(Command::Touch { id, down, x, y }) => c.touch(id, down, x, y),
            _ => {}
        }
    }
    for b in held {
        c.release(b);
    }
    c.stick(false, 0.0, 0.0);
    c.stick(true, 0.0, 0.0);
    sh.playing.store(false, Ordering::SeqCst);
}

/// Generates repeatable, normally invisible input traffic for the passive latency counters in the stream.
async fn input_bench(sh: Arc<Shared>, b: InputBench) {
    let InputBench { seconds, interval_ms, burst, amplitude } = b;
    let c = sh.client();
    let interval = Duration::from_millis(interval_ms);
    let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(seconds);
    let mut tick = 0u64;
    while tokio::time::Instant::now() < deadline && !sh.stop_play.load(Ordering::SeqCst) {
        for n in 0..burst {
            let direction = if (tick + n as u64).is_multiple_of(2) { 1.0 } else { -1.0 };
            c.stick(true, amplitude * direction, 0.0);
        }
        // A release of an already-up button exercises the ordered button path without triggering gameplay.
        if tick.is_multiple_of(10) {
            c.release(Button::Cross);
        }
        tick += 1;
        tokio::time::sleep(interval).await;
    }
    sh.release_all();
    sh.playing.store(false, Ordering::SeqCst);
    log::info!("input benchmark finished after {tick} ticks; all controls released");
}

/// Saves 8-bit RGB (or RGBA) pixels as a PNG file.
pub(crate) fn save_png(path: &str, width: usize, height: usize, pixels: &[u8], alpha: bool) -> Result<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    psconnector_protocol::write_png(file, width, height, pixels, alpha)?;
    Ok(())
}

/// Times button → first decoded frame that differs from the one before the tap, `count` times (`back` undoes
/// each tap, then the screen is left to settle). What is timed: the input reaching the console, the console
/// drawing and encoding the change, the network, and decoding here (with AI upscaling when that is on); not the
/// window's drawing, which comes after.
async fn latency_probe(
    sh: &Arc<Shared>,
    button: psconnector::Button,
    back: psconnector::Button,
    count: usize,
) -> Result<String> {
    use std::time::Instant;
    /// mean absolute difference (0..255) of two thumbnails above which the frame counts as changed
    const CHANGED: f64 = 2.0;
    let c = sh.client();
    let thumb = |f: &Arc<psconnector::Frame>| {
        let f = f.clone();
        tokio::task::spawn_blocking(move || record::downscale(&f, record::FULL, record::THUMB))
    };
    let diff =
        |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(x, y)| f64::from(x.abs_diff(*y))).sum::<f64>() / a.len() as f64;
    let mut times = Vec::new();
    let mut missed = 0;
    for _ in 0..count {
        if sh.stop_play.load(Ordering::SeqCst) {
            break;
        }
        let before = c.frame().ok_or_else(|| anyhow!("no frame yet"))?;
        let base = thumb(&before).await?;
        let t0 = Instant::now();
        c.press(button);
        let mut seen = before;
        let mut hit = None;
        while t0.elapsed() < Duration::from_millis(1500) {
            if t0.elapsed() >= Duration::from_millis(80) {
                c.release(button);
            }
            match c.frame() {
                Some(f) if !Arc::ptr_eq(&f, &seen) => {
                    let at = t0.elapsed();
                    seen = f.clone();
                    if diff(&thumb(&f).await?, &base) > CHANGED {
                        hit = Some(at);
                        break;
                    }
                }
                _ => tokio::time::sleep(Duration::from_millis(1)).await,
            }
        }
        c.release(button);
        match hit {
            Some(t) => times.push(t.as_secs_f64() * 1000.0),
            None => missed += 1,
        }
        tokio::time::sleep(Duration::from_millis(600)).await;
        c.tap(back, Duration::from_millis(80)).await;
        tokio::time::sleep(Duration::from_millis(900)).await;
    }
    times.sort_by(f64::total_cmp);
    let pick = |q: f64| times.get(((times.len() as f64 - 1.0) * q).round() as usize).copied();
    Ok(serde_json::json!({
        "samples": times.len(),
        "missed": missed,
        "min_ms": times.first(),
        "median_ms": pick(0.5),
        "p90_ms": pick(0.9),
        "max_ms": times.last(),
        "all_ms": times.iter().map(|t| (t * 10.0).round() / 10.0).collect::<Vec<_>>(),
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::part;

    #[test]
    fn a_region_means_the_same_at_every_size() {
        // each pixel says where it is
        let screen = |w: usize, h: usize| -> Vec<u8> {
            (0..h).flat_map(|y| (0..w).flat_map(move |x| [(x * 128 / w) as u8, (y * 72 / h) as u8, 0])).collect()
        };
        for (w, h) in [(640, 360), (1280, 720), (1920, 1080)] {
            let (pw, ph, rgb) = part(w, h, &screen(w, h), [320, 180, 640, 360]).unwrap();
            assert_eq!((pw, ph, rgb.len()), (w / 2, h / 2, w * h / 4 * 3));
            assert_eq!(rgb[..3], [32, 18, 0]);
            assert_eq!(rgb[rgb.len() - 3..], [95, 53, 0]);
        }
        let all = screen(1280, 720);
        assert_eq!(part(1280, 720, &all, [1200, 700, 500, 500]).unwrap().0, 80);
        assert_eq!(part(1280, 720, &all, [0, 0, u32::MAX, u32::MAX]).unwrap().2, all);
        assert!(part(1280, 720, &all, [1280, 0, 10, 10]).is_none());
        assert!(part(1280, 720, &all, [5, 5, 0, 10]).is_none());
    }
}
