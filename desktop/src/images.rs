use crate::engine::*;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use std::path::Path;
pub fn supported(path: &Path) -> bool {
    ImageFormat::from_path(path).is_ok_and(|f| f.reading_enabled())
}

pub fn decode_source(src: &Path) -> Result<DynamicImage> {
    if matches!(extension(src).as_str(), "jpg" | "jpeg")
        && let Some(im) = jpeg(src)
    {
        return Ok(im);
    }
    if supported(src) {
        let mut reader = ImageReader::open(src)?.with_guessed_format()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(32768);
        limits.max_image_height = Some(32768);
        reader.limits(limits);
        let mut decoder = reader.into_decoder()?;
        let orientation = decoder.orientation()?;
        let mut im = DynamicImage::from_decoder(decoder)?;
        im.apply_orientation(orientation);
        Ok(im)
    } else {
        decode_bytes(run(crate::media::input(src).args([
            "-frames:v",
            "1",
            "-c:v",
            "pam",
            "-pix_fmt",
            "rgba",
            "-f",
            "image2pipe",
            "-",
        ]))?)
    }
}
pub fn rotate(im: DynamicImage, r: u8) -> DynamicImage {
    match r % 4 {
        1 => im.rotate90(),
        2 => im.rotate180(),
        3 => im.rotate270(),
        _ => im,
    }
}

// Decode straight to the texture's pixel layout. Keep the general image
// reader for uncommon colour spaces, orientation errors and oversized files.
fn jpeg(src: &Path) -> Option<DynamicImage> {
    use zune_jpeg::{
        JpegDecoder,
        zune_core::{colorspace::ColorSpace, options::DecoderOptions},
    };
    let file = std::io::BufReader::new(std::fs::File::open(src).ok()?);
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(32768)
        .set_max_height(32768);
    let mut decoder = JpegDecoder::new_with_options(file, options);
    decoder.decode_headers().ok()?;
    let (w, h) = decoder.output_dimensions()?;
    if w.checked_mul(h)? > 64_000_000
        || !matches!(
            decoder.input_colorspace()?,
            ColorSpace::YCbCr | ColorSpace::RGB
        )
    {
        return None;
    }
    let orientation = decoder
        .exif()
        .and_then(|exif| image::metadata::Orientation::from_exif_chunk(exif));
    let mut im = DynamicImage::ImageRgba8(image::RgbaImage::from_raw(
        w as u32,
        h as u32,
        decoder.decode().ok()?,
    )?);
    if let Some(orientation) = orientation {
        im.apply_orientation(orientation);
    }
    Some(im)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn jpeg_keeps_exif_orientation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        let mut data = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut data)
            .encode(&[180; 96], 8, 4, image::ExtendedColorType::Rgb8)
            .unwrap();
        let exif=b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        data.splice(2..2, exif.iter().copied());
        std::fs::write(&path, data).unwrap();
        let im = jpeg(&path).unwrap();
        assert_eq!((im.width(), im.height()), (4, 8));
    }
}
