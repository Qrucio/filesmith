use rune::{Pixels, SvgRasterOptions, svg_rgba_with_options};

fn raster(paths: &str) -> Pixels {
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" width=\"48\" height=\"48\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{paths}</svg>"
    );
    let opts = SvgRasterOptions::new(48);
    let px = Pixels::new();
    if let Ok((w, h, rgba)) = svg_rgba_with_options(svg.as_bytes(), &opts) {
        px.set(w, h, rgba);
    }
    px
}

pub struct Icons {
    pub menu: Pixels,
    pub link: Pixels,
    pub unwrap: Pixels,
    pub keyboard: Pixels,
    pub play: Pixels,
    pub pause: Pixels,
    pub rewind: Pixels,
    pub forward: Pixels,
    pub rotate_cw: Pixels,
    pub plus: Pixels,
    pub minus: Pixels,
    pub chevron_left: Pixels,
    pub chevron_right: Pixels,
    pub volume: Pixels,
    pub volume_x: Pixels,
    pub repeat: Pixels,
    pub shuffle: Pixels,
    pub queue: Pixels,
    pub sidebar: Pixels,
    pub outline: Pixels,
    pub info: Pixels,
    pub file_text: Pixels,
    pub folder: Pixels,
    pub search: Pixels,
    pub x: Pixels,
    pub image: Pixels,
    pub film: Pixels,
    pub audio_lines: Pixels,
    pub layers: Pixels,
    pub maximize: Pixels,
    pub minimize: Pixels,
    pub fit_page: Pixels,
    pub grid: Pixels,
    pub swap: Pixels,
    pub undo: Pixels,
    pub redo: Pixels,
    pub list: Pixels,
    pub list_ordered: Pixels,
    pub quote: Pixels,
    pub code: Pixels,
    pub code_block: Pixels,
    pub check: Pixels,
    pub save: Pixels,
    pub history: Pixels,
    pub pen: Pixels,
    pub highlighter: Pixels,
    pub eraser: Pixels,
    pub pointer: Pixels,
    pub underline: Pixels,
    pub strikethrough: Pixels,
    pub trash: Pixels,
    pub grip: Pixels,
    pub printer: Pixels,
    pub archive: Pixels,
    pub download: Pixels,
    pub shield_check: Pixels,
    pub lock: Pixels,
    pub arrow_up: Pixels,
    pub chevron_down: Pixels,
    pub chevron_up: Pixels,
    pub copy: Pixels,
    pub folder_plus: Pixels,
}

impl Icons {
    pub fn empty() -> Self {
        Self {
            menu: Pixels::new(),
            link: Pixels::new(),
            unwrap: Pixels::new(),
            keyboard: Pixels::new(),
            play: Pixels::new(),
            pause: Pixels::new(),
            rewind: Pixels::new(),
            forward: Pixels::new(),
            rotate_cw: Pixels::new(),
            plus: Pixels::new(),
            minus: Pixels::new(),
            chevron_left: Pixels::new(),
            chevron_right: Pixels::new(),
            volume: Pixels::new(),
            volume_x: Pixels::new(),
            shuffle: Pixels::new(),
            queue: Pixels::new(),
            repeat: Pixels::new(),
            sidebar: Pixels::new(),
            outline: Pixels::new(),
            info: Pixels::new(),
            file_text: Pixels::new(),
            folder: Pixels::new(),
            search: Pixels::new(),
            x: Pixels::new(),
            image: Pixels::new(),
            film: Pixels::new(),
            audio_lines: Pixels::new(),
            layers: Pixels::new(),
            maximize: Pixels::new(),
            minimize: Pixels::new(),
            fit_page: Pixels::new(),
            grid: Pixels::new(),
            swap: Pixels::new(),
            undo: Pixels::new(),
            redo: Pixels::new(),
            list: Pixels::new(),
            list_ordered: Pixels::new(),
            quote: Pixels::new(),
            code: Pixels::new(),
            code_block: Pixels::new(),
            check: Pixels::new(),
            save: Pixels::new(),
            history: Pixels::new(),
            pen: Pixels::new(),
            highlighter: Pixels::new(),
            eraser: Pixels::new(),
            pointer: Pixels::new(),
            underline: Pixels::new(),
            strikethrough: Pixels::new(),
            trash: Pixels::new(),
            grip: Pixels::new(),
            printer: Pixels::new(),
            archive: Pixels::new(),
            download: Pixels::new(),
            shield_check: Pixels::new(),
            lock: Pixels::new(),
            arrow_up: Pixels::new(),
            chevron_down: Pixels::new(),
            chevron_up: Pixels::new(),
            copy: Pixels::new(),
            folder_plus: Pixels::new(),
        }
    }

    pub fn load() -> Self {
        Self {
            menu: raster(r#"<path d="M3 5.5h18M3 12h18M3 18.5h18"/>"#),
            link: raster(
                r#"<path d="M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7"/>"#,
            ),
            unwrap: raster(r#"<path d="M3 6h18M3 12h13l-3-3m3 3-3 3M3 18h18"/>"#),
            keyboard: raster(
                r#"<rect x="2" y="5" width="20" height="14" rx="3"/><path d="M6 9h.1m3.9 0h.1m3.9 0h.1m3.9 0h.1M6 12h.1m3.9 0h.1m3.9 0h.1m3.9 0h.1M9 15h6"/>"#,
            ),
            play: raster(
                "<polygon points=\"7.5 4.8 19.5 12 7.5 19.2 7.5 4.8\" fill=\"#ffffff\" stroke=\"#ffffff\" stroke-width=\"1.4\"/>",
            ),
            pause: raster(
                "<rect x=\"6.2\" y=\"4.8\" width=\"4\" height=\"14.4\" rx=\"1.2\" fill=\"#ffffff\" stroke=\"none\"/><rect x=\"13.8\" y=\"4.8\" width=\"4\" height=\"14.4\" rx=\"1.2\" fill=\"#ffffff\" stroke=\"none\"/>",
            ),
            rewind: raster(
                "<path fill=\"#ffffff\" stroke-width=\"1.1\" d=\"M11.2 6.2 3.8 12l7.4 5.8V6.2Zm9.2 0L13 12l7.4 5.8V6.2Z\"/>",
            ),
            forward: raster(
                "<path fill=\"#ffffff\" stroke-width=\"1.1\" d=\"M3.6 6.2 11 12l-7.4 5.8V6.2Zm9.2 0 7.4 5.8-7.4 5.8V6.2Z\"/>",
            ),
            rotate_cw: raster("<path d=\"M21 12a9 9 0 1 1-3-6.7L21 8\"/><path d=\"M21 3v5h-5\"/>"),
            plus: raster("<path d=\"M5 12h14\"/><path d=\"M12 5v14\"/>"),
            minus: raster("<path d=\"M5 12h14\"/>"),
            chevron_left: raster("<path d=\"m15 18-6-6 6-6\"/>"),
            chevron_right: raster("<path d=\"m9 18 6-6-6-6\"/>"),
            volume: raster(
                "<polygon points=\"11 5 6 9 2 9 2 15 6 15 11 19 11 5\"/><path d=\"M15.54 8.46a5 5 0 0 1 0 7.07\"/><path d=\"M19.07 4.93a10 10 0 0 1 0 14.14\"/>",
            ),
            volume_x: raster(
                "<polygon points=\"11 5 6 9 2 9 2 15 6 15 11 19 11 5\"/><line x1=\"22\" y1=\"9\" x2=\"16\" y2=\"15\"/><line x1=\"16\" y1=\"9\" x2=\"22\" y2=\"15\"/>",
            ),
            shuffle: raster(
                r#"<path d="M3 6h2c5 0 8 12 13 12h3m-3-3 3 3-3 3M3 18h2c2 0 3-1.5 5-4m4-5c1.5-2 2-3 4-3h3m-3-3 3 3-3 3"/>"#,
            ),
            queue: raster(
                r#"<path d="M4 5h16M4 11h16M4 17h8"/><path fill="white" d="M16 15v6l5-3z"/>"#,
            ),
            repeat: raster(
                "<path d=\"m17 2 4 4-4 4\"/><path d=\"M3 11v-1a4 4 0 0 1 4-4h14\"/><path d=\"m7 22-4-4 4-4\"/><path d=\"M21 13v1a4 4 0 0 1-4 4H3\"/>",
            ),
            sidebar: raster(
                r#"<rect x="3" y="3" width="18" height="18" rx="3"/><path d="M9 3v18"/>"#,
            ),
            outline: raster(r#"<path d="M8 5h13M8 12h13M8 19h13M3 5h.5M3 12h.5M3 19h.5"/>"#),
            info: raster(r#"<circle cx="12" cy="12" r="9"/><path d="M12 11v5M12 7.5v.1"/>"#),
            file_text: raster(
                "<path d=\"M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z\"/><path d=\"M14 2v4a2 2 0 0 0 2 2h4\"/><path d=\"M10 9H8\"/><path d=\"M16 13H8\"/><path d=\"M16 17H8\"/>",
            ),
            folder: raster(
                "<path d=\"M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z\"/>",
            ),
            search: raster("<circle cx=\"11\" cy=\"11\" r=\"8\"/><path d=\"m21 21-4.3-4.3\"/>"),
            x: raster("<path d=\"M18 6 6 18\"/><path d=\"m6 6 12 12\"/>"),
            image: raster(
                "<rect width=\"18\" height=\"18\" x=\"3\" y=\"3\" rx=\"2\" ry=\"2\"/><circle cx=\"9\" cy=\"9\" r=\"2\"/><path d=\"m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21\"/>",
            ),
            film: raster(
                "<rect width=\"18\" height=\"18\" x=\"3\" y=\"3\" rx=\"2\"/><path d=\"M7 3v18\"/><path d=\"M17 3v18\"/><path d=\"M3 7.5h4\"/><path d=\"M3 12h18\"/><path d=\"M3 16.5h4\"/><path d=\"M17 7.5h4\"/><path d=\"M17 16.5h4\"/>",
            ),
            audio_lines: raster(
                "<path d=\"M2 10v3\"/><path d=\"M6 6v11\"/><path d=\"M10 3v18\"/><path d=\"M14 8v7\"/><path d=\"M18 5v13\"/><path d=\"M22 10v3\"/>",
            ),
            layers: raster(
                "<polygon points=\"12 2 2 7 12 12 22 7 12 2\"/><polyline points=\"2 17 12 22 22 17\"/><polyline points=\"2 12 12 17 22 12\"/>",
            ),
            maximize: raster(
                "<polyline points=\"15 3 21 3 21 9\"/><polyline points=\"9 21 3 21 3 15\"/><line x1=\"21\" y1=\"3\" x2=\"14\" y2=\"10\"/><line x1=\"3\" y1=\"21\" x2=\"10\" y2=\"14\"/>",
            ),
            minimize: raster(
                "<polyline points=\"4 14 10 14 10 20\"/><polyline points=\"20 10 14 10 14 4\"/><line x1=\"14\" y1=\"10\" x2=\"21\" y2=\"3\"/><line x1=\"3\" y1=\"21\" x2=\"10\" y2=\"14\"/>",
            ),
            fit_page: raster(
                r#"<rect x="5" y="2.5" width="14" height="19" rx="2"/><path d="M9 7h6M9 17h6"/>"#,
            ),
            grid: raster(
                r#"<rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/>"#,
            ),
            swap: raster(r#"<path d="M2 5v14M22 5v14M5 12h14M9 8l-4 4 4 4m6-8 4 4-4 4"/>"#),
            undo: raster(
                r#"<path d="M3 7v6h6"/><path d="M21 17a9 9 0 0 0-9-9 9 9 0 0 0-6 2.3L3 13"/>"#,
            ),
            redo: raster(
                r#"<path d="M21 7v6h-6"/><path d="M3 17a9 9 0 0 1 9-9 9 9 0 0 1 6 2.3L21 13"/>"#,
            ),
            list: raster(r#"<path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01"/>"#),
            list_ordered: raster(
                r#"<path d="M10 6h11M10 12h11M10 18h11M4 6h1v4M4 10h2M6 18H4c0-1 2-2 2-3s-1-1.5-2-1"/>"#,
            ),
            quote: raster(
                r#"<path d="M3 21c3 0 7-1 7-8V5c0-1.25-.75-2-2-2H4c-1.25 0-2 .75-2 1.97V11c0 1.25.75 2 2 2 1 0 1 0 1 1v1c0 1-1 2-2 2s-1 .008-1 1.03V20c0 1 0 1 1 1ZM15 21c3 0 7-1 7-8V5c0-1.25-.75-2-2-2h-4c-1.25 0-2 .75-2 1.97V11c0 1.25.75 2 2 2h.75c0 2.25.25 4-2.75 4v3c0 1 0 1 1 1Z"/>"#,
            ),
            code: raster(r#"<path d="m16 18 6-6-6-6M8 6l-6 6 6 6"/>"#),
            code_block: raster(
                r#"<rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="m10 9-3 3 3 3m4-6 3 3-3 3"/>"#,
            ),
            check: raster(r#"<path d="m4 12 5 5L20 6" stroke-width="2.4"/>"#),
            save: raster(
                r#"<path d="M15.2 3a2 2 0 0 1 1.4.6l3.8 3.8a2 2 0 0 1 .6 1.4V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2Z"/><path d="M17 21v-7a1 1 0 0 0-1-1H8a1 1 0 0 0-1 1v7M7 3v4a1 1 0 0 0 1 1h7"/>"#,
            ),
            history: raster(
                r#"<path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5"/><path d="M12 7v5l3 2"/>"#,
            ),
            pen: raster(
                r#"<path d="M12 20h9"/><path d="M16.5 3.5a2.12 2.12 0 1 1 3 3L7 19l-4 1 1-4Z"/>"#,
            ),
            highlighter: raster(
                r#"<path d="m9 11-6 6v3h9l3-3"/><path d="m22 12-4.6 4.6a2 2 0 0 1-2.8 0l-5.2-5.2a2 2 0 0 1 0-2.8L14 4"/>"#,
            ),
            eraser: raster(
                r#"<path d="m7 21-4.3-4.3c-1-1-1-2.5 0-3.4l9.6-9.6c1-1 2.5-1 3.4 0l5.6 5.6c1 1 1 2.5 0 3.4L13 21"/><path d="M22 21H7"/><path d="m5 11 9 9"/>"#,
            ),
            pointer: raster(
                r#"<path d="m4 4 7.07 17 2.51-7.39L21 11.07Z"/>"#,
            ),
            underline: raster(
                r#"<path d="M6 4v6a6 6 0 0 0 12 0V4"/><line x1="4" x2="20" y1="20" y2="20"/>"#,
            ),
            strikethrough: raster(
                r#"<path d="M16 4H9a3 3 0 0 0-2.83 4"/><path d="M14 12a4 4 0 0 1 0 8H6"/><line x1="4" x2="20" y1="12" y2="12"/>"#,
            ),
            trash: raster(
                r#"<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/>"#,
            ),
            grip: raster(
                r##"<circle cx="9" cy="6" r="1.35" fill="#ffffff" stroke="none"/><circle cx="15" cy="6" r="1.35" fill="#ffffff" stroke="none"/><circle cx="9" cy="12" r="1.35" fill="#ffffff" stroke="none"/><circle cx="15" cy="12" r="1.35" fill="#ffffff" stroke="none"/><circle cx="9" cy="18" r="1.35" fill="#ffffff" stroke="none"/><circle cx="15" cy="18" r="1.35" fill="#ffffff" stroke="none"/>"##,
            ),
            printer: raster(
                r#"<path d="M6 9V2h12v7"/><path d="M6 18H4a2 2 0 0 1-2-2v-5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2h-2"/><rect x="6" y="14" width="12" height="8" rx="1"/>"#,
            ),
            archive: raster(
                r#"<rect x="3" y="4" width="18" height="4.5" rx="1.2"/><path d="M5 8.5v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-10"/><path d="M10 13h4"/>"#,
            ),
            download: raster(
                r#"<path d="M12 4v11"/><path d="m7.5 11 4.5 4.5 4.5-4.5"/><path d="M4 19h16"/>"#,
            ),
            shield_check: raster(
                r#"<path d="M12 3 5 6v5.5c0 4.6 3 8.1 7 9.5 4-1.4 7-4.9 7-9.5V6l-7-3Z"/><path d="m9 12 2.2 2.2L15.5 10"/>"#,
            ),
            lock: raster(
                r#"<rect x="5" y="11" width="14" height="9.5" rx="2"/><path d="M8 11V8a4 4 0 0 1 8 0v3"/>"#,
            ),
            arrow_up: raster(
                r#"<path d="M12 19V5"/><path d="m6 11 6-6 6 6"/>"#,
            ),
            chevron_down: raster(
                r#"<path d="m6 9 6 6 6-6"/>"#,
            ),
            chevron_up: raster(
                r#"<path d="m6 15 6-6 6 6"/>"#,
            ),
            copy: raster(
                r#"<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>"#,
            ),
            folder_plus: raster(
                r#"<path d="M12 10v6M9 13h6"/><path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#,
            ),
        }
    }
}
