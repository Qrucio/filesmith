//! One libmpv client for the foreground tab. A scoped render worker services
//! video independently so synchronous property reads cannot hold up frames.
//! The renderer writes directly to the RGBA buffer consumed by Rune.
use super::*;
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    ptr::{null, null_mut},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
type Handle = *mut c_void;
#[repr(C)]
struct Param(c_int, Handle);
#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    userdata: u64,
    data: Handle,
}
#[repr(C)]
struct Hook {
    name: *const c_char,
    id: u64,
}
// Loading libmpv also loads the system codec stack. In particular, a second
// launch forwarding a PDF must be able to exit without paying for any of it.
macro_rules! mpv_api {
    ($(fn $name:ident($($arg:ident : $ty:ty),* $(,)?) $(-> $ret:ty)?;)*) => {
        struct Api {
            #[cfg(target_os = "linux")]
            _library: libloading::Library,
            $($name: unsafe extern "C" fn($($ty),*) $(-> $ret)?,)*
        }
        impl Api {
            #[cfg(target_os = "linux")]
            fn load() -> Result<Self, String> {
                let unavailable = |err: libloading::Error| {
                    let cause = std::error::Error::source(&err).unwrap_or(&err);
                    format!("Could not load the media player: {cause}")
                };
                // Resolve the complete ABI before creating the first client.
                // The library lives at least as long as all function pointers.
                unsafe {
                    let library = libloading::Library::new(crate::runtime::file("libmpv.so.2")).map_err(unavailable)?;
                    Ok(Self {
                        $($name: *library.get(stringify!($name).as_bytes()).map_err(unavailable)?,)*
                        _library: library,
                    })
                }
            }
            #[cfg(not(target_os = "linux"))]
            fn load() -> Result<Self,String> {
                #[link(name="mpv")]
                unsafe extern "C" { $(fn $name($($arg:$ty),*) $(-> $ret)?;)* }
                Ok(Self { $($name,)* })
            }
        }
    };
}
mpv_api! {
    fn mpv_create() -> Handle;
    fn mpv_initialize(h: Handle) -> c_int;
    fn mpv_set_option_string(h: Handle, k: *const c_char, v: *const c_char) -> c_int;
    fn mpv_get_property_string(h: Handle, k: *const c_char) -> *mut c_char;
    fn mpv_hook_add(h: Handle, userdata: u64, name: *const c_char, priority: c_int) -> c_int;
    fn mpv_hook_continue(h: Handle, id: u64) -> c_int;
    fn mpv_set_property_string(h: Handle, k: *const c_char, v: *const c_char) -> c_int;
    fn mpv_free(p: Handle);
    fn mpv_command_async(h: Handle, id: u64, args: *const *const c_char) -> c_int;
    fn mpv_set_wakeup_callback(h: Handle, cb: Option<extern "C" fn(Handle)>, ctx: Handle);
    fn mpv_wait_event(h: Handle, timeout: f64) -> *const Event;
    fn mpv_terminate_destroy(h: Handle);
    fn mpv_render_context_create(rc: *mut Handle, h: Handle, params: *mut Param) -> c_int;
    fn mpv_render_context_free(rc: Handle);
    fn mpv_render_context_set_update_callback(
        rc: Handle,
        cb: Option<extern "C" fn(Handle)>,
        ctx: Handle,
    );
    fn mpv_render_context_update(rc: Handle) -> u64;
    fn mpv_render_context_render(rc: Handle, params: *mut Param) -> c_int;
}

struct Client {
    api: &'static Api,
    h: Handle,
    rc: Handle,
    wake: Box<thread::Thread>,
}
extern "C" fn wake(p: Handle) {
    // Stable until the callback is unregistered and the context freed.
    unsafe { (&*p.cast::<thread::Thread>()).unpark() }
}
impl Drop for Client {
    fn drop(&mut self) {
        unsafe {
            if !self.rc.is_null() {
                (self.api.mpv_render_context_set_update_callback)(self.rc, None, null_mut());
                (self.api.mpv_render_context_free)(self.rc);
            }
            (self.api.mpv_set_wakeup_callback)(self.h, None, null_mut());
            (self.api.mpv_terminate_destroy)(self.h);
        }
    }
}
#[derive(Clone, Debug)]
pub struct Track {
    pub id: u32,
    pub subtitle: bool,
    pub lang: String,
    pub title: String,
}

struct Start {
    subtitle_position: i32,
    remote: bool,
    languages: [String; 2],
    delay: i32,
    path: PathBuf,
    video: bool,
    silent: bool,
    paused: bool,
    time: f64,
    rate: f32,
    volume: f32,
    muted: bool,
    repeat: bool,
    tracks: [String; 2],
    external_sub: Option<PathBuf>,
}
static API: std::sync::OnceLock<Result<Api, String>> = std::sync::OnceLock::new();

#[cfg(target_os = "linux")]
pub fn cold() -> bool {
    API.get().is_none()
}

impl Client {
    fn new(start: &Start) -> Result<Self, String> {
        let api = API.get_or_init(Api::load).as_ref().map_err(Clone::clone)?;
        let h = unsafe { (api.mpv_create)() };
        if h.is_null() {
            return Err("Could not create the mpv player".into());
        }
        let mut c = Self {
            api,
            h,
            rc: null_mut(),
            wake: Box::new(thread::current()),
        };
        let option = |k: &str, v: &str| {
            let (k, v) = (CString::new(k).unwrap(), CString::new(v).unwrap());
            if unsafe { (api.mpv_set_option_string)(h, k.as_ptr(), v.as_ptr()) } < 0 {
                Err(format!("mpv rejected {k:?}"))
            } else {
                Ok(())
            }
        };
        for (k, v) in [
            ("config", "no"),
            ("terminal", "no"),
            ("vo", "libmpv"),
            // The software VO advertises rotation support but applies the
            // rotated crop to unrotated pixels, which can abort the process.
            ("video-rotate", "no"),
            ("keep-open", "yes"),
            ("keep-open-pause", "yes"),
            ("audio-display", "no"),
            ("osc", "no"),
            ("load-scripts", "no"),
            // Prefix matching attaches "Episode 10.en.srt" to "Episode 1".
            // Exact still accepts language suffixes and subtitle directories.
            ("sub-auto", if start.remote { "no" } else { "exact" }),
            (
                "sub-file-paths",
                if cfg!(windows) {
                    "Subs;Subtitles;subs;subtitles"
                } else {
                    "Subs:Subtitles:subs:subtitles"
                },
            ),
            ("ytdl", "no"),
            ("pause", if start.paused { "yes" } else { "no" }),
            ("loop-file", if start.repeat { "inf" } else { "no" }),
        ] {
            option(k, v)?;
        }
        if start.remote {
            option("network-timeout", "20")?;
            option("tls-verify", "yes")?;
            option("cache", "yes")?;
            option("cache-pause-wait", "1")?;
        }
        for (name, lang) in ["alang", "slang"].into_iter().zip(&start.languages) {
            if lang == "no" && name == "slang" {
                option("sid", "no")?;
            } else if !lang.is_empty() {
                option(name, lang)?;
            }
        }
        // The controls are visible on mount. Keep the first subtitle clear
        // before the asynchronous layout callback can reach the decoder.
        if start.video {
            option("sub-pos", &start.subtitle_position.to_string())?;
        }
        if start.delay != 0 {
            option("sub-delay", &format!("{}", start.delay as f64 / 10.))?;
        }
        if !start.video {
            option("vid", "no")?;
        }
        if start.silent {
            option("ao", "null")?;
        }
        for (k, v) in ["aid", "sid"].into_iter().zip(&start.tracks) {
            if !v.is_empty() && !(k == "sid" && start.external_sub.is_some()) {
                option(k, v)?;
            }
        }
        option("volume", &(100. * start.volume).to_string())?;
        option("mute", if start.muted { "yes" } else { "no" })?;
        option("speed", &start.rate.to_string())?;
        if start.time > 0. {
            option("start", &start.time.to_string())?;
        }
        if unsafe { (api.mpv_initialize)(h) } < 0 {
            return Err("Could not initialize mpv".into());
        }
        unsafe {
            (api.mpv_set_wakeup_callback)(
                h,
                Some(wake),
                (&mut *c.wake as *mut thread::Thread).cast(),
            );
        }
        if start.video {
            if unsafe { (api.mpv_hook_add)(h, 0, c"on_preloaded".as_ptr(), 10) } < 0 {
                return Err("Could not register the video orientation hook".into());
            }
            let mut params = [Param(1, c"sw".as_ptr() as Handle), Param(0, null_mut())];
            unsafe {
                if (api.mpv_render_context_create)(&mut c.rc, h, params.as_mut_ptr()) < 0 {
                    return Err("Could not create video surface".into());
                }
                (api.mpv_render_context_set_update_callback)(
                    c.rc,
                    Some(wake),
                    (&mut *c.wake as *mut thread::Thread).cast(),
                );
            }
        }
        let file =
            CString::new(start.path.as_os_str().as_encoded_bytes()).map_err(|_| "Invalid path")?;
        let args = [c"loadfile".as_ptr(), file.as_ptr(), null()];
        if unsafe { (api.mpv_command_async)(h, 1, args.as_ptr()) } < 0 {
            return Err("Could not open file".into());
        }
        Ok(c)
    }
    fn command(&self, cmd: &str) {
        // Arguments are internal player commands, never shell input or filenames.
        let words: Vec<_> = cmd
            .split_whitespace()
            .map(|w| CString::new(w).unwrap())
            .collect();
        let args: Vec<_> = words.iter().map(|w| w.as_ptr()).chain([null()]).collect();
        // Use the same completion as sub-add. Sampling tracks at submission
        // can race the decoder and remember the previous language instead.
        let refresh = matches!(cmd, "cycle audio" | "cycle sub")
            || cmd.starts_with("set aid ")
            || cmd.starts_with("set sid ");
        unsafe {
            (self.api.mpv_command_async)(self.h, if refresh { 2 } else { 0 }, args.as_ptr());
        }
    }
    fn subtitle(&self, path: &std::path::Path) {
        let Ok(path) = CString::new(path.as_os_str().as_encoded_bytes()) else {
            return;
        };
        let args = [
            c"sub-add".as_ptr(),
            path.as_ptr(),
            c"select".as_ptr(),
            null(),
        ];
        unsafe {
            (self.api.mpv_command_async)(self.h, 2, args.as_ptr());
        }
    }
    fn get(&self, key: &str) -> String {
        let key = CString::new(key).unwrap();
        unsafe {
            let p = (self.api.mpv_get_property_string)(self.h, key.as_ptr());
            if p.is_null() {
                return String::new();
            }
            let value = CStr::from_ptr(p).to_string_lossy().into_owned();
            (self.api.mpv_free)(p.cast());
            value
        }
    }
    // At on_preloaded the demuxer has read the display matrix and decoding
    // hasn't started. Orient the pixels here, before scaling and subtitling.
    fn orient(&self) -> Result<(), String> {
        let count = self.get("track-list/count").parse::<usize>().unwrap_or(0);
        let mut angle = None;
        for i in 0..count.min(512) {
            let property = |name: &str| self.get(&format!("track-list/{i}/{name}"));
            if property("type") != "video" || property("albumart") == "yes" {
                continue;
            }
            let preferred = property("default") == "yes";
            if angle.is_none() || preferred {
                angle = property("demux-rotation").parse::<i32>().ok();
            }
            if preferred {
                break;
            }
        }
        let filter = match angle.unwrap_or(0).rem_euclid(360) {
            90 => c"lavfi=[transpose=clock]",
            180 => c"lavfi=[hflip,vflip]",
            270 => c"lavfi=[transpose=cclock]",
            _ => return Ok(()),
        };
        if unsafe { (self.api.mpv_set_property_string)(self.h, c"vf".as_ptr(), filter.as_ptr()) }
            < 0
        {
            return Err("Could not apply the video rotation".into());
        }
        Ok(())
    }
    fn chapters(&self) -> Vec<(f64, String)> {
        let count = self.get("chapter-list/count").parse::<usize>().unwrap_or(0);
        let mut chapters: Vec<_> = (0..count.min(4096))
            .filter_map(|i| {
                let at = self
                    .get(&format!("chapter-list/{i}/time"))
                    .parse::<f64>()
                    .ok()?;
                if !at.is_finite() {
                    return None;
                }
                let title = self.get(&format!("chapter-list/{i}/title"));
                let title = if title.trim().is_empty() {
                    format!("Chapter {}", i + 1)
                } else {
                    title.split_whitespace().collect::<Vec<_>>().join(" ")
                };
                // A demuxer can offset chapter zero by a negative audio preroll.
                Some((at.max(0.), title))
            })
            .collect();
        chapters.sort_by(|a, b| a.0.total_cmp(&b.0));
        chapters
    }

    fn tracks(&self) -> Vec<Track> {
        let count = self.get("track-list/count").parse::<usize>().unwrap_or(0);
        (0..count.min(512))
            .filter_map(|i| {
                let property = |name: &str| self.get(&format!("track-list/{i}/{name}"));
                let subtitle = match property("type").as_str() {
                    "audio" => false,
                    "sub" => true,
                    _ => return None,
                };
                let id = property("id").parse().ok()?;
                let lang = property("lang");
                let mut title = property("title");
                let language = match lang.to_lowercase().as_str() {
                    "eng" | "en" => "English",
                    "jpn" | "ja" => "Japanese",
                    "hin" | "hi" => "Hindi",
                    "kor" | "ko" => "Korean",
                    "chi" | "zho" | "zh" => "Chinese",
                    "spa" | "es" => "Spanish",
                    "fre" | "fra" | "fr" => "French",
                    "ger" | "deu" | "de" => "German",
                    "ita" | "it" => "Italian",
                    "por" | "pt" => "Portuguese",
                    "rus" | "ru" => "Russian",
                    _ => &lang,
                };
                if property("external") == "yes" && !lang.is_empty() {
                    title.clear();
                }
                if title.is_empty() {
                    title = language.to_owned();
                } else if !lang.is_empty()
                    && !title.to_lowercase().contains(&language.to_lowercase())
                {
                    title += &format!("  ·  {language}");
                }
                if title.is_empty() {
                    title = format!("Track {id}");
                }
                let codec = property("codec");
                if !codec.is_empty() {
                    title += &format!(
                        "  ·  {}",
                        if codec == "subrip" {
                            "SRT".into()
                        } else {
                            codec.to_uppercase()
                        }
                    );
                }
                Some(Track {
                    lang,
                    id,
                    subtitle,
                    title,
                })
            })
            .collect()
    }
    fn events(&self) -> Result<(bool, bool, bool), String> {
        let mut tracks_changed = false;
        let mut replied = false;
        let mut loaded = false;
        loop {
            let event = unsafe { &*(self.api.mpv_wait_event)(self.h, 0.) };
            match event.id {
                0 => return Ok((loaded, replied, tracks_changed)),
                5 if event.userdata == 2 => {
                    replied = true;
                    tracks_changed = true;
                }
                5 if event.userdata == 0 => replied = true,
                8 => loaded = true,
                25 => {
                    // MPV_EVENT_HOOK
                    let id = unsafe { (*event.data.cast::<Hook>()).id };
                    let result = self.orient();
                    let resumed = unsafe { (self.api.mpv_hook_continue)(self.h, id) };
                    result?;
                    if resumed < 0 {
                        return Err("Could not resume video loading".into());
                    }
                }
                7 if !event.data.is_null() && unsafe { *event.data.cast::<c_int>() } == 4 => {
                    return Err("mpv could not decode this file".into());
                }
                5 if event.userdata == 1 && event.error < 0 => {
                    return Err("mpv could not open this file".into());
                }
                _ => {}
            }
        }
    }
    #[cfg(any(test, target_os = "linux"))]
    fn frame(&self, w: u32, h: u32) -> Option<Vec<u8>> {
        let output = VideoOutput {
            rc: self.rc,
            api: self.api,
        };
        (w > 0 && h > 0 && output.needs_frame())
            .then(|| output.draw(w, h))
            .flatten()
    }
}

// Only the scoped renderer touches the software render context during playback.
// Its client outlives the scope and unregisters the callback before freeing it.
struct VideoOutput {
    rc: Handle,
    api: &'static Api,
}
// mpv software contexts have no thread affinity. Ownership moves to one thread.
unsafe impl Send for VideoOutput {}
impl VideoOutput {
    fn needs_frame(&self) -> bool {
        !self.rc.is_null() && (unsafe { (self.api.mpv_render_context_update)(self.rc) } & 1 != 0)
    }
    fn draw(&self, w: u32, h: u32) -> Option<Vec<u8>> {
        let mut size = [w as i32, h as i32];
        let mut stride = w as usize * 4;
        let mut pixels = vec![0u8; stride * h as usize];
        // MPV_RENDER_PARAM_SW_SIZE, FORMAT, STRIDE (size_t*) and POINTER.
        let mut p = [
            Param(17, size.as_mut_ptr().cast()),
            Param(18, c"rgb0".as_ptr() as Handle),
            Param(19, (&mut stride as *mut usize).cast()),
            Param(20, pixels.as_mut_ptr().cast()),
            Param(0, null_mut()),
        ];
        if unsafe { (self.api.mpv_render_context_render)(self.rc, p.as_mut_ptr()) } < 0 {
            return None;
        }
        for px in pixels.chunks_exact_mut(4) {
            px[3] = 255;
        }
        Some(pixels)
    }
}

enum Request {
    Control(String),
    Subtitle(PathBuf),
}
pub struct Playback {
    send: mpsc::Sender<Request>,
    worker: thread::Thread,
}
impl Playback {
    pub fn subtitle(&self, path: PathBuf) {
        let _ = self.send.send(Request::Subtitle(path));
        self.worker.unpark();
    }

    pub fn command(&self, cmd: &str) {
        let _ = self.send.send(Request::Control(cmd.into()));
        self.worker.unpark();
    }
}
pub fn start(s: &mut State, autoplay: bool) {
    let (Some(handle), Some(d)) = (s.handle.clone(), s.doc()) else {
        return;
    };
    if !matches!(d.kind(), Kind::Audio | Kind::Video) {
        return;
    }
    if d.video.torrent.is_some() && d.video.url.is_none() {
        return;
    }
    let silent = rune::is_headless();
    let playing = autoplay && !silent;
    let start = Start {
        subtitle_position: viewer::subtitle_position(s.stage_height.get()),
        remote: d.video.remote(),
        languages: d.video.languages.clone(),
        delay: d.video.delay,
        path: d
            .video
            .url
            .as_ref()
            .map(PathBuf::from)
            .or_else(|| d.path.clone())
            .unwrap(),
        video: d.kind() == Kind::Video,
        silent,
        paused: !playing,
        time: d.time,
        rate: d.playback_rate,
        repeat: s.repeat_mode(d) == viewer::Repeat::Track,
        volume: s.player.gain(),
        muted: s.player.gain() == 0.,
        tracks: d.tracks.clone(),
        external_sub: d.external_sub.clone(),
    };
    let (send, recv) = mpsc::channel();
    let generation = s.generation;
    let join = thread::Builder::new().name("mpv".into()).spawn(move || {
        if let Err(err) = play(&start, recv, &handle, generation) {
            handle.update(move |s: &mut State, _: &mut Tx| {
                if s.generation == generation {
                    s.playback = None;
                    s.playing = false;
                    if let Some(d) = s.doc_mut() {
                        d.loading = false;
                        d.error = Some(if start.remote {
                            "Stream unavailable. Check the address, connection and source."
                                .to_owned()
                        } else {
                            err
                        });
                    }
                }
            });
        }
    });
    match join {
        Ok(worker) => {
            // A fast tab switch can precede the first decoder update.
            s.playing = playing;
            s.playback = Some(Playback {
                send,
                worker: worker.thread().clone(),
            })
        }
        Err(e) => {
            let d = s.doc_mut().unwrap();
            d.loading = false;
            d.error = Some(e.to_string());
        }
    }
}
fn play(
    start: &Start,
    recv: mpsc::Receiver<Request>,
    handle: &AppHandle<State>,
    generation: u64,
) -> Result<(), String> {
    let c = Client::new(start)?;
    let rendered = AtomicBool::new(false);
    if !start.video {
        return control(&c, start, recv, handle, generation, &rendered, None);
    }
    // Synchronous client queries can block while mpv waits for its video
    // output. A dedicated consumer must keep acknowledging frame requests.
    thread::scope(|scope| {
        let (send, dimensions) = mpsc::channel();
        let output = VideoOutput {
            api: c.api,
            rc: c.rc,
        };
        let flag = &rendered;
        let worker = thread::Builder::new()
            .name("video output".into())
            .spawn_scoped(scope, move || {
                output.run(dimensions, handle, generation, flag);
            })
            .map_err(|e| e.to_string())?;
        let wake_thread = worker.thread().clone();
        let result = control(
            &c,
            start,
            recv,
            handle,
            generation,
            &rendered,
            Some((&send, &wake_thread)),
        );
        drop(send);
        wake_thread.unpark();
        result
    })
}

impl VideoOutput {
    fn run(
        self,
        dimensions: mpsc::Receiver<(u32, u32)>,
        handle: &AppHandle<State>,
        generation: u64,
        rendered: &AtomicBool,
    ) {
        let me = thread::current();
        unsafe {
            (self.api.mpv_render_context_set_update_callback)(
                self.rc,
                Some(wake),
                std::ptr::from_ref(&me).cast_mut().cast(),
            );
        }
        struct Reset<'a>(&'a VideoOutput);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                unsafe {
                    (self.0.api.mpv_render_context_set_update_callback)(
                        self.0.rc,
                        None,
                        null_mut(),
                    );
                }
            }
        }
        let _reset = Reset(&self);
        let surface = Pixels::new();
        let pending = Arc::new(AtomicBool::new(false));
        let mut size = None;
        let mut primed = false;
        loop {
            let mut draw = self.needs_frame();
            match dimensions.try_recv() {
                Ok((w, h)) => {
                    size = Some((w, h));
                    draw |= primed;
                }
                Err(mpsc::TryRecvError::Disconnected) => break,
                Err(mpsc::TryRecvError::Empty) => {}
            }
            if draw {
                if let Some((w, h)) = size {
                    if let Some(pixels) = self.draw(w, h) {
                        rendered.store(true, Ordering::Release);
                        surface.set(w, h, pixels);
                        if !pending.swap(true, Ordering::AcqRel) {
                            let px = surface.clone();
                            let flag = pending.clone();
                            handle.update(move |s: &mut State, tx| {
                                flag.store(false, Ordering::Release);
                                if s.generation == generation
                                    && let Some(d) = s.doc_mut()
                                {
                                    d.preview = Some((px, w as f32, h as f32, String::new()));
                                    d.loading = false;
                                    tx.instant();
                                }
                            });
                        }
                    }
                } else {
                    // The very first display request can arrive before mpv
                    // publishes the rotated dimensions. Never show this buffer.
                    primed = self.draw(1, 1).is_some();
                }
            }
            thread::park_timeout(Duration::from_millis(250));
        }
    }
}

fn control(
    c: &Client,
    start: &Start,
    recv: mpsc::Receiver<Request>,
    handle: &AppHandle<State>,
    generation: u64,
    frame_ready: &AtomicBool,
    output: Option<(&mpsc::Sender<(u32, u32)>, &thread::Thread)>,
) -> Result<(), String> {
    let mut ready = false;
    let (mut w, mut h) = (0, 0);
    let pending = Arc::new(AtomicBool::new(false));
    let mut last = Instant::now();
    let mut paused = start.paused;
    let mut dirty = false;
    let mut track_change = false;
    let mut reload_tracks = false;
    let mut subtitle = start.external_sub.clone();
    let mut sync_until = Instant::now();
    let opened = Instant::now();

    let mut at_end = false;
    let mut duration = 0.;
    loop {
        let mut seek: Option<String> = None;
        loop {
            match recv.try_recv() {
                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                Err(_) => break,
                Ok(Request::Subtitle(path)) => {
                    subtitle = Some(path);
                }
                Ok(Request::Control(cmd))
                    if cmd.starts_with("seek ") && cmd.contains("absolute") =>
                {
                    seek = Some(cmd)
                }
                Ok(Request::Control(cmd)) => {
                    if let Some(cmd) = seek.take() {
                        c.command(&cmd);
                    }
                    c.command(&cmd);
                }
            }
        }
        if let Some(cmd) = seek {
            c.command(&cmd);
        }
        let (loaded, replied, tracks_changed) = c.events()?;
        ready |= loaded;
        if ready && let Some(path) = subtitle.take() {
            c.subtitle(&path);
        }
        if tracks_changed {
            reload_tracks = true;
            track_change = true;
            dirty = true;
        }
        if replied {
            sync_until = Instant::now() + Duration::from_millis(300);
        }
        let rendered = frame_ready.load(Ordering::Acquire);
        if !rendered
            && start.video
            && opened.elapsed() > Duration::from_secs(if start.remote { 60 } else { 15 })
            && (h == 0 || w > 0)
        {
            return Err("The video stream did not become ready.".into());
        }
        if ready && h == 0 {
            let number = |key| c.get(key).parse::<u32>().unwrap_or(0);
            let (iw, ih) = (number("dwidth"), number("dheight"));
            if start.video && (iw == 0 || ih == 0) && c.get("vid") != "no" {
                thread::park_timeout(Duration::from_millis(8));
                continue;
            }
            let scale = (2560. / iw as f64).min(2160. / ih as f64).min(1.);
            w = (iw as f64 * scale).round() as u32;
            h = ((ih as f64 * scale).round() as u32).max(1);
            if w > 0
                && let Some((sender, worker)) = output
            {
                sender.send((w, h)).map_err(|_| "Renderer stopped")?;
                worker.unpark();
            }
            let mut info = engine::MediaInfo {
                duration: c.get("duration").parse().unwrap_or_default(),
                sample_rate: number("audio-params/samplerate"),
                channels: number("audio-params/channel-count"),
                audio_codec: c.get("audio-codec-name"),
                ..Default::default()
            };
            if info.audio_codec.is_empty() {
                info.audio_codec = c.get("current-tracks/audio/codec");
            }
            let has_video = start.video && w > 0 && h > 0;
            if has_video {
                info.chapters = c.chapters();
            }
            duration = info.duration;
            let available = c.tracks();
            track_change = true;
            handle.update(move |s: &mut State, _: &mut Tx| {
                if s.generation == generation
                    && let Some(d) = s.doc_mut()
                {
                    d.data.info = info;
                    d.available_tracks = available;
                    d.error = None;
                    d.loading = has_video && d.preview.is_none();
                    if !has_video {
                        d.data.kind = Kind::Audio;
                        s.read_songs();
                    }
                }
            });
            dirty = true;
        }
        if ready
            && (dirty
                || (track_change && rendered)
                || replied
                || ((!paused || Instant::now() < sync_until)
                    && last.elapsed() >= Duration::from_millis(55)))
            && !pending.swap(true, Ordering::AcqRel)
        {
            let time = c.get("time-pos").parse::<f64>().ok();
            paused = c.get("pause") == "yes";
            // Audio can reach demux EOF while buffered audio is still playing.
            // Conversely some outputs stay unpaused at the end of the clock.
            let buffering = start.remote && c.get("paused-for-cache") == "yes";
            let eof = {
                (paused || time.is_some_and(|pos| duration > 0. && pos >= duration - 0.002))
                    && c.get("eof-reached") == "yes"
            };
            let finished = eof && !at_end;
            if finished && !paused {
                c.command("set pause yes");
                paused = true;
            }
            at_end = eof;
            let updated = if reload_tracks {
                reload_tracks = false;
                Some(c.tracks())
            } else {
                None
            };
            let tracks = (track_change && (replied || rendered || !start.video))
                .then(|| [c.get("aid"), c.get("sid")]);
            if tracks.is_some() && !reload_tracks {
                track_change = false;
            }

            let flag = pending.clone();
            handle.update(move |s: &mut State, tx: &mut Tx| {
                flag.store(false, Ordering::Release);
                if s.generation != generation {
                    return;
                }
                if finished
                    && s.doc()
                        .is_some_and(|d| !d.scrubbing && s.repeat_mode(d) != viewer::Repeat::Track)
                    && if s.doc().is_some_and(|d| d.kind() == Kind::Audio) {
                        s.step_song(true, s.player.audio_repeat == viewer::Repeat::Queue, tx)
                    } else {
                        s.doc().is_some_and(|d| d.video.auto) && s.episode_by(1)
                    }
                {
                    return;
                }
                s.playing = !paused;
                if let Some(d) = s.doc_mut() {
                    d.video.buffering = buffering;
                    if !d.scrubbing
                        && let Some(time) = time
                    {
                        d.time = time;
                    }
                    if let Some(updated) = updated {
                        d.available_tracks = updated;
                    }
                    if let Some(tracks) = tracks {
                        for (i, track) in tracks.iter().enumerate() {
                            if let Some(tr) = d
                                .available_tracks
                                .iter()
                                .find(|tr| tr.subtitle as usize == i && tr.id.to_string() == *track)
                                && (2..=8).contains(&tr.lang.len())
                                && tr.lang.bytes().all(|b| b.is_ascii_alphabetic())
                            {
                                d.video.languages[i] = tr.lang.clone();
                            } else if i == 1 && track == "no" && !d.tracks[1].is_empty() {
                                d.video.languages[i] = "no".into();
                            }
                        }
                        d.tracks = tracks;
                    }
                }
                tx.instant();
            });
            dirty = false;
            last = Instant::now();
        }

        thread::park_timeout(Duration::from_millis(
            if paused && ready && Instant::now() >= sync_until {
                250
            } else {
                15
            },
        ));
    }
}

#[cfg(any(test, target_os = "linux"))]
fn silent_start(path: PathBuf, video: bool) -> Start {
    Start {
        subtitle_position: 100,
        remote: false,
        languages: Default::default(),
        delay: 0,
        path,
        video,
        silent: true,
        paused: true,
        time: 0.,
        rate: 1.,
        volume: 0.,
        muted: true,
        repeat: false,
        tracks: Default::default(),
        external_sub: None,
    }
}

#[cfg(target_os = "linux")]
pub fn check_playback(path: PathBuf, video: bool) -> Result<(), String> {
    let mut start = silent_start(path, video);
    start.paused = false;
    let client = Client::new(&start)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        client.events()?;
        if (!video || client.frame(320, 180).is_some())
            && client.get("time-pos").parse::<f64>().unwrap_or_default() > 0.15
        {
            return Ok(());
        }
        thread::park_timeout(Duration::from_millis(10));
    }
    Err(format!("Playback timed out for {}", start.path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(name: &str, video: bool) -> Start {
        silent_start(engine::resolve_sample(name).unwrap(), video)
    }

    #[test]
    fn video_chapters_are_read_at_load() {
        let dir = tempfile::tempdir().unwrap();
        let meta = dir.path().join("chapters.txt");
        let clip = dir.path().join("clip.mkv");
        std::fs::write(&meta, ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=500\ntitle=Intro\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=500\nEND=1000\ntitle=Detail\n").unwrap();
        assert!(
            engine::command("ffmpeg")
                .args(["-v", "error", "-i"])
                .arg(engine::resolve_sample("ridge-clip.mp4").unwrap())
                .arg("-i")
                .arg(meta)
                .args(["-map_chapters", "1", "-c", "copy"])
                .arg(&clip)
                .status()
                .unwrap()
                .success()
        );
        let client = Client::new(&silent_start(clip, true)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !client.events().unwrap().0 {
            assert!(Instant::now() < deadline);
            thread::park_timeout(Duration::from_millis(10));
        }
        let chapters = client.chapters();
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[0], (0., "Intro".into()));
        assert_eq!(chapters[1].1, "Detail");
        // Remuxing the sample can shift the media origin by one audio frame.
        assert!((chapters[1].0 - 0.5).abs() < 0.03);
    }

    #[test]
    fn mute_while_paused_sets_native_mpv_mute_before_resume() {
        let mut start = sample("ridge-clip.mp4", true);
        start.volume = 0.8;
        start.muted = false;
        let client = Client::new(&start).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            client.events().unwrap();
            if client.frame(320, 180).is_some() {
                break;
            }
            thread::park_timeout(Duration::from_millis(10));
        }
        assert_eq!(client.get("pause"), "yes");
        assert_eq!(client.get("mute"), "no");

        // Mirror sync_audio_gain() followed by resume while paused.
        client.command("set mute yes");
        client.command("set volume 0");
        client.command("set pause no");

        let sync_deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < sync_deadline {
            client.events().unwrap();
            if client.get("pause") == "no" {
                break;
            }
            thread::park_timeout(Duration::from_millis(10));
        }
        assert_eq!(client.get("pause"), "no");
        assert_eq!(client.get("mute"), "yes");
        assert_eq!(client.get("volume").parse::<f32>().unwrap_or(-1.), 0.);
    }

    #[test]
    fn subtitles_match_the_episode_and_language_in_subfolders() {
        let dir = tempfile::tempdir().unwrap();
        let mut start = sample("ridge-clip.mp4", true);
        let path = dir.path().join("Orion - 1.mp4");
        std::fs::copy(&start.path, &path).unwrap();
        start.path = path;
        start.languages[1] = "es".into();
        let subs = dir.path().join("Subs");
        std::fs::create_dir(&subs).unwrap();
        for name in ["Orion - 1.es.srt", "Orion - 1.ja.srt", "Orion - 10.en.srt"] {
            std::fs::write(subs.join(name), "1\n00:00:00,000 --> 00:00:01,000\nTest\n").unwrap();
        }
        let client = Client::new(&start).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            client.events().unwrap();
            if client.frame(320, 180).is_some() {
                let subs: Vec<_> = client.tracks().into_iter().filter(|t| t.subtitle).collect();
                assert_eq!(subs.len(), 2, "{subs:?}");
                assert!(subs.iter().all(|t| t.lang != "en"));
                assert!(
                    subs.iter()
                        .any(|t| t.lang == "es" && t.id.to_string() == client.get("sid"))
                );
                break;
            }
            assert!(Instant::now() < deadline);
            thread::park_timeout(Duration::from_millis(8));
        }
    }

    #[test]
    fn phone_video_rotation_is_applied_before_software_rendering() {
        let dir = tempfile::tempdir().unwrap();
        let mut video = sample("ridge-clip.mp4", true);
        let mut bytes = std::fs::read(&video.path).unwrap();
        // The bundled clip's first track is video. Patch its v0 MP4 track
        // header matrix just like a phone recording in portrait orientation.
        let n = bytes.windows(4).position(|tag| tag == b"tkhd").unwrap();
        assert_eq!(bytes[n + 4], 0);
        video.path = dir.path().join("portrait.mp4");
        for sign in [-1i32, 1] {
            for (dst, v) in bytes[n + 44..n + 68].chunks_exact_mut(4).zip([
                0,
                sign * 65536,
                0,
                -sign * 65536,
                0,
                0,
            ]) {
                dst.copy_from_slice(&v.to_be_bytes());
            }
            std::fs::write(&video.path, &bytes).unwrap();
            let c = Client::new(&video).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                c.events().unwrap();
                if c.get("dwidth") == "720" && c.get("dheight") == "1280" {
                    assert_eq!(c.get("video-out-params/rotate"), "0");
                    if let Some(frame) = c.frame(270, 480)
                        && frame.iter().any(|v| *v > 0 && *v < 255)
                    {
                        break;
                    }
                }
                assert!(Instant::now() < deadline, "portrait frame missing");
                thread::park_timeout(Duration::from_millis(10));
            }
        }
    }

    // Drive the same render context as the UI, with a silent output device.
    #[test]
    fn video_advances_from_resume_position_without_a_play_command() {
        let mut video = sample("ridge-clip.mp4", true);
        video.paused = false;
        video.time = 1.;
        let c = Client::new(&video).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            c.events().unwrap();
            if c.frame(480, 270).is_some() && c.get("time-pos").parse::<f64>().unwrap_or(0.) > 1.15
            {
                assert_eq!(c.get("pause"), "no");
                return;
            }
            thread::park_timeout(Duration::from_millis(10));
        }
        panic!("video did not autoplay");
    }

    #[test]
    fn play_seek_and_step_in_process() {
        let c = Client::new(&sample("ridge-clip.mp4", true)).unwrap();
        let mut frames = 0;
        let mut position = 0.;
        let mut stepped = false;
        let mut loaded = false;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(6) {
            loaded |= c.events().unwrap().0;
            if loaded
                && c.get("dwidth").parse::<u32>().unwrap_or(0) > 0
                && let Some(pixels) = c.frame(480, 270)
            {
                if !pixels.iter().any(|v| *v > 0 && *v < 255) {
                    continue;
                }
                frames += 1;
                let t = c.get("time-pos").parse::<f64>().unwrap_or_default();
                if frames == 1 {
                    assert!(c.tracks().iter().any(|tr| !tr.subtitle));
                    c.command("seek 2 absolute+exact");
                } else if t >= 1.9 && !stepped {
                    position = t;
                    stepped = true;
                    c.command("frame-step");
                } else if stepped && t > position {
                    assert_eq!(c.get("pause"), "yes");
                    return;
                }
            }
            thread::park_timeout(Duration::from_millis(10));
        }
        panic!("no frame step after {frames} frames at {position}");
    }
    #[test]
    fn audio_clock_runs_changes_speed_and_pauses() {
        let c = Client::new(&sample("afterglow.flac", false)).unwrap();
        let start = Instant::now();
        let mut playing = false;
        while start.elapsed() < Duration::from_secs(5) {
            if c.events().unwrap().0 {
                c.command("set speed 1.5");
                c.command("set pause no");
                playing = true;
            }
            if playing && c.get("time-pos").parse::<f64>().unwrap_or(0.) > 0.15 {
                c.command("set pause yes");
                for _ in 0..60 {
                    if c.get("pause") == "yes" {
                        assert_eq!(c.get("speed").parse::<f32>().unwrap(), 1.5);
                        return;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("mpv audio transport did not respond");
    }
}
