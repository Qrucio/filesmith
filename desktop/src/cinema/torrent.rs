//! One private, transient session per torrent tab. Only expose seekable video
//! bytes to libmpv, never the torrent client's control API or a filesystem.
use super::*;
use axum::{Router, http::StatusCode, response::IntoResponse, routing::get};
use axum_extra::{TypedHeader, headers::Range};
use axum_range::{KnownSize, Ranged};
use librqbit::{AddTorrent, AddTorrentOptions, DhtSessionConfig, Session, SessionOptions};
use std::time::Duration;
use tokio::sync::oneshot;

pub struct Job {
    id: u64,
    peers: u32,
    fetched: u64,
    attempts: u64,
    _stop: oneshot::Sender<()>,
    _cache: tempfile::TempDir,
}
impl Job {
    pub(super) fn status(&self, stage: &str) -> String {
        let peers = if self.peers == 1 { "peer" } else { "peers" };
        let mut text = format!("{stage}  ·  {} {peers}", self.peers);
        if self.peers == 0 && self.fetched == 0 && self.attempts > 0 {
            let unit = if self.attempts == 1 {
                "attempt"
            } else {
                "attempts"
            };
            text.push_str(&format!("  ·  {} {unit}", self.attempts));
        }
        if self.fetched > 0 {
            text.push_str(&format!(
                "  ·  {} received",
                engine::format_bytes(self.fetched)
            ));
        }
        text
    }
}

pub fn launch(source: String, id: u64, handle: AppHandle<State>) -> Result<Job, String> {
    let cache = tempfile::Builder::new()
        .prefix("filesmith-")
        .tempdir()
        .map_err(|_| "Could not create temporary storage")?;
    let path = cache.path().to_owned();
    let (stop, closed) = oneshot::channel();
    std::thread::Builder::new()
        .name("torrent playback".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build();
            let result = match runtime {
                Ok(rt) => rt.block_on(async {
                    tokio::select! {
                        _=closed=>Ok(()),
                        result=serve(source,path,id,&handle)=>result
                    }
                }),
                Err(_) => Err("Could not start the torrent engine"),
            };
            if let Err(error) = result {
                handle.update(move |s: &mut State, _| {
                    if let Some(d) = s.docs.iter_mut().find(|d| d.id == id) {
                        d.error = Some(error.into());
                        d.loading = false;
                    }
                });
            }
        })
        .map_err(|_| "Could not start the torrent engine")?;
    Ok(Job {
        id,
        peers: 0,
        fetched: 0,
        attempts: 0,
        _stop: stop,
        _cache: cache,
    })
}

async fn serve(
    source: String,
    path: PathBuf,
    id: u64,
    handle: &AppHandle<State>,
) -> Result<(), &'static str> {
    let session = Session::new_with_opts(
        path,
        SessionOptions {
            disable_upload: true,
            disable_local_service_discovery: true,
            dht: Some(DhtSessionConfig {
                persistence: None,
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .await
    .map_err(|_| "Could not start peer discovery.")?;
    // Each tab has a private session. Sample it during metadata lookup too,
    // before add_torrent returns a managed torrent. The runtime owns this task.
    let weak = Arc::downgrade(&session);
    let progress = handle.clone();
    tokio::spawn(async move {
        let mut last = (0, 0, 0);
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let Some(session) = weak.upgrade() else { break };
            let stats = session.stats_snapshot();
            // Before metadata arrives there may be connection attempts but no
            // registered torrent peers. Keep these two figures distinct.
            let c = stats.connections;
            let attempts =
                c.tcp.v4.attempts + c.tcp.v6.attempts + c.utp.v4.attempts + c.utp.v6.attempts;
            let sample = (stats.peers.live, stats.counters.fetched_bytes, attempts);
            if sample == last {
                continue;
            }
            last = sample;
            progress.update(move |s: &mut State, tx| {
                // Episode changes replace the document but retain the job.
                if let Some(d) = s
                    .docs
                    .iter_mut()
                    .find(|d| d.video.torrent.as_ref().is_some_and(|job| job.id == id))
                    && let Some(job) = d.video.torrent.as_mut()
                {
                    (job.peers, job.fetched, job.attempts) = sample;
                    if d.loading || d.video.buffering {
                        tx.instant();
                    } else {
                        tx.live_only();
                    }
                }
            });
        }
    });
    let input = if network(Path::new(&source)) {
        AddTorrent::from_url(source)
    } else {
        if std::fs::metadata(&source).map_or(true, |m| m.len() > 32 * 1024 * 1024) {
            return Err("Cannot read this torrent file.");
        }
        AddTorrent::from_bytes(std::fs::read(source).map_err(|_| "Cannot read this torrent file.")?)
    };
    let torrent = tokio::time::timeout(
        Duration::from_secs(90),
        session.add_torrent(
            input,
            Some(AddTorrentOptions {
                only_files: Some(vec![]),
                ..Default::default()
            }),
        ),
    )
    .await
    .map_err(|_| "No peers provided the file list. Try again later.")?
    .map_err(|_| "Cannot read torrent metadata. Check the link or choose a v1 torrent.")?
    .into_handle()
    .ok_or("No torrent available.")?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|_| "Cannot open the local playback connection.")?;
    let addr = listener
        .local_addr()
        .map_err(|_| "Cannot start streaming.")?;
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "Cannot initialize a private stream.")?;
    let secret = u128::from_ne_bytes(bytes);
    let prefix = format!("/{secret:032x}");
    let mut items = torrent
        .with_metadata(|m| {
            m.file_infos
                .iter()
                .enumerate()
                .filter_map(|(i, f)| {
                    if Kind::of(&f.relative_filename).ok() != Some(Kind::Video) || f.len == 0 {
                        return None;
                    }
                    Some(Item {
                        label: episode_label(&f.relative_filename),
                        path: f.relative_filename.clone(),
                        url: Some(format!("http://{addr}{prefix}/{i}")),
                        size: f.len,
                    })
                })
                .collect::<Vec<_>>()
        })
        .map_err(|_| "Could not list videos.")?;
    if items.is_empty() {
        return Err("This torrent contains no supported videos.");
    }
    items.sort_by_cached_key(|x| (episode(&x.path), x.path.clone()));
    let largest = items
        .iter()
        .enumerate()
        .max_by_key(|(_, x)| x.size)
        .unwrap()
        .0;
    let series = episode(&items[largest].path);
    let current = series
        .as_ref()
        .and_then(|(name, _, _)| {
            items
                .iter()
                .position(|x| episode(&x.path).is_some_and(|e| &e.0 == name))
        })
        .unwrap_or(largest);
    let auto = series.is_some_and(|(name, _, _)| {
        items
            .iter()
            .all(|x| episode(&x.path).is_some_and(|e| e.0 == name))
    });
    let route = Router::new().route(
        &format!("{prefix}/{{index}}"),
        get(
            move |axum::extract::Path(index): axum::extract::Path<usize>,
                  range: Option<TypedHeader<Range>>| {
                let torrent = torrent.clone();
                async move {
                    let video = torrent
                        .with_metadata(|m| {
                            m.file_infos.get(index).is_some_and(|f| {
                                Kind::of(&f.relative_filename).ok() == Some(Kind::Video)
                            })
                        })
                        .unwrap_or(false);
                    if !video {
                        return StatusCode::NOT_FOUND.into_response();
                    }
                    let Ok(stream) = torrent.stream(index).await else {
                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
                    };
                    let size = stream.len();
                    Ranged::new(range.map(|r| r.0), KnownSize::sized(stream, size)).into_response()
                }
            },
        ),
    );
    handle.update(move |s: &mut State, tx| {
        let Some(slot) = s.docs.iter().position(|d| d.id == id) else {
            return;
        };
        let d = &mut s.docs[slot];
        d.path = Some(items[current].path.clone());
        d.video.url = items[current].url.clone();
        d.video.items = items.into();
        d.video.current = current;
        d.video.auto = auto;
        s.tab_labels.take();
        if s.active == Some(slot) {
            mpv::start(s, true);
        }
        tx.instant();
    });
    let result = axum::serve(listener, route).await;
    drop(session);
    result.map_err(|_| "The torrent connection closed.")
}
