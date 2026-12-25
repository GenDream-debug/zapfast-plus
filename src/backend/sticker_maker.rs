//! Turns a picture, animated GIF/WebP, or video clip into a WhatsApp sticker:
//! a 512x512 WebP under WhatsApp's size limits (100 KB static, 500 KB animated)
//! with the chosen emojis embedded in WhatsApp's EXIF sticker metadata.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use crate::model::{StickerAudioSource, StickerCrop, StickerSourceInspection, StickerSourceKind};

/// Sidecar OGG/Opus path associated with a locally stored audio sticker `.webp`.
pub fn audio_sidecar(webp_path: &Path) -> PathBuf {
    webp_path.with_extension("audio.ogg")
}

/// Finds a companion audio file for a sticker `.webp` across all storage layouts:
/// 1. `<stem>.audio.ogg` next to `webp_path` (Sticker Maker, Favorites, local packs)
/// 2. `<stem>_sticker_audio.{ogg,m4a}` next to `webp_path` (media cache / Recent shelf)
/// 3. `<saved_dir>/<hash>.audio.ogg` and `<made_dir>/<hash>.audio.ogg` by content hash.
pub fn find_audio_sidecar(
    webp_path: &Path,
    webp_bytes: &[u8],
    saved_dir: &Path,
    made_dir: &Path,
) -> Option<PathBuf> {
    let direct = audio_sidecar(webp_path);
    if direct.is_file() {
        return Some(direct);
    }
    let direct_m4a = webp_path.with_extension("audio.m4a");
    if direct_m4a.is_file() {
        return Some(direct_m4a);
    }
    if let (Some(parent), Some(stem)) = (webp_path.parent(), webp_path.file_stem()) {
        let stem = stem.to_string_lossy();
        for suffix in [
            "_sticker_audio.ogg",
            "_sticker_audio.m4a",
            "-sticker-audio.ogg",
            "-sticker-audio.m4a",
        ] {
            let candidate = parent.join(format!("{stem}{suffix}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let hash = super::sticker_store::content_hash(webp_bytes);
    for dir in [saved_dir, made_dir] {
        for ext in ["audio.ogg", "audio.m4a"] {
            let candidate = dir.join(format!("{hash}.{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Whether a stored sticker file has a companion sound: its EXIF carries the
/// sound's hash, or an OGG/Opus sidecar sits beside it or under the hash the
/// media cache gives it (`<stem>.audio.ogg`, `<stem>-sticker-audio.ogg`).
pub fn has_sound(webp_path: &Path) -> bool {
    let Ok(bytes) = std::fs::read(webp_path) else {
        return false;
    };
    if crate::sticker_meta::read(&bytes).is_some_and(|info| info.sound_sha256.is_some()) {
        return true;
    }
    if audio_sidecar(webp_path).is_file() || webp_path.with_extension("audio.m4a").is_file() {
        return true;
    }
    if let (Some(parent), Some(stem)) = (webp_path.parent(), webp_path.file_stem()) {
        let stem = stem.to_string_lossy();
        for suffix in [
            "_sticker_audio.ogg",
            "_sticker_audio.m4a",
            "-sticker-audio.ogg",
            "-sticker-audio.m4a",
        ] {
            if parent.join(format!("{stem}{suffix}")).is_file() {
                return true;
            }
        }
    }
    false
}

/// Length in seconds of an OGG/Opus clip, read from the final `OggS` page's
/// granule position (always 48 kHz for Opus). `None` when no page carries a
/// granule, e.g. truncated or non-Ogg bytes.
pub fn ogg_opus_length_secs(bytes: &[u8]) -> Option<f64> {
    let mut max_granule: u64 = 0;
    let mut i = 0usize;
    while i + 14 <= bytes.len() {
        if &bytes[i..i + 4] == b"OggS" {
            let granule = u64::from_le_bytes([
                bytes[i + 6],
                bytes[i + 7],
                bytes[i + 8],
                bytes[i + 9],
                bytes[i + 10],
                bytes[i + 11],
                bytes[i + 12],
                bytes[i + 13],
            ]);
            if granule != u64::MAX && granule > max_granule {
                max_granule = granule;
            }
            i += 4;
        } else {
            i += 1;
        }
    }
    (max_granule > 0).then(|| max_granule as f64 / 48_000.0)
}

/// MIME type WhatsApp Web plays for sticker sounds: Ogg/Opus or MP4/M4A.
pub const STICKER_AUDIO_MIME_OGG: &str = "audio/ogg; codecs=opus";
/// MIME type of an MP4/M4A sticker sound.
pub const STICKER_AUDIO_MIME_MP4: &str = "audio/mp4";

/// The MIME type matching a sticker sound's actual container. WhatsApp Web
/// drops any other format, so a received M4A sidecar must not be labelled Ogg.
pub fn audio_mimetype(bytes: &[u8]) -> &'static str {
    let head = bytes.get(..bytes.len().min(512)).unwrap_or(bytes);
    if bytes.starts_with(b"OggS") && head.windows(8).any(|window| window == &b"OpusHead"[..]) {
        STICKER_AUDIO_MIME_OGG
    } else if bytes.len() >= 8 && &bytes[4..8] == b"ftyp" {
        STICKER_AUDIO_MIME_MP4
    } else {
        STICKER_AUDIO_MIME_OGG
    }
}

/// Length of an MP4/M4A clip from its `mvhd` box, in seconds.
fn mp4_duration_secs(bytes: &[u8]) -> Option<f64> {
    let at = bytes.windows(4).position(|window| window == &b"mvhd"[..])? + 4;
    let payload = bytes.get(at..)?;
    let version = *payload.first()?;
    let (timescale, duration) = if version == 1 {
        (
            u32::from_be_bytes(payload.get(20..24)?.try_into().ok()?) as f64,
            u64::from_be_bytes(payload.get(24..32)?.try_into().ok()?) as f64,
        )
    } else {
        (
            u32::from_be_bytes(payload.get(12..16)?.try_into().ok()?) as f64,
            u32::from_be_bytes(payload.get(16..20)?.try_into().ok()?) as f64,
        )
    };
    (timescale > 0.0 && duration > 0.0).then(|| duration / timescale)
}

/// Length in seconds of a sticker sound, Ogg/Opus or MP4/M4A.
pub fn audio_length_secs(bytes: &[u8]) -> Option<f64> {
    ogg_opus_length_secs(bytes).or_else(|| mp4_duration_secs(bytes))
}

/// The wire `seconds` value for any accepted sticker sound (rounded up, 1..=30).
pub fn audio_duration_secs(bytes: &[u8]) -> u32 {
    match audio_length_secs(bytes) {
        Some(length) => (length.ceil() as u32).clamp(1, MAX_STICKER_AUDIO_SECS as u32),
        None => 3,
    }
}

/// WhatsApp's sticker side, in pixels.
pub const SIDE: u32 = 512;
/// WhatsApp rejects still stickers larger than this.
const LIMIT: usize = 100 * 1024;
/// WhatsApp rejects animated stickers larger than 500 KB (512,000 bytes) in mobile packs.
const ANIMATED_LIMIT: usize = 500 * 1024;
/// Target WebP payload size before appending WhatsApp EXIF metadata so the
/// final `.webp` strictly stays under 500 KB on mobile clients.
const ANIMATED_PAYLOAD_BUDGET: usize = 485 * 1024;
/// Extended limit (1 MB) when High Quality mode bypasses the 500 KB mobile pack cap.
const HIGH_QUALITY_ANIMATED_LIMIT: usize = 1024 * 1024;
/// Target WebP payload budget in High Quality mode before EXIF metadata.
const HIGH_QUALITY_PAYLOAD_BUDGET: usize = 990 * 1024;
/// Maximum animated sticker duration in milliseconds.
const MAX_ANIMATED_MS: u64 = 6_000;
/// Maximum standard video sticker duration in seconds.
pub const MAX_VIDEO_STICKER_SECS: f32 = 6.0;
/// Maximum video loop duration in seconds for an audio sticker (30 seconds,
/// the same cap WhatsApp puts on the clip's sound).
pub const MAX_AUDIO_STICKER_VIDEO_SECS: f32 = 30.0;
/// Maximum companion audio duration in seconds for an audio sticker. WhatsApp
/// Web rejects sound stickers whose sound runs longer than 30 seconds.
pub const MAX_STICKER_AUDIO_SECS: f32 = 30.0;
/// Maximum size in bytes of a sound sticker's audio clip on WhatsApp Web.
pub const MAX_STICKER_AUDIO_BYTES: usize = 1_000_000;
/// Opus bitrate for short clips (≤ 15 s) and longer ones, mono 48 kHz.
const AUDIO_SHORT_KBPS: &str = "64k";
const AUDIO_LONG_KBPS: &str = "40k";
const AUDIO_SHORT_LIMIT_SECS: f32 = 15.0;
/// Extensions of audio files accepted as sticker sound.
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "ogg", "oga", "opus", "mp3", "wav", "m4a", "aac", "flac", "mp4", "m4b", "aiff", "aif", "wma",
    "webm", "mkv",
];

/// A picture's size and whether it has any transparent pixel.
pub fn inspect(bytes: &[u8]) -> Result<(u32, u32, bool), String> {
    let picture = image::load_from_memory(bytes)
        .map_err(|error| format!("This picture could not be read: {error}"))?;
    let transparent =
        picture.color().has_alpha() && picture.to_rgba8().pixels().any(|pixel| pixel[3] < 255);
    Ok((picture.width(), picture.height(), transparent))
}

/// Inspects a static image, animated GIF/WebP, or video file and produces a
/// preview image path, dimensions, transparency flag, and optional duration.
pub fn inspect_media(
    source: &Path,
    requested_kind: StickerSourceKind,
    cache_dir: &Path,
) -> Result<StickerSourceInspection, String> {
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let is_video = requested_kind == StickerSourceKind::Video
        || matches!(ext.as_str(), "mp4" | "webm" | "mov" | "mkv" | "avi" | "m4v");

    if is_video {
        return inspect_video(source, cache_dir);
    }

    let bytes =
        std::fs::read(source).map_err(|error| format!("Could not read the file: {error}"))?;
    let (width, height, transparent) = inspect(&bytes)?;
    let animated = is_animated_image(&bytes, &ext);
    let kind = if animated {
        StickerSourceKind::Animated
    } else {
        StickerSourceKind::Static
    };
    Ok(StickerSourceInspection {
        source: source.to_path_buf(),
        preview: source.to_path_buf(),
        kind,
        width,
        height,
        transparent,
        duration_secs: None,
        has_audio: false,
    })
}

fn is_animated_image(bytes: &[u8], ext: &str) -> bool {
    if ext == "gif" || bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        use image::AnimationDecoder;
        if let Ok(decoder) = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)) {
            let mut frames = decoder.into_frames();
            let first = frames.next();
            let second = frames.next();
            return first.is_some() && second.is_some();
        }
    }
    if (ext == "webp" || (bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP"))
        && let Ok(decoder) = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))
    {
        return decoder.has_animation();
    }
    false
}

fn inspect_video(source: &Path, cache_dir: &Path) -> Result<StickerSourceInspection, String> {
    std::fs::create_dir_all(cache_dir).map_err(|error| error.to_string())?;
    let hash = {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(source.to_string_lossy().as_bytes());
        if let Ok(meta) = std::fs::metadata(source) {
            h.update(meta.len().to_le_bytes());
        }
        let digest = h.finalize();
        digest[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let preview_path = cache_dir.join(format!("video-preview-{hash}.png"));

    if crate::ffmpeg::ensure_available().is_ok() {
        let (probed_duration, has_audio) = probe_video_info_ffmpeg(source);
        let duration = probed_duration.unwrap_or(6.0).max(0.5);
        let status = crate::ffmpeg::command()
            .args(["-y", "-v", "error", "-ss", "0", "-i"])
            .arg(source)
            .args(["-frames:v", "1", "-f", "image2"])
            .arg(&preview_path)
            .status()
            .map_err(|error| format!("Error running ffmpeg: {error}"))?;
        if status.success() && preview_path.is_file() {
            let png = std::fs::read(&preview_path).map_err(|error| error.to_string())?;
            let (width, height, _) = inspect(&png)?;
            return Ok(StickerSourceInspection {
                source: source.to_path_buf(),
                preview: preview_path,
                kind: StickerSourceKind::Video,
                width,
                height,
                transparent: false,
                duration_secs: Some(duration),
                has_audio,
            });
        }
    }

    // In-process H.264 MP4 fallback (works on Windows/macOS/Linux without ffmpeg).
    let bytes =
        std::fs::read(source).map_err(|error| format!("Could not read the video: {error}"))?;
    if let Some(poster) = crate::animation::poster(&bytes) {
        let width = poster.width.max(1);
        let height = poster.height.max(1);
        let duration = (poster.seconds as f32).max(1.0);
        if let Some(rgb) = poster.picture {
            rgb.save(&preview_path)
                .map_err(|error| format!("Could not generate video preview: {error}"))?;
            let (pw, ph) = rgb.dimensions();
            return Ok(StickerSourceInspection {
                source: source.to_path_buf(),
                preview: preview_path,
                kind: StickerSourceKind::Video,
                width: pw.max(width),
                height: ph.max(height),
                transparent: false,
                duration_secs: Some(duration),
                has_audio: false,
            });
        }
    }

    Err("Could not open this video. Install ffmpeg or choose an MP4 (H.264) file.".to_owned())
}

#[cfg(test)]
fn ffmpeg_available() -> bool {
    crate::ffmpeg::available()
}

fn probe_video_info_ffmpeg(source: &Path) -> (Option<f32>, bool) {
    let Ok(out) = crate::ffmpeg::command().arg("-i").arg(source).output() else {
        return (None, false);
    };
    let stderr = String::from_utf8_lossy(&out.stderr);
    let mut duration = None;
    let mut has_audio = false;
    for line in stderr.lines() {
        if duration.is_none()
            && let Some(idx) = line.find("Duration:")
        {
            let rest = line[idx + "Duration:".len()..].trim();
            if let Some(token) = rest.split(',').next().map(str::trim) {
                let parts: Vec<&str> = token.split(':').collect();
                if parts.len() == 3
                    && let (Ok(h), Ok(m), Ok(s)) = (
                        parts[0].parse::<f32>(),
                        parts[1].parse::<f32>(),
                        parts[2].parse::<f32>(),
                    )
                {
                    duration = Some(h * 3600.0 + m * 60.0 + s);
                }
            }
        }
        if line.contains("Stream #") && line.contains("Audio:") {
            has_audio = true;
        }
    }
    (duration, has_audio)
}

/// Makes a still sticker from image bytes. Without `transparent`, see-through areas become white.
pub fn make(
    bytes: &[u8],
    crop: StickerCrop,
    transparent: bool,
    emojis: &[String],
) -> Result<Vec<u8>, String> {
    make_with_pack(bytes, crop, transparent, "", emojis)
}

/// Makes a still sticker from image bytes with a custom sticker pack name.
pub fn make_with_pack(
    bytes: &[u8],
    crop: StickerCrop,
    transparent: bool,
    pack_name: &str,
    emojis: &[String],
) -> Result<Vec<u8>, String> {
    let picture = image::load_from_memory(bytes)
        .map_err(|error| format!("This picture could not be read: {error}"))?
        .to_rgba8();
    let sticker = crop_and_scale(&picture, crop, transparent);
    let webp = encode(&sticker)?;
    Ok(attach_metadata(&webp, pack_name, emojis, None))
}

type StickerMedia = (Vec<u8>, bool, Option<Vec<u8>>);

/// Re-stamps a finished WebP with the sha256 of its companion sound, as
/// WhatsApp expects of sound stickers, and returns it with the audio.
fn with_sound(
    webp: Vec<u8>,
    animated: bool,
    audio: Option<Vec<u8>>,
    pack_name: &str,
    emojis: &[String],
) -> StickerMedia {
    match audio {
        Some(audio) => {
            let sha = audio_sha256_b64(&audio);
            (
                attach_metadata(&webp, pack_name, emojis, Some(sha)),
                animated,
                Some(audio),
            )
        }
        None => (webp, animated, None),
    }
}

/// Creates a static, animated, or video sticker according to `kind`.
/// Returns `(webp_bytes, is_animated, optional_ogg_opus_audio)`.
///
/// `include_audio` asks for a sound sticker. For a video the sound is the
/// clip's own track, or `audio_file` when one is chosen; for a still picture
/// or animated image the sound is `audio_file`, played for `audio_duration`
/// seconds while the sticker is shown.
#[allow(clippy::too_many_arguments)]
pub fn make_media(
    source: &Path,
    kind: StickerSourceKind,
    crop: StickerCrop,
    transparent: bool,
    trim_start: f32,
    trim_duration: f32,
    audio_duration: f32,
    include_audio: bool,
    audio_file: Option<&Path>,
    high_quality: bool,
    pack_name: &str,
    emojis: &[String],
) -> Result<StickerMedia, String> {
    let default_sound_emoji;
    let emojis = if include_audio && emojis.is_empty() {
        default_sound_emoji = vec!["🔊".to_owned()];
        default_sound_emoji.as_slice()
    } else {
        emojis
    };
    match kind {
        StickerSourceKind::Static => {
            let bytes = std::fs::read(source).map_err(|error| error.to_string())?;
            let webp = make_with_pack(&bytes, crop, transparent, pack_name, emojis)?;
            let audio = match audio_file {
                Some(file) if include_audio => {
                    Some(extract_audio_track(file, 0.0, audio_duration)?)
                }
                _ => None,
            };
            Ok(with_sound(webp, false, audio, pack_name, emojis))
        }
        StickerSourceKind::Animated => {
            let bytes = std::fs::read(source).map_err(|error| error.to_string())?;
            let audio = match audio_file {
                Some(file) if include_audio => {
                    Some(extract_audio_track(file, 0.0, audio_duration)?)
                }
                _ => None,
            };
            let frames = decode_animated_image(&bytes)?;
            if frames.len() <= 1 {
                let webp = make_with_pack(&bytes, crop, transparent, pack_name, emojis)?;
                return Ok(with_sound(webp, false, audio, pack_name, emojis));
            }
            let webp = encode_animated_frames(&frames, crop, transparent)?;
            let sound_sha256 = audio.as_deref().map(audio_sha256_b64);
            let final_webp = attach_metadata(&webp, pack_name, emojis, sound_sha256);
            if final_webp.len() > ANIMATED_LIMIT {
                return Err(format!(
                    "Sticker is {} KB (limit is {} KB). Reduce its size or frames and try again.",
                    final_webp.len().div_ceil(1024),
                    ANIMATED_LIMIT / 1024
                ));
            }
            Ok((final_webp, true, audio))
        }
        StickerSourceKind::Video => {
            let max_video_secs = if include_audio {
                MAX_AUDIO_STICKER_VIDEO_SECS
            } else {
                MAX_VIDEO_STICKER_SECS
            };
            let (payload_budget, final_limit) = if high_quality {
                (HIGH_QUALITY_PAYLOAD_BUDGET, HIGH_QUALITY_ANIMATED_LIMIT)
            } else {
                (ANIMATED_PAYLOAD_BUDGET, ANIMATED_LIMIT)
            };
            let (webp_res, audio_res) = std::thread::scope(|scope| {
                let audio_handle = include_audio.then(|| {
                    scope.spawn(|| match audio_file {
                        Some(file) => extract_audio_track(file, 0.0, audio_duration),
                        None => extract_audio_track(source, trim_start, audio_duration),
                    })
                });
                let webp_res = make_video_sticker(
                    source,
                    crop,
                    trim_start,
                    trim_duration,
                    max_video_secs,
                    payload_budget,
                );
                let audio_res = match audio_handle {
                    Some(handle) => match handle.join() {
                        Ok(res) => res.map(Some),
                        Err(_) => Err("Audio extraction thread panicked".to_owned()),
                    },
                    None => Ok(None),
                };
                (webp_res, audio_res)
            });
            let webp = webp_res?;
            let audio = audio_res?;
            let sound_sha256 = audio.as_deref().map(audio_sha256_b64);
            let final_webp = attach_metadata(&webp, pack_name, emojis, sound_sha256);
            if final_webp.len() > final_limit {
                return Err(format!(
                    "Sticker is {} KB (limit is {} KB). Reduce duration slightly and try again.",
                    final_webp.len().div_ceil(1024),
                    final_limit / 1024
                ));
            }
            Ok((final_webp, true, audio))
        }
    }
}

pub fn audio_sha256_b64(audio: &[u8]) -> String {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(audio);
    base64::engine::general_purpose::STANDARD.encode(digest)
}

/// Computes hybrid seek arguments (`fast` before `-i`, `fine` after `-i`) so
/// video and audio streams both start at the exact same millisecond without
/// keyframe snapping drift, while staying fast on long source videos.
fn hybrid_seek_args(start: f32) -> (String, String) {
    let start = start.max(0.0);
    let fast = (start - 2.0).max(0.0);
    let fine = (start - fast).max(0.0);
    (format!("{fast:.3}"), format!("{fine:.3}"))
}

/// Decodes any audio file ffmpeg understands and re-encodes the chosen excerpt
/// as WhatsApp-compatible OGG/Opus (mono, 48 kHz), trimmed to at most
/// [`MAX_STICKER_AUDIO_SECS`] seconds.
fn extract_audio_track(
    source: &Path,
    trim_start: f32,
    audio_duration: f32,
) -> Result<Vec<u8>, String> {
    crate::ffmpeg::ensure_available()?;
    let (fast, fine) = hybrid_seek_args(trim_start);
    let duration = audio_duration.clamp(0.2, MAX_STICKER_AUDIO_SECS);
    let bitrates: &[&str] = if duration > AUDIO_SHORT_LIMIT_SECS {
        &[AUDIO_LONG_KBPS, "32k", "24k"]
    } else {
        &[AUDIO_SHORT_KBPS, "40k", "32k", "24k"]
    };
    let mut last_err = String::new();
    for bitrate in bitrates {
        let output = crate::ffmpeg::command()
            .args(["-v", "error", "-ss", &fast, "-i"])
            .arg(source)
            .args([
                "-ss",
                &fine,
                "-t",
                &format!("{duration:.3}"),
                "-vn",
                "-map",
                "0:a:0",
                "-af",
                "asetpts=PTS-STARTPTS",
                "-c:a",
                "libopus",
                "-application",
                "audio",
                "-vbr",
                "on",
                "-b:a",
                bitrate,
                "-ac",
                "1",
                "-ar",
                "48000",
                "-f",
                "ogg",
                "pipe:1",
            ])
            .output()
            .map_err(|error| format!("Failed to convert the audio with ffmpeg: {error}"))?;
        if !output.status.success() || output.stdout.is_empty() {
            last_err = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            continue;
        }
        if audio_mimetype(&output.stdout) != STICKER_AUDIO_MIME_OGG {
            last_err = "Encoded sticker audio is not valid Ogg/Opus".to_owned();
            continue;
        }
        if ogg_opus_length_secs(&output.stdout).is_none() {
            last_err = "Encoded Ogg/Opus sticker audio is missing a valid duration granule".to_owned();
            continue;
        }
        if output.stdout.len() <= MAX_STICKER_AUDIO_BYTES {
            return Ok(output.stdout);
        }
        last_err = format!(
            "Encoded audio is {} bytes (limit is {} bytes)",
            output.stdout.len(),
            MAX_STICKER_AUDIO_BYTES
        );
    }
    Err(format!("Failed to convert the sticker audio: {last_err}"))
}

/// Reads an audio file chosen as a sticker's sound: measures its length and
/// renders a short OGG/Opus preview (the first ≤ 30 s) so the maker can play
/// it back before creating anything.
pub fn inspect_audio(source: &Path, cache_dir: &Path) -> Result<StickerAudioSource, String> {
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "sound".to_owned());
    if !AUDIO_EXTENSIONS.contains(&ext.as_str()) {
        return Err(format!(
            "“{name}” is not an audio file. Choose an MP3, OGG, WAV, M4A or similar."
        ));
    }
    crate::ffmpeg::ensure_available()?;
    let (probed, has_audio) = probe_video_info_ffmpeg(source);
    if !has_audio {
        return Err(format!("“{name}” has no sound track to use."));
    }
    let preview_secs = probed
        .unwrap_or(MAX_STICKER_AUDIO_SECS)
        .min(MAX_STICKER_AUDIO_SECS);
    let audio = extract_audio_track(source, 0.0, preview_secs)?;
    let duration = ogg_opus_length_secs(&audio)
        .map(|length| length as f32)
        .or(probed)
        .unwrap_or(1.0)
        .max(0.2);
    let preview = cache_dir.join(format!("sticker-sound-{}.ogg", file_fingerprint(source)?));
    let tmp = preview.with_extension("ogg.tmp");
    std::fs::create_dir_all(cache_dir).map_err(|error| error.to_string())?;
    std::fs::write(&tmp, &audio).map_err(|error| error.to_string())?;
    std::fs::rename(&tmp, &preview).map_err(|error| error.to_string())?;
    Ok(StickerAudioSource {
        path: source.to_path_buf(),
        name,
        duration_secs: duration,
        preview,
    })
}

/// Hex fingerprint of a file's path, size and modification time, for caches.
fn file_fingerprint(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(path.to_string_lossy().as_bytes());
    if let Ok(meta) = std::fs::metadata(path) {
        h.update(meta.len().to_le_bytes());
        if let Ok(modified) = meta.modified()
            && let Ok(since) = modified.duration_since(std::time::UNIX_EPOCH)
        {
            h.update(since.as_nanos().to_le_bytes());
        }
    }
    let digest = h.finalize();
    Ok(digest[..8].iter().map(|b| format!("{b:02x}")).collect())
}

/// Extracts a single PNG frame at `at_secs` using hybrid seek so dragging the
/// `Start` slider shows the exact starting frame of the video sticker in real time.
pub fn extract_video_frame(
    source: &Path,
    at_secs: f32,
    cache_dir: &Path,
) -> Result<PathBuf, String> {
    crate::ffmpeg::ensure_available()?;
    std::fs::create_dir_all(cache_dir).map_err(|error| error.to_string())?;
    let (fast, fine) = hybrid_seek_args(at_secs);
    let tenths = (at_secs.max(0.0) * 10.0).round() as u32;
    let key = {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(source.to_string_lossy().as_bytes());
        h.update(tenths.to_le_bytes());
        let digest = h.finalize();
        digest[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let frame_path = cache_dir.join(format!("video-frame-{key}.png"));
    if frame_path.is_file() {
        return Ok(frame_path);
    }
    let tmp_path = cache_dir.join(format!("video-frame-{key}.png.tmp"));
    let status = crate::ffmpeg::command()
        .args(["-y", "-v", "error", "-ss", &fast, "-i"])
        .arg(source)
        .args(["-ss", &fine, "-frames:v", "1", "-f", "image2"])
        .arg(&tmp_path)
        .status()
        .map_err(|error| format!("Failed to extract video frame: {error}"))?;
    if !status.success() || !tmp_path.is_file() {
        let _ = std::fs::remove_file(&tmp_path);
        return Err("Failed to extract video frame at selected timestamp.".to_owned());
    }
    std::fs::rename(&tmp_path, &frame_path).map_err(|error| error.to_string())?;
    Ok(frame_path)
}

/// Builds a fast 30 FPS cropped/trimmed live preview (WebP + optional OGG audio)
/// so the user can watch and listen to the exact chosen moment before creating the sticker.
pub fn make_video_preview(
    source: &Path,
    crop: StickerCrop,
    trim_start: f32,
    trim_duration: f32,
    audio_duration: f32,
    include_audio: bool,
    audio_file: Option<&Path>,
    cache_dir: &Path,
) -> Result<(PathBuf, Option<PathBuf>), String> {
    crate::ffmpeg::ensure_available()?;
    std::fs::create_dir_all(cache_dir).map_err(|error| error.to_string())?;
    let (fast, fine) = hybrid_seek_args(trim_start);
    let max_video_secs = if include_audio {
        MAX_AUDIO_STICKER_VIDEO_SECS
    } else {
        MAX_VIDEO_STICKER_SECS
    };
    let duration = trim_duration.clamp(0.5, max_video_secs);
    let preview_fps = if duration > 25.0 {
        12
    } else if duration > 12.0 {
        18
    } else {
        30
    };
    let vf = format!(
        "setpts=PTS-STARTPTS,crop={}:{}:{}:{},scale=320:320:flags=bilinear,fps={preview_fps}",
        crop.side.max(1),
        crop.side.max(1),
        crop.x,
        crop.y
    );
    let key = {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(source.to_string_lossy().as_bytes());
        h.update(crop.x.to_le_bytes());
        h.update(crop.y.to_le_bytes());
        h.update(crop.side.to_le_bytes());
        h.update(trim_start.to_bits().to_le_bytes());
        h.update(trim_duration.to_bits().to_le_bytes());
        h.update(audio_duration.to_bits().to_le_bytes());
        h.update([u8::from(include_audio)]);
        if let Some(file) = audio_file {
            h.update(b"sound-file");
            h.update(file.to_string_lossy().as_bytes());
            if let Ok(meta) = std::fs::metadata(file) {
                h.update(meta.len().to_le_bytes());
            }
        }
        let digest = h.finalize();
        digest[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let webp_path = cache_dir.join(format!("live-preview-{key}.webp"));
    let webp_tmp = cache_dir.join(format!("live-preview-{key}.webp.tmp"));
    let (webp_res, audio_res) = std::thread::scope(|scope| {
        let audio_handle = include_audio.then(|| {
            scope.spawn(|| -> Result<PathBuf, String> {
                let audio = match audio_file {
                    Some(file) => extract_audio_track(file, 0.0, audio_duration),
                    None => extract_audio_track(source, trim_start, audio_duration),
                }?;
                let path = cache_dir.join(format!("live-preview-{key}.audio.ogg"));
                let tmp = cache_dir.join(format!("live-preview-{key}.audio.ogg.tmp"));
                std::fs::write(&tmp, &audio).map_err(|error| error.to_string())?;
                std::fs::rename(&tmp, &path).map_err(|error| error.to_string())?;
                Ok(path)
            })
        });
        // Try GPU hardware decode first, falling back transparently to CPU decode.
        let mut last_err = String::new();
        let mut built = false;
        for use_hwaccel in [true, false] {
            let mut cmd = crate::ffmpeg::command();
            cmd.args(["-y", "-v", "error"]);
            if use_hwaccel {
                cmd.args(["-hwaccel", "auto"]);
            }
            cmd.args(["-ss", &fast, "-i"])
                .arg(source)
                .args([
                    "-ss",
                    &fine,
                    "-t",
                    &format!("{duration:.3}"),
                    "-vf",
                    &vf,
                    "-vcodec",
                    "libwebp",
                    "-threads",
                    "0",
                    "-compression_level",
                    "1",
                    "-loop",
                    "0",
                    "-preset",
                    "default",
                    "-an",
                    "-q:v",
                    "55",
                    "-f",
                    "webp",
                ])
                .arg(&webp_tmp);
            match cmd.output() {
                Ok(output) if output.status.success() && webp_tmp.is_file() => {
                    built = true;
                    break;
                }
                Ok(output) => {
                    let _ = std::fs::remove_file(&webp_tmp);
                    last_err = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                }
                Err(error) => {
                    let _ = std::fs::remove_file(&webp_tmp);
                    last_err = format!("Failed to build live preview with ffmpeg: {error}");
                }
            }
        }
        let webp_res = if built {
            std::fs::rename(&webp_tmp, &webp_path).map_err(|error| error.to_string())
        } else {
            Err(format!("Failed to build live preview: {last_err}"))
        };
        let audio_res = match audio_handle {
            Some(handle) => match handle.join() {
                Ok(res) => res.map(Some),
                Err(_) => Err("Audio preview thread panicked".to_owned()),
            },
            None => Ok(None),
        };
        (webp_res, audio_res)
    });
    webp_res?;
    let audio_path = audio_res?;
    Ok((webp_path, audio_path))
}

/// Deterministic WhatsApp-style uppercase UUID pack ID derived from `pack_name`.
pub fn pack_id_for_name(pack_name: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"zapfast-plus-pack:");
    h.update(pack_name.as_bytes());
    let d = h.finalize();
    format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-4{:01X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        d[0],
        d[1],
        d[2],
        d[3],
        d[4],
        d[5],
        d[6] & 0x0f,
        d[7],
        (d[8] & 0x3f) | 0x80,
        d[9],
        d[10],
        d[11],
        d[12],
        d[13],
        d[14],
        d[15],
    )
}

fn attach_metadata(
    webp: &[u8],
    pack_name: &str,
    emojis: &[String],
    sound_sha256: Option<String>,
) -> Vec<u8> {
    let trimmed = pack_name.trim();
    let name = if trimmed.is_empty() {
        "ZapFast Plus"
    } else {
        trimmed
    };
    let info = crate::sticker_meta::StickerInfo {
        pack_id: pack_id_for_name(name),
        pack_name: name.to_owned(),
        publisher: name.to_owned(),
        sound_sha256,
        emojis: emojis.to_vec(),
    };
    crate::sticker_meta::write(webp, &info).unwrap_or_else(|| webp.to_vec())
}

fn crop_and_scale(
    picture: &image::RgbaImage,
    crop: StickerCrop,
    transparent: bool,
) -> image::RgbaImage {
    let crop = crop.clamped(picture.width(), picture.height());
    let square =
        image::imageops::crop_imm(picture, crop.x, crop.y, crop.side, crop.side).to_image();
    let mut sticker =
        image::imageops::resize(&square, SIDE, SIDE, image::imageops::FilterType::Lanczos3);
    if !transparent {
        for pixel in sticker.pixels_mut() {
            let alpha = f32::from(pixel[3]) / 255.0;
            for channel in 0..3 {
                pixel[channel] =
                    (f32::from(pixel[channel]) * alpha + 255.0 * (1.0 - alpha)).round() as u8;
            }
            pixel[3] = 255;
        }
    }
    sticker
}

/// Decodes frames and delays (in ms) from an animated GIF or animated WebP.
fn decode_animated_image(bytes: &[u8]) -> Result<Vec<(image::RgbaImage, u32)>, String> {
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        use image::AnimationDecoder;
        let decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes))
            .map_err(|error| format!("Could not decode the GIF: {error}"))?;
        let mut frames = Vec::new();
        let mut elapsed = 0u64;
        for frame in decoder.into_frames() {
            let frame = frame.map_err(|error| format!("GIF frame error: {error}"))?;
            let (num, den) = frame.delay().numer_denom_ms();
            let delay = num.checked_div(den).unwrap_or(100).max(20);
            frames.push((frame.into_buffer(), delay));
            elapsed += u64::from(delay);
            if elapsed >= MAX_ANIMATED_MS || frames.len() >= 180 {
                break;
            }
        }
        return Ok(frames);
    }

    if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let decoder = webp_animation::Decoder::new(bytes)
            .map_err(|error| format!("Could not decode the animated WebP: {error:?}"))?;
        let mut frames = Vec::new();
        let mut last_ts = 0i32;
        for frame in decoder.into_iter() {
            let (w, h) = frame.dimensions();
            let Some(rgba) = image::RgbaImage::from_raw(w, h, frame.data().to_vec()) else {
                continue;
            };
            let ts = frame.timestamp();
            let delay = (ts - last_ts).clamp(20, 2000) as u32;
            last_ts = ts;
            frames.push((rgba, delay));
            if ts as u64 >= MAX_ANIMATED_MS || frames.len() >= 180 {
                break;
            }
        }
        if !frames.is_empty() {
            return Ok(frames);
        }
    }

    let picture = image::load_from_memory(bytes)
        .map_err(|error| format!("Could not open the image: {error}"))?
        .to_rgba8();
    Ok(vec![(picture, 100)])
}

/// Encodes RGBA frames into a 512x512 animated WebP within WhatsApp's 500 KB limit.
fn encode_animated_frames(
    raw_frames: &[(image::RgbaImage, u32)],
    crop: StickerCrop,
    transparent: bool,
) -> Result<Vec<u8>, String> {
    let prepared: Vec<(image::RgbaImage, u32)> = raw_frames
        .iter()
        .map(|(img, delay)| {
            (
                crop_and_scale(img, crop, transparent),
                (*delay).clamp(20, 2000),
            )
        })
        .collect();

    let mut smallest = Vec::new();
    for (stride, quality) in [
        (1usize, 75.0f32),
        (1, 55.0),
        (2, 48.0),
        (2, 32.0),
        (3, 24.0),
        (3, 15.0),
        (4, 14.0),
        (5, 10.0),
    ] {
        let webp = encode_webp_animation(&prepared, stride, quality)?;
        if webp.len() <= ANIMATED_PAYLOAD_BUDGET {
            return Ok(webp);
        }
        if smallest.is_empty() || webp.len() < smallest.len() {
            smallest = webp;
        }
    }
    if smallest.is_empty() {
        return Err("Could not encode the animated sticker".to_owned());
    }
    if smallest.len() > ANIMATED_PAYLOAD_BUDGET {
        return Err(format!(
            "Animated sticker is {} KB (WhatsApp's mobile limit is 500 KB).",
            smallest.len().div_ceil(1024)
        ));
    }
    Ok(smallest)
}

fn encode_webp_animation(
    frames: &[(image::RgbaImage, u32)],
    stride: usize,
    quality: f32,
) -> Result<Vec<u8>, String> {
    use webp_animation::prelude::*;
    let mut encoder = Encoder::new_with_options(
        (SIDE, SIDE),
        EncoderOptions {
            encoding_config: Some(EncodingConfig {
                quality,
                encoding_type: EncodingType::Lossy(LossyEncodingConfig::default()),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .map_err(|error| format!("Could not initialize the animated WebP: {error:?}"))?;

    let mut clock = 0i32;
    let mut idx = 0usize;
    let mut added = 0usize;
    while idx < frames.len() {
        let (img, _) = &frames[idx];
        let mut delay = 0u32;
        for step in 0..stride {
            if let Some((_, d)) = frames.get(idx + step) {
                delay = delay.saturating_add(*d);
            }
        }
        encoder
            .add_frame(img.as_raw(), clock)
            .map_err(|error| format!("Could not add a WebP frame: {error:?}"))?;
        clock = clock.saturating_add(delay.clamp(20, 4000) as i32);
        added += 1;
        idx += stride.max(1);
    }
    if added == 0 {
        return Err("No frames are available for the animated sticker".to_owned());
    }
    let data = encoder
        .finalize(clock)
        .map_err(|error| format!("Could not finalize the animated WebP: {error:?}"))?;
    Ok(data.to_vec())
}

/// Runs one FFmpeg animated WebP encode pass, trying GPU hardware decode
/// (`-hwaccel auto`) first when `hwaccel_ok` is true and transparently falling
/// back to CPU decode (marking `hwaccel_ok = false`) if hardware decode fails.
#[allow(clippy::too_many_arguments)]
fn encode_video_webp_pass(
    source: &Path,
    fast: &str,
    fine: &str,
    duration: f32,
    vf: &str,
    fps: u32,
    quality: u32,
    compression_level: u32,
    hwaccel_ok: &mut bool,
) -> Result<Vec<u8>, String> {
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let attempts: &[bool] = if *hwaccel_ok {
        &[true, false]
    } else {
        &[false]
    };
    let mut last_err = String::new();
    for &use_hwaccel in attempts {
        let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp_path = std::env::temp_dir().join(format!(
            "zapfast-sticker-{}-{seq}-{fps}-{quality}.webp",
            std::process::id()
        ));
        let mut cmd = crate::ffmpeg::command();
        cmd.args(["-y", "-v", "error"]);
        if use_hwaccel {
            cmd.args(["-hwaccel", "auto"]);
        }
        cmd.args(["-ss", fast, "-i"])
            .arg(source)
            .args([
                "-ss",
                fine,
                "-t",
                &format!("{duration:.3}"),
                "-vf",
                vf,
                "-vcodec",
                "libwebp",
                "-threads",
                "0",
                "-compression_level",
                &compression_level.to_string(),
                "-loop",
                "0",
                "-preset",
                "default",
                "-an",
                "-q:v",
                &quality.to_string(),
                "-f",
                "webp",
            ])
            .arg(&tmp_path);
        let output = cmd
            .output()
            .map_err(|error| format!("Could not convert the video with FFmpeg: {error}"))?;
        let encoded = std::fs::read(&tmp_path).ok();
        let _ = std::fs::remove_file(&tmp_path);
        if output.status.success()
            && let Some(bytes) = encoded.filter(|b| !b.is_empty())
        {
            return Ok(bytes);
        }
        last_err = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if use_hwaccel {
            *hwaccel_ok = false;
            log::debug!(
                "sticker_maker: GPU hwaccel decode failed ({last_err}), falling back to CPU"
            );
        }
    }
    Err(format!("Could not convert the video: {last_err}"))
}

fn make_video_sticker(
    source: &Path,
    crop: StickerCrop,
    trim_start: f32,
    trim_duration: f32,
    max_video_secs: f32,
    payload_budget: usize,
) -> Result<Vec<u8>, String> {
    let start = trim_start.max(0.0);
    let duration = trim_duration.clamp(0.5, max_video_secs);

    if crate::ffmpeg::ensure_available().is_ok() {
        let (fast, fine) = hybrid_seek_args(start);
        let crop_filter = format!(
            "setpts=PTS-STARTPTS,crop={}:{}:{}:{}",
            crop.side.max(1),
            crop.side.max(1),
            crop.x,
            crop.y
        );
        // Sorted monotonically from highest quality/size to smallest size so binary
        // search finds the best tier under WhatsApp's 500 KB limit in at most 5 passes.
        // Prioritizes smooth motion (10-24 FPS) by reducing internal spatial detail
        // before scaling to WhatsApp's required 512x512 canvas, only dropping below
        // 10 FPS for very long (30-60s) audio-sticker loops.
        // Tuple: (fps, quality, internal_side, denoise)
        const TIERS: &[(u32, u32, u32, bool)] = &[
            (30, 75, 512, false),
            (30, 55, 512, false),
            (30, 38, 512, false),
            (30, 24, 512, false),
            (24, 24, 512, false),
            (24, 14, 320, true),
            (20, 14, 288, true),
            (18, 12, 256, true),
            (15, 12, 256, true),
            (15, 8, 208, true),
            (15, 5, 160, true),
            (12, 6, 192, true),
            (12, 4, 144, true),
            (10, 4, 144, true),
            (10, 3, 128, true),
            (8, 3, 128, true),
            (6, 3, 128, true),
            (5, 3, 128, true),
            (4, 2, 128, true),
            (3, 2, 128, true),
            (2, 2, 128, true),
            (1, 2, 128, true),
        ];

        let mut hwaccel_ok = true;
        let run_tier = |idx: usize, level: u32, hwaccel_ok: &mut bool| -> Result<Vec<u8>, String> {
            let (fps, quality, inner_side, denoise) = TIERS[idx];
            let vf = if inner_side < SIDE {
                format!(
                    "{crop_filter},scale={inner_side}:{inner_side}:flags=area,hqdn3d=2:2:3:3,scale={SIDE}:{SIDE}:flags=bilinear,fps={fps}"
                )
            } else if denoise {
                format!("{crop_filter},scale={SIDE}:{SIDE}:flags=lanczos,hqdn3d=2:2:3:3,fps={fps}")
            } else {
                format!("{crop_filter},scale={SIDE}:{SIDE}:flags=lanczos,fps={fps}")
            };
            encode_video_webp_pass(
                source, &fast, &fine, duration, &vf, fps, quality, level, hwaccel_ok,
            )
        };

        let mut smallest = Vec::new();
        let mut best_fit: Option<Vec<u8>> = None;
        let mut lo = 0usize;
        if duration <= 12.0 || payload_budget > ANIMATED_PAYLOAD_BUDGET {
            // Fast path: try the highest-quality tier first.
            let first = run_tier(0, 3, &mut hwaccel_ok)?;
            if first.len() <= payload_budget {
                return Ok(first);
            }
            smallest = first;
            lo = 1;
        }

        let mut hi = TIERS.len() - 1;
        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            let bytes = run_tier(mid, 3, &mut hwaccel_ok)?;
            if bytes.len() <= payload_budget {
                best_fit = Some(bytes);
                if mid == lo {
                    break;
                }
                hi = mid - 1;
            } else {
                if smallest.is_empty() || bytes.len() < smallest.len() {
                    smallest = bytes;
                }
                lo = mid + 1;
            }
        }
        if let Some(fit) = best_fit {
            return Ok(fit);
        }

        // Last resort: try the smallest tier with higher libwebp compression.
        let squeezed = run_tier(TIERS.len() - 1, 5, &mut hwaccel_ok)?;
        if squeezed.len() <= payload_budget {
            return Ok(squeezed);
        }
        if squeezed.len() < smallest.len() {
            smallest = squeezed;
        }
        return Err(format!(
            "Sticker is {} KB (limit is {} KB). Reduce duration slightly and try again.",
            smallest.len().div_ceil(1024),
            payload_budget / 1024
        ));
    }

    // In-process H.264 MP4 fallback when ffmpeg is not installed.
    let bytes =
        std::fs::read(source).map_err(|error| format!("Could not read the video: {error}"))?;
    let (_, _, _, all_frames) = crate::animation::decode_mp4_rgba(&bytes, 240).ok_or_else(|| {
        "Could not decode this video without FFmpeg. Install FFmpeg to convert videos into stickers.".to_owned()
    })?;
    let start_ms = (start * 1000.0) as u64;
    let end_ms = ((start + duration) * 1000.0) as u64;
    let mut elapsed = 0u64;
    let mut clipped = Vec::new();
    for (img, delay) in all_frames {
        if elapsed + u64::from(delay) >= start_ms && elapsed <= end_ms {
            clipped.push((img, delay));
        }
        elapsed += u64::from(delay);
        if elapsed > end_ms {
            break;
        }
    }
    if clipped.is_empty() {
        return Err("The selected video segment has no frames.".to_owned());
    }
    encode_animated_frames(&clipped, crop, false)
}

/// A lossy still WebP, lowering quality until it fits WhatsApp's limit.
fn encode(sticker: &image::RgbaImage) -> Result<Vec<u8>, String> {
    let mut smallest = Vec::new();
    for quality in [85.0, 70.0, 55.0, 40.0, 25.0] {
        let webp = encode_at(sticker, quality)?;
        if webp.len() <= LIMIT {
            return Ok(webp);
        }
        smallest = webp;
    }
    Ok(smallest)
}

/// One pass of libwebp's simple lossy encoder, which keeps the alpha channel.
fn encode_at(sticker: &image::RgbaImage, quality: f32) -> Result<Vec<u8>, String> {
    let (width, height) = sticker.dimensions();
    let mut output: *mut u8 = std::ptr::null_mut();
    // SAFETY: the buffer holds width * height RGBA pixels with a stride of
    // width * 4, and libwebp allocates `output`, which is copied out and
    // released with WebPFree before returning.
    let bytes = unsafe {
        let size = libwebp_sys::WebPEncodeRGBA(
            sticker.as_raw().as_ptr(),
            width as i32,
            height as i32,
            (width * 4) as i32,
            quality,
            &mut output,
        );
        if output.is_null() {
            return Err("Could not encode the sticker".to_owned());
        }
        let bytes = std::slice::from_raw_parts(output, size).to_vec();
        libwebp_sys::WebPFree(output.cast());
        bytes
    };
    if bytes.is_empty() {
        return Err("Could not encode the sticker".to_owned());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32, see_through: bool) -> Vec<u8> {
        use image::ImageEncoder;
        let picture = image::RgbaImage::from_fn(width, height, |x, _| {
            let alpha = if see_through && x < width / 2 { 0 } else { 255 };
            image::Rgba([200, (x % 256) as u8, 40, alpha])
        });
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(&picture, width, height, image::ExtendedColorType::Rgba8)
            .expect("encodes");
        bytes
    }

    fn animated_gif(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            for step in 0..3u8 {
                let frame_img =
                    image::RgbaImage::from_fn(u32::from(width), u32::from(height), |x, _| {
                        image::Rgba([step * 80, (x % 255) as u8, 120, 255])
                    });
                let frame = image::Frame::from_parts(
                    frame_img,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(80, 1),
                );
                encoder.encode_frame(frame).expect("encodes frame");
            }
        }
        bytes
    }

    #[test]
    fn a_picture_becomes_a_still_512_pixel_sticker_with_its_emojis() {
        let source = png(800, 600, true);
        assert_eq!(inspect(&source).expect("reads"), (800, 600, true));
        let crop = StickerCrop::centered(800, 600);
        assert_eq!((crop.x, crop.y, crop.side), (100, 0, 600));
        let sticker = make(&source, crop, true, &["🎨".to_owned()]).expect("makes");
        assert!(sticker.len() <= LIMIT);
        let decoder =
            image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(&sticker)).expect("webp");
        assert!(!decoder.has_animation(), "a still sticker");
        let picture = image::load_from_memory(&sticker)
            .expect("decodes")
            .to_rgba8();
        assert_eq!(picture.dimensions(), (SIDE, SIDE));
        assert!(
            picture.get_pixel(5, 256)[3] < 16,
            "the see-through half stays"
        );
        assert_eq!(crate::sticker_meta::emojis(&sticker), vec!["🎨"]);
    }

    #[test]
    fn without_transparency_the_background_turns_white() {
        let source = png(64, 64, true);
        let sticker = make(&source, StickerCrop::centered(64, 64), false, &[]).expect("makes");
        let picture = image::load_from_memory(&sticker)
            .expect("decodes")
            .to_rgba8();
        let corner = picture.get_pixel(5, 256);
        assert_eq!(corner[3], 255);
        assert!(corner[0] > 240 && corner[1] > 240 && corner[2] > 240);
        assert!(!inspect(&png(8, 8, false)).expect("reads").2);
    }

    #[test]
    fn an_animated_gif_becomes_a_512_pixel_animated_webp_sticker() {
        let dir = tempfile::tempdir().expect("temp");
        let gif_path = dir.path().join("wave.gif");
        std::fs::write(&gif_path, animated_gif(64, 48)).expect("writes gif");
        let inspected = inspect_media(&gif_path, StickerSourceKind::Animated, dir.path())
            .expect("inspects gif");
        assert_eq!(inspected.kind, StickerSourceKind::Animated);
        assert_eq!((inspected.width, inspected.height), (64, 48));

        let (webp, animated, audio) = make_media(
            &gif_path,
            StickerSourceKind::Animated,
            StickerCrop::centered(64, 48),
            true,
            0.0,
            5.0,
            5.0,
            false,
            None,
            false,
            "My Custom Pack",
            &["🔥".to_owned()],
        )
        .expect("makes animated sticker");
        assert!(animated);
        assert!(audio.is_none());
        assert!(webp.len() <= ANIMATED_LIMIT);
        let decoder =
            image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(&webp)).expect("webp");
        assert!(decoder.has_animation());
        assert_eq!(image::ImageDecoder::dimensions(&decoder), (SIDE, SIDE));
        assert_eq!(crate::sticker_meta::emojis(&webp), vec!["🔥"]);
        let meta = crate::sticker_meta::read(&webp).expect("reads custom pack metadata");
        assert_eq!(meta.pack_name, "My Custom Pack");
        assert_eq!(meta.publisher, "My Custom Pack");
    }

    #[test]
    fn a_video_clip_becomes_a_512_pixel_animated_webp_sticker() {
        if !ffmpeg_available() {
            return;
        }
        let dir = tempfile::tempdir().expect("temp");
        let mp4_path = dir.path().join("clip.mp4");
        let status = crate::ffmpeg::command()
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=1.5:size=160x120:rate=10",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&mp4_path)
            .status()
            .expect("ffmpeg");
        assert!(status.success(), "ffmpeg generated test mp4");

        let inspected =
            inspect_media(&mp4_path, StickerSourceKind::Video, dir.path()).expect("inspects video");
        assert_eq!(inspected.kind, StickerSourceKind::Video);
        assert!(inspected.preview.is_file());
        assert_eq!((inspected.width, inspected.height), (160, 120));
        assert!(inspected.duration_secs.unwrap_or(0.0) >= 1.0);

        let (webp, animated, audio) = make_media(
            &mp4_path,
            StickerSourceKind::Video,
            StickerCrop::centered(160, 120),
            false,
            0.0,
            1.2,
            1.2,
            false,
            None,
            false,
            "",
            &["🎬".to_owned()],
        )
        .expect("makes video sticker");
        assert!(animated);
        assert!(audio.is_none());
        assert!(webp.len() <= ANIMATED_LIMIT);
        let decoder =
            image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(&webp)).expect("webp");
        assert!(decoder.has_animation());
        assert_eq!(image::ImageDecoder::dimensions(&decoder), (SIDE, SIDE));
        assert_eq!(crate::sticker_meta::emojis(&webp), vec!["🎬"]);
    }

    #[test]
    fn video_with_audio_honors_include_audio_choice() {
        if !ffmpeg_available() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let mp4_path = dir.path().join("clip_with_audio.mp4");
        let status = crate::ffmpeg::command()
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=160x120:d=2:r=10",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(&mp4_path)
            .status()
            .expect("ffmpeg");
        assert!(status.success());

        let inspected = inspect_media(&mp4_path, StickerSourceKind::Video, dir.path())
            .expect("inspects video with audio");
        assert!(inspected.has_audio);

        let (webp, animated, audio) = make_media(
            &mp4_path,
            StickerSourceKind::Video,
            StickerCrop::centered(160, 120),
            false,
            0.0,
            1.5,
            1.5,
            true,
            None,
            false,
            "Audio Pack",
            &[],
        )
        .expect("makes audio sticker");
        assert!(animated);
        assert!(webp.len() <= ANIMATED_LIMIT);
        let audio = audio.expect("audio bytes when include_audio=true");
        assert!(audio.starts_with(b"OggS"));
        assert!(audio_duration_secs(&audio) >= 1);
        let meta = crate::sticker_meta::read(&webp).expect("reads audio sticker EXIF");
        assert_eq!(meta.pack_name, "Audio Pack");
        assert_eq!(meta.publisher, "Audio Pack");
        assert_eq!(meta.sound_sha256, Some(audio_sha256_b64(&audio)));

        let (_webp2, _animated2, silent) = make_media(
            &mp4_path,
            StickerSourceKind::Video,
            StickerCrop::centered(160, 120),
            false,
            0.0,
            1.5,
            1.5,
            false,
            None,
            false,
            "",
            &[],
        )
        .expect("makes silent video sticker");
        assert!(silent.is_none());
        assert_eq!(
            audio_sidecar(Path::new("/tmp/abc.webp")),
            PathBuf::from("/tmp/abc.audio.ogg")
        );

        let frame = extract_video_frame(&mp4_path, 0.8, dir.path()).expect("extracts seek frame");
        assert!(frame.is_file());

        let (preview_webp, preview_audio) = make_video_preview(
            &mp4_path,
            StickerCrop::centered(160, 120),
            0.3,
            1.2,
            1.2,
            true,
            None,
            dir.path(),
        )
        .expect("builds live preview");
        let preview_bytes = std::fs::read(&preview_webp).expect("reads preview webp");
        let riff_size = u32::from_le_bytes(preview_bytes[4..8].try_into().unwrap());
        assert!(riff_size > 0, "RIFF chunk size must be patched (non-zero)");
        let dims = image::ImageReader::new(std::io::Cursor::new(&preview_bytes))
            .with_guessed_format()
            .expect("format")
            .into_dimensions()
            .expect("dimensions");
        assert_eq!(dims, (320, 320));
        let dec = webp_animation::Decoder::new(&preview_bytes).expect("webp_animation decodes");
        assert!(dec.into_iter().count() >= 10);
        assert!(preview_audio.expect("preview audio").is_file());
    }

    #[test]
    fn sidecar_resolution_covers_maker_recent_saved_and_m4a_layouts() {
        let root = tempfile::tempdir().expect("temp");
        let saved_dir = root.path().join("saved");
        let made_dir = root.path().join("made");
        std::fs::create_dir_all(&saved_dir).expect("saved dir");
        std::fs::create_dir_all(&made_dir).expect("made dir");

        let made = root.path().join("hash.webp");
        std::fs::write(&made, b"made webp").expect("webp");
        std::fs::write(root.path().join("hash.audio.ogg"), b"made audio").expect("audio");
        assert_eq!(
            find_audio_sidecar(&made, b"made webp", &saved_dir, &made_dir),
            Some(root.path().join("hash.audio.ogg"))
        );
        assert!(has_sound(&made));

        let recent = root.path().join("chat_1.webp");
        std::fs::write(&recent, b"recent webp").expect("webp");
        std::fs::write(
            root.path().join("chat_1-sticker-audio.ogg"),
            b"recent audio",
        )
        .expect("audio");
        assert_eq!(
            find_audio_sidecar(&recent, b"recent webp", &saved_dir, &made_dir),
            Some(root.path().join("chat_1-sticker-audio.ogg"))
        );
        assert!(has_sound(&recent));

        let m4a = root.path().join("chat_2.webp");
        std::fs::write(&m4a, b"m4a webp").expect("webp");
        std::fs::write(root.path().join("chat_2_sticker_audio.m4a"), b"m4a audio").expect("audio");
        assert_eq!(
            find_audio_sidecar(&m4a, b"m4a webp", &saved_dir, &made_dir),
            Some(root.path().join("chat_2_sticker_audio.m4a"))
        );
        assert!(has_sound(&m4a));

        let saved = root.path().join("incoming.webp");
        std::fs::write(&saved, b"saved webp").expect("webp");
        let hash = crate::backend::sticker_store::content_hash(b"saved webp");
        let saved_audio = saved_dir.join(format!("{hash}.audio.ogg"));
        std::fs::write(&saved_audio, b"saved audio").expect("audio");
        assert_eq!(
            find_audio_sidecar(&saved, b"saved webp", &saved_dir, &made_dir),
            Some(saved_audio)
        );
    }

    #[test]
    fn audio_mime_and_length_recognize_ogg_opus_and_m4a() {
        let mut ogg = b"OggS".to_vec();
        ogg.extend_from_slice(&[0, 2]);
        ogg.extend_from_slice(&48_000u64.to_le_bytes());
        ogg.extend_from_slice(b"OpusHead");
        assert_eq!(audio_mimetype(&ogg), STICKER_AUDIO_MIME_OGG);
        assert_eq!(audio_length_secs(&ogg), Some(1.0));
        assert_eq!(audio_duration_secs(&ogg), 1);

        let mut mp4 = vec![0, 0, 0, 8];
        mp4.extend_from_slice(b"ftyp");
        mp4.extend_from_slice(b"mvhd");
        mp4.extend_from_slice(&[0, 0, 0, 0]);
        mp4.extend_from_slice(&[0; 8]);
        mp4.extend_from_slice(&1000u32.to_be_bytes());
        mp4.extend_from_slice(&2500u32.to_be_bytes());
        assert_eq!(audio_mimetype(&mp4), STICKER_AUDIO_MIME_MP4);
        assert_eq!(audio_length_secs(&mp4), Some(2.5));
        assert_eq!(audio_duration_secs(&mp4), 3);
    }

    #[test]
    fn static_picture_with_attached_sound_keeps_audio_and_metadata() {
        if !ffmpeg_available() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let picture_path = dir.path().join("picture.png");
        std::fs::write(&picture_path, png(320, 240, false)).expect("writes png");
        let wav_path = dir.path().join("tone.wav");
        let status = crate::ffmpeg::command()
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1.4",
                "-ac",
                "1",
            ])
            .arg(&wav_path)
            .status()
            .expect("ffmpeg");
        assert!(status.success(), "ffmpeg generated test wav");

        let inspected = inspect_audio(&wav_path, dir.path()).expect("inspects sound");
        assert_eq!(inspected.name, "tone.wav");
        assert!(inspected.preview.is_file());
        assert!(inspected.duration_secs >= 1.0);

        let (webp, animated, audio) = make_media(
            &picture_path,
            StickerSourceKind::Static,
            StickerCrop::centered(320, 240),
            false,
            0.0,
            5.0,
            1.2,
            true,
            Some(&wav_path),
            false,
            "Static Sound",
            &["🎵".to_owned()],
        )
        .expect("makes audio sticker from picture");
        assert!(!animated);
        let audio = audio.expect("attached sound preserved");
        assert!(audio.starts_with(b"OggS"));
        assert!(audio.windows(8).take(64).any(|w| w == &b"OpusHead"[..]));
        assert_eq!(audio_mimetype(&audio), STICKER_AUDIO_MIME_OGG);
        assert!(audio_duration_secs(&audio) >= 1);
        assert!(audio.len() <= MAX_STICKER_AUDIO_BYTES);
        let meta = crate::sticker_meta::read(&webp).expect("reads audio sticker EXIF");
        assert_eq!(meta.pack_name, "Static Sound");
        assert_eq!(meta.emojis, vec!["🎵"]);
        assert_eq!(meta.sound_sha256, Some(audio_sha256_b64(&audio)));

        // Decode the encoded Ogg/Opus bytes to prove the stream is valid 48 kHz mono Opus.
        let mut reader = ogg::PacketReader::new(std::io::Cursor::new(&audio));
        let mut decoder =
            opus::Decoder::new(48_000, opus::Channels::Mono).expect("creates opus decoder");
        let mut pcm = vec![0i16; 5760];
        let mut decoded_packets = 0usize;
        let mut packet_idx = 0usize;
        while let Some(packet) = reader.read_packet().expect("reads ogg packet") {
            if packet_idx >= 2 && !packet.data.is_empty() {
                let samples = decoder
                    .decode(&packet.data, &mut pcm, false)
                    .expect("decodes opus packet");
                assert!(samples > 0);
                decoded_packets += 1;
            }
            packet_idx += 1;
        }
        assert!(decoded_packets > 0, "expected decoded Opus audio frames");
    }

    #[test]
    fn audio_sticker_with_empty_emojis_defaults_to_speaker_emoji() {
        if !ffmpeg_available() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let picture_path = dir.path().join("picture.png");
        std::fs::write(&picture_path, png(128, 128, false)).expect("writes png");
        let wav_path = dir.path().join("tone.wav");
        let status = crate::ffmpeg::command()
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=520:duration=1.0",
                "-ac",
                "1",
            ])
            .arg(&wav_path)
            .status()
            .expect("ffmpeg");
        assert!(status.success());
        let (webp, _, audio) = make_media(
            &picture_path,
            StickerSourceKind::Static,
            StickerCrop::centered(128, 128),
            false,
            0.0,
            2.0,
            1.0,
            true,
            Some(&wav_path),
            false,
            "",
            &[],
        )
        .expect("makes audio sticker with default emoji");
        let audio = audio.expect("audio bytes");
        let meta = crate::sticker_meta::read(&webp).expect("reads EXIF");
        assert_eq!(meta.emojis, vec!["🔊"]);
        assert_eq!(meta.sound_sha256, Some(audio_sha256_b64(&audio)));
        assert!(!meta.pack_id.is_empty());
    }

    #[test]
    #[ignore]
    fn real_ffmpeg_audio_sticker_end_to_end() {
        let ffmpeg_bin = crate::ffmpeg::ensure_available()
            .expect("provisions or resolves ffmpeg with libwebp + libopus");
        println!("Using FFmpeg: {}", ffmpeg_bin.display());

        let dir = tempfile::tempdir().expect("tempdir");

        // 1. Video (MP4 with 440 Hz audio) -> animated WebP + Ogg/Opus
        let mp4_path = dir.path().join("sample.mp4");
        let status = crate::ffmpeg::command()
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=1.8:size=320x320:rate=15",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1.8",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(&mp4_path)
            .status()
            .expect("runs ffmpeg to generate synthetic mp4");
        assert!(status.success(), "ffmpeg failed generating synthetic mp4");

        let (v_webp, v_animated, v_audio) = make_media(
            &mp4_path,
            StickerSourceKind::Video,
            StickerCrop::centered(320, 320),
            false,
            0.0,
            1.6,
            1.6,
            true,
            None,
            false,
            "E2E Video Sound",
            &["🎬".to_owned()],
        )
        .expect("builds animated audio sticker from mp4");
        assert!(v_animated, "video sticker should be animated");
        assert!(v_webp.len() > 12 && &v_webp[0..4] == b"RIFF" && &v_webp[8..12] == b"WEBP");
        assert!(
            v_webp.len() <= ANIMATED_PAYLOAD_BUDGET,
            "animated WebP {} exceeds 500 KB mobile budget",
            v_webp.len()
        );
        let v_audio = v_audio.expect("video audio sticker must contain audio bytes");
        assert!(v_audio.starts_with(b"OggS"));
        assert!(v_audio.windows(8).take(64).any(|w| w == &b"OpusHead"[..]));
        assert!(v_audio.len() <= MAX_STICKER_AUDIO_BYTES);
        assert_eq!(audio_mimetype(&v_audio), STICKER_AUDIO_MIME_OGG);

        let v_meta = crate::sticker_meta::read(&v_webp).expect("reads video sticker EXIF");
        assert_eq!(v_meta.pack_name, "E2E Video Sound");
        assert_eq!(v_meta.emojis, vec!["🎬"]);
        assert!(!v_meta.pack_id.is_empty());
        assert_eq!(v_meta.sound_sha256, Some(audio_sha256_b64(&v_audio)));

        let mut v_reader = ogg::PacketReader::new(std::io::Cursor::new(&v_audio));
        let mut v_decoder =
            opus::Decoder::new(48_000, opus::Channels::Mono).expect("creates opus decoder");
        let mut v_pcm = vec![0i16; 5760];
        let mut v_decoded = 0usize;
        let mut v_idx = 0usize;
        while let Some(packet) = v_reader.read_packet().expect("reads video ogg packet") {
            if v_idx >= 2 && !packet.data.is_empty() {
                let n = v_decoder
                    .decode(&packet.data, &mut v_pcm, false)
                    .expect("decodes video opus packet");
                assert!(n > 0);
                v_decoded += 1;
            }
            v_idx += 1;
        }
        assert!(v_decoded > 0, "expected decoded Opus frames from video sticker");
        println!(
            "Video audio sticker OK: webp={}B, ogg={}B, decoded_opus_frames={}, sound_sha256={}",
            v_webp.len(),
            v_audio.len(),
            v_decoded,
            v_meta.sound_sha256.as_deref().unwrap_or("")
        );

        // 2. Static PNG + WAV with empty emojis -> defaults to ["🔊"]
        let png_path = dir.path().join("static.png");
        std::fs::write(&png_path, png(128, 128, false)).expect("writes png");
        let wav_path = dir.path().join("tone.wav");
        let status = crate::ffmpeg::command()
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=520:duration=1.2",
                "-ac",
                "1",
            ])
            .arg(&wav_path)
            .status()
            .expect("runs ffmpeg to generate wav");
        assert!(status.success(), "ffmpeg failed generating wav");

        let (s_webp, s_animated, s_audio) = make_media(
            &png_path,
            StickerSourceKind::Static,
            StickerCrop::centered(128, 128),
            false,
            0.0,
            2.0,
            1.2,
            true,
            Some(&wav_path),
            false,
            "",
            &[],
        )
        .expect("builds static audio sticker with empty emojis");
        assert!(!s_animated);
        let s_audio = s_audio.expect("static audio sticker must contain audio bytes");
        assert!(s_audio.starts_with(b"OggS"));
        assert!(s_audio.windows(8).take(64).any(|w| w == &b"OpusHead"[..]));
        assert!(s_audio.len() <= MAX_STICKER_AUDIO_BYTES);

        let s_meta = crate::sticker_meta::read(&s_webp).expect("reads static sticker EXIF");
        assert_eq!(s_meta.emojis, vec!["🔊"]);
        assert!(!s_meta.pack_id.is_empty());
        assert_eq!(s_meta.sound_sha256, Some(audio_sha256_b64(&s_audio)));

        let mut s_reader = ogg::PacketReader::new(std::io::Cursor::new(&s_audio));
        let mut s_decoder =
            opus::Decoder::new(48_000, opus::Channels::Mono).expect("creates opus decoder");
        let mut s_pcm = vec![0i16; 5760];
        let mut s_decoded = 0usize;
        let mut s_idx = 0usize;
        while let Some(packet) = s_reader.read_packet().expect("reads static ogg packet") {
            if s_idx >= 2 && !packet.data.is_empty() {
                let n = s_decoder
                    .decode(&packet.data, &mut s_pcm, false)
                    .expect("decodes static opus packet");
                assert!(n > 0);
                s_decoded += 1;
            }
            s_idx += 1;
        }
        assert!(s_decoded > 0, "expected decoded Opus frames from static sticker");
        println!(
            "Static audio sticker OK: webp={}B, ogg={}B, decoded_opus_frames={}, emojis={:?}",
            s_webp.len(),
            s_audio.len(),
            s_decoded,
            s_meta.emojis
        );
    }
}
