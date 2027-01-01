//! Persistent page renderers for the document reader.
use std::path::Path;
pub const QUICK_LIMIT: usize = 500;

/// True when the native PDF renderer hides `/Highlight`, `/Underline`, `/StrikeOut`,
/// and `/Ink` annotations in memory so the interactive annotation layer owns them exclusively.
pub fn hides_markup() -> bool {
    #[cfg(target_os = "linux")]
    {
        native::hides_markup()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[derive(Default, Clone)]
pub struct Renderers {
    #[cfg(target_os = "linux")]
    idle: std::sync::Arc<std::sync::Mutex<Vec<native::Document>>>,
}

impl Renderers {
    pub fn layout(&self, path: &Path, anchor: Option<usize>) -> Option<Vec<(f32, f32)>> {
        #[cfg(target_os = "linux")]
        {
            let cached = self.idle.lock().unwrap().pop();
            let mut doc = cached.or_else(|| native::Document::open(path))?;
            let sizes = doc.sizes(anchor)?;
            self.idle.lock().unwrap().push(doc);
            Some(sizes)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (path, anchor);
            None
        }
    }

    #[cfg(target_os = "linux")]
    pub fn tile(&self, path: &Path, tile: crate::tiles::Tile) -> Option<image::RgbaImage> {
        let cached = self.idle.lock().unwrap().pop();
        let mut doc = cached.or_else(|| native::Document::open(path))?;
        let result = doc.region(tile.page, tile.bounds(), [tile.width, tile.height], true);
        self.idle.lock().unwrap().push(doc);
        result
    }
    pub fn render(
        &self,
        path: &Path,
        key: (u32, u8),
        width: u32,
        small: bool,
        ratio: f32,
    ) -> crate::engine::Result<image::RgbaImage> {
        #[cfg(target_os = "linux")]
        {
            // Each in-flight job has exclusive use of its own Poppler document.
            // Return it to this tab's pool without holding the lock during I/O.
            let cached = self.idle.lock().unwrap().pop();
            if let Some(mut doc) = cached.or_else(|| native::Document::open(path)) {
                let result = doc.draw(key, width, small, ratio);
                self.idle.lock().unwrap().push(doc);
                if let Some(image) = result {
                    return Ok(image);
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = ratio;
        let image = if small {
            crate::pdf::render(path, key, width)?
        } else {
            crate::pdf::render_width(path, key, width)?
        };
        Ok(image.into_rgba8())
    }
}

#[cfg(target_os = "linux")]
mod native {
    use super::*;
    use std::{
        ffi::{CString, c_char, c_void},
        os::unix::ffi::OsStrExt,
        ptr::NonNull,
    };

    unsafe extern "C" {
        fn fs_pdf_init(library: *const c_char) -> i32;
        fn fs_pdf_has_hide_markup() -> i32;
        fn fs_pdf_open(path: *const c_char) -> *mut c_void;
        fn fs_pdf_count(doc: *mut c_void) -> i32;
        fn fs_pdf_size(doc: *mut c_void, index: i32, w: *mut f64, h: *mut f64) -> i32;
        fn fs_pdf_close(doc: *mut c_void);
        fn fs_pdf_draw(
            doc: *mut c_void,
            index: i32,
            width: i32,
            height: i32,
            full_w: i32,
            full_h: i32,
            x: i32,
            y: i32,
            hide_markup: i32,
            rgba: *mut u8,
        ) -> i32;
    }

    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

    fn ensure_init() -> bool {
        *AVAILABLE.get_or_init(|| {
            let library = crate::runtime::file("libpoppler-glib.so.8");
            CString::new(library.as_os_str().as_bytes())
                .is_ok_and(|name| unsafe { fs_pdf_init(name.as_ptr()) != 0 })
        })
    }

    pub fn hides_markup() -> bool {
        ensure_init() && unsafe { fs_pdf_has_hide_markup() != 0 }
    }

    pub struct Document(NonNull<c_void>);
    // One owner per handle. No document or page is accessed concurrently.
    unsafe impl Send for Document {}
    impl Drop for Document {
        fn drop(&mut self) {
            unsafe { fs_pdf_close(self.0.as_ptr()) }
        }
    }

    impl Document {
        pub fn open(path: &Path) -> Option<Self> {
            let path = CString::new(std::path::absolute(path).ok()?.as_os_str().as_bytes()).ok()?;
            if !ensure_init() {
                return None;
            }
            NonNull::new(unsafe { fs_pdf_open(path.as_ptr()) }).map(Self)
        }

        pub fn sizes(&mut self, anchor: Option<usize>) -> Option<Vec<(f32, f32)>> {
            let count = unsafe { fs_pdf_count(self.0.as_ptr()) };
            if !(1..=1_000_000).contains(&count) {
                return None;
            }
            let size = |index| {
                let (mut w, mut h) = (0., 0.);
                let ok = unsafe { fs_pdf_size(self.0.as_ptr(), index, &mut w, &mut h) };
                (ok != 0).then_some((w as f32, h as f32))
            };
            if let Some(anchor) = anchor.filter(|_| count as usize > super::QUICK_LIMIT) {
                // Exact visible page and its neighbors, provisional sizes elsewhere.
                let mut sizes = vec![size(0)?; count as usize];
                let anchor = anchor.min(sizes.len() - 1);
                for i in anchor.saturating_sub(2)..(anchor + 4).min(sizes.len()) {
                    sizes[i] = size(i as i32)?;
                }
                return Some(sizes);
            }
            (0..count).map(size).collect()
        }
        pub fn draw(
            &mut self,
            (page, rotation): (u32, u8),
            target: u32,
            small: bool,
            ratio: f32,
        ) -> Option<image::RgbaImage> {
            let ratio = ratio.clamp(0.25, 4.);
            let mut w = target as f32;
            if small {
                w *= ratio.min(1.);
            }
            let mut h = w / ratio;
            if rotation % 2 == 1 {
                std::mem::swap(&mut w, &mut h);
            }
            let (w, h) = (w.round() as u32, h.round() as u32);
            if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 6_100_000 {
                return None;
            }
            let image = self.region(page, [0, 0, w, h], [w, h], !small)?;
            Some(match rotation % 4 {
                1 => image::imageops::rotate90(&image),
                2 => image::imageops::rotate180(&image),
                3 => image::imageops::rotate270(&image),
                _ => image,
            })
        }
        pub fn region(
            &mut self,
            page: u32,
            [x, y, w, h]: [u32; 4],
            [full_w, full_h]: [u32; 2],
            hide_markup: bool,
        ) -> Option<image::RgbaImage> {
            if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 6_100_000 {
                return None;
            }
            let index = i32::try_from(page.checked_sub(1)?).ok()?;
            let mut data = vec![255; w as usize * h as usize * 4];
            // The dimensions above bound both the stride and pixel count to i32.
            // Cairo releases its surface before returning this buffer to Rust.
            if unsafe {
                fs_pdf_draw(
                    self.0.as_ptr(),
                    index,
                    w as i32,
                    h as i32,
                    full_w as i32,
                    full_h as i32,
                    x as i32,
                    y as i32,
                    i32::from(hide_markup),
                    data.as_mut_ptr(),
                )
            } == 0
            {
                return None;
            }
            let image = image::RgbaImage::from_raw(w, h, data)?;
            Some(image)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_preserves_page_orientation_and_opaque_pixels() {
        let path = crate::engine::resolve_sample("scan-pack.pdf").unwrap();
        let pool = Renderers::default();
        let normal = pool.render(&path, (1, 0), 306, false, 8.5 / 11.).unwrap();
        let rotated = pool.render(&path, (1, 1), 396, true, 11. / 8.5).unwrap();
        assert_eq!(normal.dimensions(), (306, 396));
        assert_eq!(rotated.dimensions(), (396, 306));
        assert!(normal.pixels().all(|p| p[3] == 255));
        assert!(normal.pixels().any(|p| p[0] < 80));
        assert_eq!(rotated, image::imageops::rotate90(&normal));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn long_document_resumes_at_exact_size_then_refines_other_pages() {
        use lopdf::{Document, Object, dictionary};
        let mut pdf = Document::with_version("1.5");
        let pages = pdf.new_object_id();
        let count = QUICK_LIMIT as i64 + 5;
        let kids:Vec<Object>=(0..count).map(|i| {
            pdf.add_object(dictionary! {
                "Type"=>"Page", "Parent"=>pages, "MediaBox"=>vec![0.into(),0.into(),(500+i).into(),800.into()]
            }).into()
        }).collect();
        pdf.objects.insert(
            pages,
            dictionary! {"Type"=>"Pages","Kids"=>kids,"Count"=>count}.into(),
        );
        let root = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
        pdf.trailer.set("Root", root);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mixed.pdf");
        pdf.save(&path).unwrap();
        let pool = Renderers::default();
        let first = pool.layout(&path, Some(400)).unwrap();
        assert_eq!(first[399..402], [(899., 800.), (900., 800.), (901., 800.)]);
        assert_eq!(first[100], first[0]);
        let exact = pool.layout(&path, None).unwrap();
        assert_eq!(exact[100], (600., 800.));
        assert_eq!(first[400], exact[400]);
    }
}
