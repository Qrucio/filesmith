use crate::engine::*;
use std::path::Path;
use std::process::Command;
pub fn input(path: &Path) -> Command {
    let mut c = command("ffmpeg");
    c.args([
        "-nostdin",
        "-v",
        "error",
        "-protocol_whitelist",
        "file,pipe",
        "-i",
    ])
    .arg(path);
    c
}

pub fn waveform(path: &Path) -> Result<image::RgbaImage> {
    let mut c = input(path);
    let wf = "[0:a:0]aformat=channel_layouts=mono,aresample=6000,showwavespic=s=1400x320:colors=white:draw=full:filter=peak,format=rgba,alphaextract[wave]";
    c.args([
        "-filter_complex",
        wf,
        "-map",
        "[wave]",
        "-frames:v",
        "1",
        "-pix_fmt",
        "gray",
        "-f",
        "rawvideo",
        "-",
    ]);
    // Bake rounded bars at roughly twice display density off the UI thread.
    // A seven-pixel stride leaves 200 distinct peaks even in a narrow window.
    let image =
        image::GrayImage::from_raw(1400, 320, run(&mut c)?).ok_or("Invalid waveform dimensions")?;
    let mut bars = image::RgbaImage::new(1400, 320);
    let peaks: Vec<_> = (0..1400)
        .step_by(7)
        .map(|x| {
            (0..160)
                .find(|&y| (x..x + 7).any(|i| image.get_pixel(i, y).0[0] > 0))
                .map_or(0, |y| 160 - y)
        })
        .collect();
    let max = peaks.iter().max().copied().unwrap_or(0).max(1);
    for (i, peak) in peaks.into_iter().enumerate() {
        let height = (peak * 140 / max).max(3);
        for y in 160 - height..160 + height {
            let end = (y - (160 - height)).min(159 + height - y);
            for x in 0..5 {
                let alpha = match (end, x) {
                    (0, 0 | 4) => 32,
                    (0, 1 | 3) | (1, 0 | 4) => 195,
                    _ => 255,
                };
                bars.put_pixel(i as u32 * 7 + x + 1, y, image::Rgba([255, 255, 255, alpha]));
            }
        }
    }
    Ok(bars)
}
