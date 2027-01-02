use crate::{images, pdf, writing};
use image::DynamicImage;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Image,
    Text,
    Pdf,
    Audio,
    Video,
    Archive,
}

impl Kind {
    pub fn of(p: &Path) -> Result<Self> {
        let ext = extension(p);
        Ok(match ext.as_str() {
            "pdf" => Self::Pdf,
            "zip" => Self::Archive,
            "md" | "markdown" | "mdown" | "mkd" | "txt" | "html" | "htm" | "docx" | "log"
            | "csv" | "tsv" => Self::Text,
            "flac" | "wav" | "oga" | "mka" | "weba" | "mp3" | "opus" | "ogg" | "m4a" | "aac"
            | "aiff" | "wma" | "alac" => Self::Audio,
            "mp4" | "mov" | "webm" | "mkv" | "m4v" | "avi" | "mpeg" | "mpg" | "ts" | "m2ts"
            | "ogv" | "flv" | "m2v" | "3gp" | "wmv" => Self::Video,
            "avif" | "heic" | "heif" => Self::Image,
            _ if crate::syntax::Lang::from_path(p).is_some() => Self::Text,
            _ if images::supported(p) => Self::Image,
            _ => return Err(format!("Unsupported file type: {ext}").into()),
        })
    }
}
pub fn extension(p: &Path) -> String {
    p.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1000.0;
    const MB: f64 = KB * 1000.0;
    const GB: f64 = MB * 1000.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        if b >= 10.0 * MB {
            format!("{:.1} MB", b / MB)
        } else {
            format!("{:.2} MB", b / MB)
        }
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[derive(Default)]
pub struct MediaInfo {
    pub duration: f64,
    pub sample_rate: u32,
    pub channels: u32,
    pub audio_codec: String,
    pub file_size: u64,
    pub has_alpha: bool,
    pub chapters: Vec<(f64, String)>,
}
pub struct DocumentData {
    pub kind: Kind,
    pub info: MediaInfo,
    pub pages: Vec<(u32, u8)>,
    pub loop_play: bool,
}
impl DocumentData {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            info: MediaInfo::default(),
            pages: vec![],
            loop_play: false,
        }
    }
    pub fn duration(&self) -> f64 {
        self.info.duration
    }
}
pub struct Loaded {
    pub data: DocumentData,
    pub text_doc: Option<writing::LoadedText>,
    pub large_doc: Option<crate::large_text::LargeDoc>,
    pub explorer: Option<crate::explorer::Explorer>,
    pub initial_preview: Option<(image::RgbaImage, String)>,
    pub pdf_meta: Option<pdf::PdfMeta>,
    pub pdf_provisional: bool,
    pub pdf_ratios: Vec<f32>,
    pub archive: Option<crate::archive::ArchiveIndex>,
}
pub fn load(
    path: &Path,
    kind: Kind,
    renderers: &crate::pdf_raster::Renderers,
    anchor: usize,
) -> Result<Loaded> {
    let mut data = DocumentData::new(kind);
    data.info.file_size = std::fs::metadata(path)?.len();
    let (
        mut text_doc,
        mut large_doc,
        mut explorer,
        mut initial_preview,
        mut pdf_meta,
        mut pdf_ratios,
        mut archive,
    ) = (None, None, None, None, None, Vec::new(), None);
    let mut pdf_provisional = false;
    match kind {
        Kind::Pdf => {
            let (pages, ratios, meta) = if let Some(sizes) = renderers.layout(path, Some(anchor)) {
                pdf_provisional = sizes.len() > crate::pdf_raster::QUICK_LIMIT;
                let ratios = sizes.iter().map(|(w, h)| (w / h).clamp(0.25, 4.)).collect();
                let pages = (1..=sizes.len() as u32).map(|i| (i, 0)).collect();
                (
                    pages,
                    ratios,
                    pdf::PdfMeta {
                        sizes,
                        ..Default::default()
                    },
                )
            } else {
                pdf::inspect(path)?
            };
            data.pages = pages;
            pdf_ratios = ratios;
            pdf_meta = Some(meta);
        }
        Kind::Text => {
            let fmt = writing::TextFormat::from_path(path);
            if fmt.lang().is_some() {
                explorer = crate::explorer::Explorer::for_code_file(path);
            }
            let loaded = writing::read_text(path, &extension(path))?;
            if !loaded.format.is_rich() && data.info.file_size > writing::LARGE_TEXT_THRESHOLD {
                large_doc = Some(crate::large_text::LargeDoc::from_string(
                    loaded.content,
                    loaded.format.lang(),
                ));
            } else {
                text_doc = Some(loaded);
            }
        }
        Kind::Image => {
            let im = images::decode_source(path)?;
            let info = format!("{} × {} px", im.width(), im.height());
            let rgba = im.into_rgba8();
            data.info.has_alpha = rgba.pixels().any(|p| p[3] < 255);
            initial_preview = Some((rgba, info));
        }
        Kind::Archive => {
            archive = Some(crate::archive::ArchiveIndex::read(path)?);
        }
        Kind::Audio | Kind::Video => unreachable!(),
    }
    Ok(Loaded {
        data,
        text_doc,
        large_doc,
        explorer,
        initial_preview,
        pdf_meta,
        pdf_provisional,
        pdf_ratios,
        archive,
    })
}
pub fn command(name: &str) -> Command {
    #[cfg(target_os = "linux")]
    let name = crate::runtime::file(name);
    let mut c = Command::new(name);
    #[cfg(target_os = "linux")]
    {
        // A worker can still be indexing a PDF or decoding a media frame
        // when the last window exits. Don't leave its helper running.
        use std::os::unix::process::CommandExt;
        let parent = std::process::id() as libc::pid_t;
        // Only async-signal-safe operations between fork and exec.
        unsafe {
            c.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::ECANCELED));
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    c.stdin(Stdio::null());
    c
}

pub fn run(c: &mut Command) -> Result<Vec<u8>> {
    let out = c
        .output()
        .map_err(|e| format!("Could not start {}: {e}", c.get_program().to_string_lossy()))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        let first = msg
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("Processing failed");
        return Err(first.chars().take(160).collect::<String>().into());
    }
    Ok(out.stdout)
}

pub fn decode_bytes(bytes: Vec<u8>) -> Result<DynamicImage> {
    Ok(image::load_from_memory(&bytes)?)
}

pub fn resolve_sample(name: &str) -> Result<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("samples").join(name));
            candidates.push(dir.join("../Resources/samples").join(name));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("public/samples").join(name));
    }
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../public/samples")
            .join(name),
    );
    for path in candidates {
        if path.is_file() {
            return Ok(path);
        }
    }
    let dir = std::env::temp_dir().join("filesmith-samples");
    std::fs::create_dir_all(&dir)?;
    let out = dir.join(name);
    let embedded: Option<&[u8]> = match name {
        "fjord-export.png" => {
            let target = dir.join("fjord-export.png");
            if !target.is_file() {
                let im =
                    image::load_from_memory(include_bytes!("../../public/samples/fjord.webp"))?;
                im.save(&target)?;
            }
            return Ok(target);
        }
        "ridge-clip.mp4" => Some(include_bytes!("../../public/samples/ridge-clip.mp4")),
        "afterglow.flac" => Some(include_bytes!("../../public/samples/afterglow.flac")),
        "scan-pack.pdf" => Some(include_bytes!("../../public/samples/scan-pack.pdf")),
        _ => None,
    };
    if let Some(bytes) = embedded {
        if !out.is_file()
            || std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0) != bytes.len() as u64
        {
            std::fs::write(&out, bytes)?;
        }
        return Ok(out);
    }
    Err(format!("Sample not found: {name}").into())
}
