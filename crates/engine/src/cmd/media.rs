//! Media playback (Playback tab, the media control bar, agents): play / pause / stop / seek are
//! requests the UI host carries out with its player ([`crate::UiRequest::Media`]); the host reports
//! back through [`Session::media_status`], which `media.info` returns with the probe.

use deckcraft_model::{MediaClip, MediaId, ShapeId, ShapeKind};
use serde_json::{Value, json};

use super::{CommandSpec, NO_ID_SPACE, bad, bool_param, cmd, edit_shapes, has_doc, targets};
use crate::{EngineError, MediaStatus, Result, Session, UiRequest};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "media.play", "Play", ["Playback", "Preview"], Some("Alt+P"), "{id?, from?: ms}", has_doc, play),
        cmd!(noundo "media.pause", "Pause", ["Playback", "Preview"], None, "{id?}", has_doc, pause),
        cmd!(noundo "media.toggle", "Play/Pause", [], None, "{id?}", has_doc, toggle),
        cmd!(noundo "media.stop", "Stop", ["Playback", "Preview"], None, "{id?}", has_doc, stop),
        cmd!(noundo "media.seek", "Seek", [], None, "{id?, ms}", has_doc, seek),
        cmd!(
            query "media.info",
            "Media Info",
            [],
            None,
            "{id?} → {id, name, contentType, bytes, durationMs, video, width, height, probe: {container, audio?, video?}, options, status?}",
            has_doc,
            info
        ),
        cmd!(
            "media.posterFrame",
            "Poster Frame",
            ["Video Format", "Adjust"],
            None,
            "{id?, ms?: frame time (default: current position), poster?: base64 PNG the host drew (instead of decoding)}",
            has_doc,
            poster_frame
        ),
        cmd!(noundo "media.gifPlay", "Play/Pause GIF", [], None, "{id?, play?: bool (default: toggle)} → {id, playing}", has_doc, gif_play),
        cmd!(
            query "media.undecodable",
            "Pictures to Convert",
            [],
            None,
            "{} → [{media, embedded?, name, contentType, data: base64}]: pictures this build can't decode (TIFF, WebP) and has no display copy for; `embedded` numbers an image inside a WMF/EMF drawing",
            has_doc,
            undecodable
        ),
        cmd!(
            noundo "media.setDisplay",
            "Set Display Copy",
            [],
            None,
            "{media, embedded?, data: base64 PNG or JPEG}: draw and export this copy in the picture's place (or in place of image `embedded` inside a drawing); the file keeps the original",
            has_doc,
            set_display
        ),
    ]
}

/// The media shape a command acts on: `id` / `ids` / the selection, else the only media shape on
/// the current slide.
fn target(s: &Session, p: &Value, cmd: &str) -> Result<(ShapeId, MediaClip)> {
    let st = s.doc()?;
    let media_of = |id: ShapeId| st.shape(id).and_then(|sh| if let ShapeKind::Media(m) = &sh.kind { Some((id, m.clone())) } else { None });
    let ids = targets(s, p)?;
    if let Some(found) = ids.iter().find_map(|id| media_of(*id)) {
        return Ok(found);
    }
    if !ids.is_empty() && (p.get("id").is_some() || p.get("ids").is_some()) {
        return Err(bad(cmd, "not a media shape"));
    }
    let all: Vec<(ShapeId, MediaClip)> = st.shapes().iter().filter_map(|sh| media_of(sh.id)).collect();
    match all.len() {
        1 => Ok(all.into_iter().next().ok_or_else(|| bad(cmd, "no media"))?),
        0 => Err(bad(cmd, "no audio or video on this slide")),
        _ => Err(bad(cmd, "select an audio or video, or pass `id`")),
    }
}

fn request(s: &mut Session, p: &Value, cmd: &str, action: &str, ms: Option<u64>) -> Result<Value> {
    let (shape, _) = target(s, p, cmd)?;
    s.ui_requests.push(UiRequest::Media { action: action.into(), shape, ms });
    Ok(json!({"id": shape}))
}

fn ms_param(p: &Value, key: &str) -> Option<u64> {
    p.get(key).and_then(Value::as_f64).filter(|v| v.is_finite() && *v >= 0.0).map(|v| v as u64)
}

fn play(s: &mut Session, p: &Value) -> Result<Value> {
    request(s, p, "media.play", "play", ms_param(p, "from"))
}
fn pause(s: &mut Session, p: &Value) -> Result<Value> {
    request(s, p, "media.pause", "pause", None)
}
fn toggle(s: &mut Session, p: &Value) -> Result<Value> {
    request(s, p, "media.toggle", "toggle", None)
}
fn stop(s: &mut Session, p: &Value) -> Result<Value> {
    request(s, p, "media.stop", "stop", None)
}
fn seek(s: &mut Session, p: &Value) -> Result<Value> {
    let ms = ms_param(p, "ms").ok_or_else(|| bad("media.seek", "missing `ms`"))?;
    request(s, p, "media.seek", "seek", Some(ms))
}

pub(crate) fn probe_json(info: &deckcraft_media::MediaInfo) -> Value {
    json!({
        "container": info.container,
        "durationMs": info.duration_ms,
        "playable": info.playable(),
        "audio": info.audio.as_ref().map(|a| json!({"codec": a.codec, "sampleRate": a.sample_rate, "channels": a.channels, "decodable": a.decodable})),
        "video": info.video.as_ref().map(|v| json!({"codec": v.codec, "width": v.width, "height": v.height, "fps": (v.fps * 1000.0).round() / 1000.0, "frames": v.frames, "decodable": v.decodable})),
    })
}

fn info(s: &mut Session, p: &Value) -> Result<Value> {
    let (id, m) = target(s, p, "media.info")?;
    let st = s.doc()?;
    let item = st.doc.media(m.media).ok_or_else(|| EngineError::Other("the media data is missing".into()))?;
    let probe = deckcraft_media::probe(&item.data).map(|i| probe_json(&i)).unwrap_or_else(|e| json!({"error": e.to_string()}));
    Ok(json!({
        "id": id,
        "name": item.name,
        "contentType": item.content_type,
        "bytes": item.data.len(),
        "video": m.video,
        "durationMs": m.duration_ms,
        "width": m.width,
        "height": m.height,
        "poster": m.poster.is_some(),
        "probe": probe,
        "options": {
            "autoplay": m.autoplay, "loop": m.loop_play, "rewind": m.rewind, "acrossSlides": m.play_across_slides,
            "hide": m.hide_while_not_playing, "fullScreen": m.full_screen, "volume": m.volume,
            "trimStart": m.trim_start_ms, "trimEnd": m.trim_end_ms, "fadeIn": m.fade_in_ms, "fadeOut": m.fade_out_ms,
        },
        "status": s.media_status.get(&id),
    }))
}

/// A poster frame PNG for video bytes at `ms`.
#[cfg(feature = "video-posters")]
pub(crate) fn poster_png(bytes: &deckcraft_media::Bytes, ms: u64) -> Option<Vec<u8>> {
    match deckcraft_media::poster_png(bytes, ms as f64 / 1000.0) {
        Ok(png) => Some(png),
        Err(e) => {
            log::info!("no poster frame: {e}");
            None
        }
    }
}

/// Built without the video decoders: the host passes poster frames (`poster`).
#[cfg(not(feature = "video-posters"))]
pub(crate) fn poster_png(_bytes: &deckcraft_media::Bytes, _ms: u64) -> Option<Vec<u8>> {
    None
}

/// A poster frame the host drew itself, as base64 PNG in `poster`. `None` when absent; an error when not PNG.
pub(crate) fn host_poster(p: &Value, cmd: &str) -> Result<Option<Vec<u8>>> {
    let Some(b) = p.get("poster").and_then(Value::as_str) else { return Ok(None) };
    let png = super::base64_decode(b).ok_or_else(|| bad(cmd, "invalid base64 `poster`"))?;
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(bad(cmd, "`poster` must be a PNG"));
    }
    Ok(Some(png))
}

fn poster_frame(s: &mut Session, p: &Value) -> Result<Value> {
    let (id, m) = target(s, p, "media.posterFrame")?;
    if !m.video {
        return Err(bad("media.posterFrame", "only videos have poster frames"));
    }
    let ms = ms_param(p, "ms").or_else(|| s.media_status.get(&id).map(|st: &MediaStatus| st.position_ms)).unwrap_or(0);
    let data = s.doc()?.doc.media(m.media).map(|i| i.data.clone()).ok_or_else(|| EngineError::Other("the media data is missing".into()))?;
    let png = match host_poster(p, "media.posterFrame")? {
        Some(png) => png,
        None => poster_png(&data, ms).ok_or_else(|| EngineError::Other("no frame could be decoded there".into()))?,
    };
    let name = format!("poster{id}.png");
    let poster = s.edit(|doc, _| doc.add_media(&name, "image/png", png).ok_or_else(|| bad("media.posterFrame", NO_ID_SPACE)))?;
    edit_shapes(s, &json!({"id": id}), "media.posterFrame", |sh| {
        if let ShapeKind::Media(m) = &mut sh.kind {
            m.poster = Some(poster);
        }
        Ok(())
    })?;
    Ok(json!({"id": id, "ms": ms}))
}

/// The pictures a host should convert: those this build can't decode and has no display copy for.
fn undecodable(s: &mut Session, _p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let list: Vec<Value> = st
        .doc
        .media
        .iter()
        .flat_map(|m| {
            if craft_metafile::is_metafile(&m.data) {
                // Images inside a drawing, by their place in it (`embedded` for media.setDisplay).
                return craft_metafile::undecodable_images(&m.data)
                    .into_iter()
                    .enumerate()
                    .filter(|(_, img)| deckcraft_render::undecodable_format(img) && deckcraft_render::display_copy(img).is_none())
                    .map(|(n, img)| json!({"media": m.id, "embedded": n, "name": m.name, "contentType": image_mime(&img), "data": super::base64_encode(&img)}))
                    .collect();
            }
            if deckcraft_render::undecodable_format(&m.data) && deckcraft_render::display_copy(&m.data).is_none() {
                return vec![json!({"media": m.id, "name": m.name, "contentType": m.content_type, "data": super::base64_encode(&m.data)})];
            }
            Vec::new()
        })
        .collect();
    Ok(Value::Array(list))
}

fn image_mime(img: &[u8]) -> &'static str {
    match image::guess_format(img) {
        Ok(image::ImageFormat::Tiff) => "image/tiff",
        Ok(image::ImageFormat::WebP) => "image/webp",
        _ => "application/octet-stream",
    }
}

/// A display copy the host converted for picture `media`: drawn and exported in its place; saving keeps the original.
fn set_display(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "media.setDisplay";
    let id: MediaId = p.get("media").cloned().and_then(|v| serde_json::from_value(v).ok()).ok_or_else(|| bad(CMD, "missing `media`"))?;
    let copy = p.get("data").and_then(Value::as_str).and_then(super::base64_decode).ok_or_else(|| bad(CMD, "missing or invalid base64 `data`"))?;
    if deckcraft_render::undecodable_format(&copy) || deckcraft_render::decode_image(&copy).is_none() {
        return Err(bad(CMD, "the copy must be a picture this build decodes (PNG or JPEG)"));
    }
    let mut original = s.doc()?.doc.media(id).map(|m| m.data.clone()).ok_or_else(|| bad(CMD, "no such media"))?;
    let embedded = p.get("embedded").and_then(Value::as_u64);
    if let Some(n) = embedded {
        let n = usize::try_from(n).map_err(|_| bad(CMD, "no such embedded image"))?;
        let img = craft_metafile::undecodable_images(&original).into_iter().nth(n).ok_or_else(|| bad(CMD, "no such embedded image"))?;
        original = std::sync::Arc::new(img);
    }
    deckcraft_render::set_display_copy(&original, copy);
    Ok(match embedded {
        Some(n) => json!({"media": id, "embedded": n}),
        None => json!({"media": id}),
    })
}

/// Pause or play an animated GIF picture (`id` / `ids` / the selection, else the only one on the
/// slide). The UI host keeps its clock: a paused GIF holds its frame and resumes from it.
fn gif_play(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "media.gifPlay";
    let st = s.doc()?;
    let is_gif = |id: ShapeId| {
        let Some(ShapeKind::Picture { fill }) = st.shape(id).map(|sh| &sh.kind) else { return false };
        st.doc.media(fill.media).and_then(|m| crate::render::gif_frame(&m.data, &fill.adjust, 0.0)).is_some()
    };
    let ids = targets(s, p)?;
    let id = match ids.iter().copied().find(|id| is_gif(*id)) {
        Some(id) => id,
        None if !ids.is_empty() && (p.get("id").is_some() || p.get("ids").is_some()) => return Err(bad(cmd, "not an animated GIF")),
        None => match st.shapes().iter().map(|sh| sh.id).filter(|id| is_gif(*id)).collect::<Vec<_>>().as_slice() {
            [id] => *id,
            [] => return Err(bad(cmd, "no animated GIF on this slide")),
            _ => return Err(bad(cmd, "select an animated GIF, or pass `id`")),
        },
    };
    let play = bool_param(p, "play").unwrap_or_else(|| s.gif_paused.contains(&id));
    if play {
        s.gif_paused.remove(&id);
    } else {
        s.gif_paused.insert(id);
    }
    Ok(json!({"id": id, "playing": play}))
}

#[cfg(test)]
mod tests {
    use deckcraft_model::ShapeId;
    use serde_json::json;

    use crate::cmd::{base64_decode, base64_encode};
    use crate::{MediaStatus, Session, UiRequest};

    fn wav() -> Vec<u8> {
        let rate = 8000u32;
        let samples: Vec<i16> = (0..rate / 2).map(|i| ((i as f32 * 0.3).sin() * 3000.0) as i16).collect();
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut b = b"RIFF".to_vec();
        b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        for v in [
            16u32.to_le_bytes().to_vec(),
            1u16.to_le_bytes().to_vec(),
            1u16.to_le_bytes().to_vec(),
            rate.to_le_bytes().to_vec(),
            (rate * 2).to_le_bytes().to_vec(),
            2u16.to_le_bytes().to_vec(),
            16u16.to_le_bytes().to_vec(),
        ] {
            b.extend_from_slice(&v);
        }
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&data);
        b
    }

    #[test]
    fn insert_audio_probes_and_play_requests_reach_the_host() {
        let mut s = Session::with_new();
        let _ = s.execute("slide.new", &json!({"layout": "blank"}));
        let r = s.execute("insert.audio", &json!({"name": "tone.wav", "data": base64_encode(&wav())})).expect("insert");
        assert_eq!(r["durationMs"], 500);
        assert_eq!(r["playable"], true);
        let id = r["id"].as_u64().expect("id");
        s.ui_requests.clear();
        s.execute("media.play", &json!({"from": 100})).expect("play");
        assert_eq!(s.ui_requests, vec![UiRequest::Media { action: "play".into(), shape: ShapeId(id as u32), ms: Some(100) }]);
        s.execute("media.seek", &json!({"id": id, "ms": 250})).expect("seek");
        assert!(s.execute("media.seek", &json!({"id": id})).is_err());
        // The host reports state; media.info returns it with the probe.
        s.media_status.insert(ShapeId(id as u32), MediaStatus { state: "playing".into(), position_ms: 250, duration_ms: 500, error: None });
        let i = s.execute("media.info", &json!({})).expect("info");
        assert_eq!(i["probe"]["audio"]["sampleRate"], 8000);
        assert_eq!(i["probe"]["container"], "wav");
        assert_eq!(i["status"]["positionMs"], 250);
        assert_eq!(i["status"]["state"], "playing");
        assert!(s.execute("media.posterFrame", &json!({})).is_err(), "audio has no poster frame");
    }

    #[test]
    fn a_video_reopened_from_pptx_keeps_its_length_and_size() {
        let mut s = Session::with_new();
        let clip = include_bytes!("../../../media/tests/fixtures/clip-h264.mp4");
        s.execute("insert.video", &json!({"name": "clip.mp4", "data": base64_encode(clip)})).expect("insert");
        let before = s.execute("media.info", &json!({})).expect("info");
        assert!(before["durationMs"].as_u64().is_some_and(|ms| ms > 0));
        let saved = s.execute("file.saveBytes", &json!({"format": "pptx"})).expect("save");
        s.execute("file.openBytes", &json!({"name": "deck.pptx", "data": saved["data"]})).expect("open");
        let after = s.execute("media.info", &json!({})).expect("info");
        for key in ["durationMs", "width", "height"] {
            assert_eq!(after[key], before[key], "{key}");
        }
    }

    /// A host that draws its own poster frames (a web module built without video decoders) passes them
    /// as `poster`; the engine keeps those bytes, with or without its own decoders.
    #[test]
    fn a_poster_from_the_host_is_kept_as_given() {
        let png = |c: u8| {
            let mut out = Vec::new();
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 3, image::Rgba([c, 0, 0, 255])))
                .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                .expect("png");
            out
        };
        let poster_of = |s: &Session, id: u64| {
            let st = s.doc().expect("doc");
            let Some(deckcraft_model::ShapeKind::Media(m)) = st.shape(ShapeId(id as u32)).map(|sh| &sh.kind) else { panic!("media") };
            st.doc.media(m.poster.expect("poster")).expect("poster media").data.to_vec()
        };
        let mut s = Session::with_new();
        let clip = include_bytes!("../../../media/tests/fixtures/clip-h264.mp4");
        let first = png(10);
        let r =
            s.execute("insert.video", &json!({"name": "clip.mp4", "data": base64_encode(clip), "poster": base64_encode(&first)})).expect("insert");
        let id = r["id"].as_u64().expect("id");
        assert_eq!(poster_of(&s, id), first);
        let second = png(200);
        s.execute("media.posterFrame", &json!({"id": id, "poster": base64_encode(&second)})).expect("poster frame");
        assert_eq!(poster_of(&s, id), second);
        assert!(s.execute("media.posterFrame", &json!({"id": id, "poster": base64_encode(b"not a png")})).is_err());
    }

    /// A 2 × 2 uncompressed RGB TIFF, written by hand (the TIFF encoder may be left out of the build).
    fn tiny_tiff() -> Vec<u8> {
        let mut b = b"II*\0".to_vec();
        b.extend_from_slice(&8u32.to_le_bytes());
        let entries: [(u16, u16, u32, u32); 9] = [
            (256, 3, 1, 2),
            (257, 3, 1, 2),
            (258, 3, 3, 122),
            (259, 3, 1, 1),
            (262, 3, 1, 2),
            (273, 4, 1, 128),
            (277, 3, 1, 3),
            (278, 3, 1, 2),
            (279, 4, 1, 12),
        ];
        b.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in entries {
            b.extend_from_slice(&tag.to_le_bytes());
            b.extend_from_slice(&kind.to_le_bytes());
            b.extend_from_slice(&count.to_le_bytes());
            b.extend_from_slice(&value.to_le_bytes());
        }
        b.extend_from_slice(&0u32.to_le_bytes()); // no next IFD (ends at 122)
        for _ in 0..3 {
            b.extend_from_slice(&8u16.to_le_bytes()); // bits per sample (122..128)
        }
        b.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]); // the strip (128..140)
        b
    }

    /// Built without TIFF and WebP decoding, the engine lists such pictures for the host, draws a
    /// converted copy in their place, and still saves the original bytes.
    #[cfg(not(feature = "picture-codecs"))]
    #[test]
    fn a_picture_this_build_cant_decode_is_drawn_from_the_hosts_copy() {
        let tiff = tiny_tiff();
        let mut s = Session::with_new();
        let _ = s.execute("slide.new", &json!({"layout": "blank"}));
        // Inserted through the file path the host bypasses (it converts first), straight into the model.
        let media = s.edit(|doc, _| Ok(doc.add_media("scan.tiff", "image/tiff", tiff.clone()).expect("media"))).expect("edit");
        assert!(deckcraft_render::decode_image(&tiff).is_none());
        let list = s.execute("media.undecodable", &json!({})).expect("list");
        assert_eq!(list.as_array().map(Vec::len), Some(1));
        assert_eq!(list[0]["name"], "scan.tiff");
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 255, 255])))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("png");
        assert!(s.execute("media.setDisplay", &json!({"media": media, "data": base64_encode(b"nope")})).is_err());
        s.execute("media.setDisplay", &json!({"media": media, "data": base64_encode(&png)})).expect("set");
        assert_eq!(deckcraft_render::decode_image(&tiff).map(|i| i.dimensions()), Some((2, 2)));
        assert_eq!(s.execute("media.undecodable", &json!({})).expect("list"), json!([]));
        assert_eq!(s.doc().expect("doc").doc.media(media).expect("media").data.as_slice(), tiff.as_slice(), "the file keeps the TIFF");
    }

    /// An EMF+ drawing of 100 x 50 px whose only record draws `img` (a compressed bitmap) over all of it.
    #[cfg(not(feature = "picture-codecs"))]
    fn emf_drawing(img: &[u8]) -> Vec<u8> {
        let cat = |v: &[&[u8]]| v.concat();
        let u = |n: u32| n.to_le_bytes();
        let f = |v: [f32; 4]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let plus = |ty: u16, flags: u16, data: &[u8]| {
            cat(&[&ty.to_le_bytes(), &flags.to_le_bytes(), &u(12 + data.len() as u32), &u(data.len() as u32), data])
        };
        let object = cat(&[&u(0xDBC0_1002), &u(1), &u(2), &u(2), &u(0), &u(0), &u(1), img]);
        let draw = cat(&[&u(0), &u(2), &f([0.0, 0.0, 2.0, 2.0]), &f([0.0, 0.0, 100.0, 50.0])]);
        let mut records = cat(&[
            &plus(0x4001, 0, &cat(&[&u(0xDBC0_1002), &u(0), &u(96), &u(96)])),
            &plus(0x4008, 0x0500, &object),
            &plus(0x401A, 0, &draw),
            &plus(0x4002, 0, &[]),
        ]);
        records.resize(records.len().div_ceil(4) * 4, 0);
        let comment = cat(&[&u(70), &u(16 + records.len() as u32), &u(4 + records.len() as u32), b"EMF+", &records]);
        let eof = cat(&[&u(14), &u(20), &u(0), &u(16), &u(20)]);
        let rect = |r: [i32; 4]| r.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let total = 88 + comment.len() + eof.len();
        let header = cat(&[
            &u(1),
            &u(88),
            &rect([0, 0, 99, 49]),
            &rect([0, 0, 2646, 1323]),
            &u(0x464D_4520),
            &u(0x1_0000),
            &u(total as u32),
            &u(3),
            &[1, 0, 0, 0],
            &u(0),
            &u(0),
            &u(0),
            &u(1920),
            &u(1080),
            &u(508),
            &u(286),
        ]);
        cat(&[&header, &comment, &eof])
    }

    #[cfg(not(feature = "picture-codecs"))]
    #[test]
    fn a_tiff_inside_a_drawing_is_drawn_from_the_hosts_copy() {
        // Another pixel than the other tests' TIFF: display copies are shared by content.
        let mut tiff = tiny_tiff();
        if let Some(px) = tiff.last_mut() {
            *px = 0;
        }
        let drawing = emf_drawing(&tiff);
        let mut s = Session::with_new();
        let _ = s.execute("slide.new", &json!({"layout": "blank"}));
        let media = s.edit(|doc, _| Ok(doc.add_media("drawing.emf", "image/x-emf", drawing.clone()).expect("media"))).expect("edit");
        let opaque = |d: &[u8]| deckcraft_render::decode_image(d).map_or(0, |i| i.pixels().filter(|p| p[3] > 0).count());
        let before = opaque(&drawing);
        let list = s.execute("media.undecodable", &json!({})).expect("list");
        assert_eq!(list.as_array().map(Vec::len), Some(1));
        assert_eq!(list[0]["embedded"], 0);
        assert_eq!(list[0]["data"].as_str().and_then(base64_decode).as_deref(), Some(tiff.as_slice()));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 255, 255])))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("png");
        assert!(s.execute("media.setDisplay", &json!({"media": media, "embedded": 1, "data": base64_encode(&png)})).is_err());
        s.execute("media.setDisplay", &json!({"media": media, "embedded": 0, "data": base64_encode(&png)})).expect("set");
        assert!(opaque(&drawing) > before, "the copy fills the drawing");
        assert_eq!(s.execute("media.undecodable", &json!({})).expect("list"), json!([]));
    }

    /// With the decoders, the same TIFF needs nothing from the host.
    #[cfg(feature = "picture-codecs")]
    #[test]
    fn a_full_build_decodes_tiff_itself() {
        let tiff = tiny_tiff();
        assert_eq!(deckcraft_render::decode_image(&tiff).map(|i| i.dimensions()), Some((2, 2)));
        assert!(!deckcraft_render::undecodable_format(&tiff));
    }

    #[test]
    fn media_commands_need_media() {
        let mut s = Session::with_new();
        let _ = s.execute("slide.new", &json!({"layout": "blank"}));
        assert!(s.execute("media.play", &json!({})).is_err());
        let sh = s.execute("shape.insert", &json!({"preset": "rect", "rect": [0, 0, 10, 10]})).expect("shape");
        assert!(s.execute("media.play", &json!({"id": sh["id"]})).is_err());
    }

    #[test]
    fn gif_play_pauses_and_resumes_an_animated_gif() {
        use image::{Delay, Frame, Rgba, RgbaImage};
        let frame = |c: [u8; 4]| Frame::from_parts(RgbaImage::from_pixel(8, 8, Rgba(c)), 0, 0, Delay::from_numer_denom_ms(100, 1));
        let mut gif = Vec::new();
        image::codecs::gif::GifEncoder::new(&mut gif).encode_frames([frame([255, 0, 0, 255]), frame([0, 0, 255, 255])]).expect("gif");
        let mut s = Session::with_new();
        let _ = s.execute("slide.new", &json!({"layout": "blank"}));
        assert!(s.execute("media.gifPlay", &json!({})).is_err(), "no GIF yet");
        let r = s.execute("insert.picture", &json!({"name": "a.gif", "data": base64_encode(&gif)})).expect("insert");
        let id = ShapeId(r["id"].as_u64().expect("id") as u32);
        let r = s.execute("media.gifPlay", &json!({})).expect("toggle");
        assert_eq!(r["playing"], false);
        assert!(s.gif_paused.contains(&id));
        let r = s.execute("media.gifPlay", &json!({"id": id, "play": true})).expect("play");
        assert_eq!(r["playing"], true);
        assert!(s.gif_paused.is_empty());
        let sh = s.execute("shape.insert", &json!({"preset": "rect", "rect": [0, 0, 10, 10]})).expect("shape");
        assert!(s.execute("media.gifPlay", &json!({"id": sh["id"]})).is_err());
    }

    #[test]
    fn wma_inserts_but_reports_unplayable() {
        let mut s = Session::with_new();
        let _ = s.execute("slide.new", &json!({"layout": "blank"}));
        // A minimal ASF header object with no children.
        let mut asf = vec![];
        asf.extend_from_slice(&[0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C]);
        asf.extend_from_slice(&30u64.to_le_bytes());
        asf.extend_from_slice(&[0; 6]);
        let r = s.execute("insert.audio", &json!({"name": "song.wma", "data": base64_encode(&asf)})).expect("insert");
        assert_eq!(r["playable"], false);
        assert!(r["warning"].as_str().is_some_and(|w| w.contains("can't be played")), "{r}");
    }

    #[test]
    fn audio_only_asf_saves_as_sound() {
        let mut s = Session::with_new();
        let bytes = include_bytes!("../../../media/tests/fixtures/tone.wma");
        let r = s.execute("insert.audio", &json!({"name": "tone.asf", "data": base64_encode(bytes)})).expect("insert");
        assert_eq!(r["contentType"], "audio/x-ms-wma", "{r}");

        let saved = s.execute("file.saveBytes", &json!({"format": "pptx"})).expect("save");
        let zip = base64_decode(saved["data"].as_str().unwrap()).unwrap();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
        let names: Vec<String> = (0..z.len()).map(|i| z.by_index(i).unwrap().name().to_string()).collect();
        assert!(names.iter().any(|n| n == "ppt/media/media1.wma"), "{names:?}");
        assert!(!names.iter().any(|n| n.ends_with(".wmv")), "{names:?}");

        s.execute("file.openBytes", &json!({"name": "deck.pptx", "data": saved["data"]})).expect("open");
        let info = s.execute("media.info", &json!({})).expect("info");
        assert_eq!(info["video"], false, "{info}");
        assert!(info["durationMs"].as_u64().is_some_and(|ms| ms > 0), "{info}");
        assert_eq!(info["contentType"], "audio/x-ms-wma", "{info}");
    }

    #[test]
    fn a_video_container_inserted_as_video_stays_a_movie() {
        let mut s = Session::with_new();
        let clip = include_bytes!("../../../media/tests/fixtures/clip-h264.mp4");
        let r = s.execute("insert.video", &json!({"name": "clip.mp4", "data": base64_encode(clip)})).expect("insert");
        assert_eq!(r["contentType"], "video/mp4", "{r}");

        let saved = s.execute("file.saveBytes", &json!({"format": "pptx"})).expect("save");
        s.execute("file.openBytes", &json!({"name": "deck.pptx", "data": saved["data"]})).expect("open");
        let info = s.execute("media.info", &json!({})).expect("info");
        assert_eq!(info["video"], true, "{info}");
        assert_eq!(info["contentType"], "video/mp4", "{info}");
    }

    #[test]
    fn insert_video_still_rejects_an_audio_only_file() {
        let mut s = Session::with_new();
        let bytes = include_bytes!("../../../media/tests/fixtures/tone.wma");
        let err = s.execute("insert.video", &json!({"name": "tone.asf", "data": base64_encode(bytes)})).unwrap_err();
        assert!(err.to_string().contains("has no video"), "{err}");
    }

    #[test]
    fn unreadable_audio_is_still_refused() {
        let mut s = Session::with_new();
        let err = s.execute("insert.audio", &json!({"name": "tone.wma", "data": base64_encode(b"not media")})).unwrap_err();
        assert!(err.to_string().contains("is not a supported audio file"), "{err}");
    }

    #[test]
    fn audio_only_ogv_saves_as_sound() {
        let mut s = Session::with_new();
        let _ = s.execute("slide.new", &json!({"layout": "blank"}));
        let bytes = include_bytes!("../../../media/tests/fixtures/tone.ogg");
        let r = s.execute("insert.audio", &json!({"name": "tone.ogv", "data": base64_encode(bytes)})).expect("insert");
        assert_eq!(r["contentType"], "audio/ogg", "{r}");

        let saved = s.execute("file.saveBytes", &json!({"format": "pptx"})).expect("save");
        let zip = base64_decode(saved["data"].as_str().unwrap()).unwrap();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
        let names: Vec<String> = (0..z.len()).map(|i| z.by_index(i).unwrap().name().to_string()).collect();
        assert!(names.iter().any(|n| n == "ppt/media/media1.ogg"), "{names:?}");
        assert!(!names.iter().any(|n| n.ends_with(".ogv")), "{names:?}");
    }

    #[test]
    fn a_vp8_webm_is_playable_and_warns_that_only_the_audio_plays() {
        let mut s = Session::with_new();
        let _ = s.execute("slide.new", &json!({"layout": "blank"}));
        let clip = include_bytes!("../../../media/tests/fixtures/clip-vp8.webm");
        let r = s.execute("insert.video", &json!({"name": "clip.webm", "data": base64_encode(clip)})).expect("insert");
        assert_eq!(r["playable"], true, "the Vorbis track plays: {r}");
        let w = r["warning"].as_str().expect("the VP8 track can't be shown");
        assert!(w.contains("VP8") && w.contains("only the audio plays"), "{w}");
        assert!(matches!(s.ui_requests.last(), Some(UiRequest::Message { .. })), "the warning reaches the status bar");
    }
}
