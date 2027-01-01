//! Optional first frame for cold H.264 opens. mpv still owns the playback clock,
//! audio, seeking, subtitles and every frame after this one.
use crate::engine;
use mp4::{Mp4Reader, TrackType};
use openh264::{
    OpenH264API,
    decoder::{Decoder, DecoderConfig},
    formats::YUVSource,
};
use std::{fs::File, io::BufReader, path::Path};

pub fn first_frame(path: &Path) -> Option<image::RgbaImage> {
    if !matches!(engine::extension(path).as_str(), "mp4" | "m4v" | "mov") {
        return None;
    }
    // Corrupt sample tables can panic in mp4. A preview failure must not
    // prevent the normal demuxer from opening the file.
    std::panic::catch_unwind(|| decode(path)).ok().flatten()
}

fn decode(path: &Path) -> Option<image::RgbaImage> {
    let file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut reader = Mp4Reader::read_header(BufReader::new(file), len).ok()?;
    let mut tracks = reader
        .tracks()
        .values()
        .filter(|t| matches!(t.track_type(), Ok(TrackType::Video)));
    let track = tracks.next()?;
    if tracks.next().is_some()
        || !track.trafs.is_empty()
        || track.width().max(track.height()) > 4096
    {
        return None;
    }
    let table = &track.trak.mdia.minf.stbl;
    let avc = &table.stsd.avc1.as_ref()?.avcc;
    let size = match table.stsz.sample_size {
        0 => *table.stsz.sample_sizes.first()?,
        size => size,
    };
    if avc.length_size_minus_one != 3
        || !(1..=8 * 1024 * 1024).contains(&size)
        || table.stts.entries.first()?.sample_count == 0
    {
        return None;
    }
    let m = &track.trak.tkhd.matrix;
    let rotation = match (m.a, m.b, m.c, m.d) {
        (65536, 0, 0, 65536) => 0,
        (0, 65536, -65536, 0) => 1,
        (-65536, 0, 0, -65536) => 2,
        (0, -65536, 65536, 0) => 3,
        _ => return None,
    };
    let id = track.track_id();
    let mut packet = Vec::new();
    for nal in [
        track.sequence_parameter_set().ok()?,
        track.picture_parameter_set().ok()?,
    ] {
        packet.extend_from_slice(&[0, 0, 0, 1]);
        packet.extend_from_slice(nal);
    }
    let sample = reader.read_sample(id, 1).ok()??;
    if !sample.is_sync {
        return None;
    }
    let mut data = sample.bytes.as_ref();
    while !data.is_empty() {
        let len = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
        data = &data[4..];
        packet.extend_from_slice(&[0, 0, 0, 1]);
        packet.extend_from_slice(data.get(..len)?);
        data = &data[len..];
    }
    // Use the OpenH264 2.6 ABI only. Missing codec falls through to mpv.
    let api =
        unsafe { OpenH264API::from_blob_path_unchecked(crate::runtime::file("libopenh264.so.8")) }
            .ok()?;
    let mut decoder = Decoder::with_api_config(api, DecoderConfig::new()).ok()?;
    let frame = decoder.decode(&packet).ok()??;
    let (w, h) = frame.dimensions();
    if w.checked_mul(h)? > 9_000_000 {
        return None;
    }
    let mut pixels = image::RgbaImage::new(w as u32, h as u32);
    frame.write_rgba8(pixels.as_mut());
    Some(match rotation {
        1 => image::imageops::rotate90(&pixels),
        2 => image::imageops::rotate180(&pixels),
        3 => image::imageops::rotate270(&pixels),
        _ => pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cold_preview_handles_missing_and_nonvideo_inputs() {
        assert!(first_frame(Path::new("/missing/movie.mp4")).is_none());
        assert!(first_frame(&engine::resolve_sample("afterglow.flac").unwrap()).is_none());
    }
    #[test]
    fn first_frame_has_expected_orientation() {
        if unsafe { libloading::Library::new("libopenh264.so.8") }.is_err() {
            return;
        }
        let path = engine::resolve_sample("ridge-clip.mp4").unwrap();
        let image = first_frame(&path).expect("H.264 first frame");
        assert_eq!(image.dimensions(), (1280, 720));
        assert!(image.pixels().all(|p| p[3] == 255));
    }
}
