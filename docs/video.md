# Local video support

## Which files work?

Filesmith checks actual tracks inside MP4, MOV, MKV and WebM containers. An audio-only MP4 or WebM goes to the audio editor. A container name alone cannot establish whether the browser can decode its streams or play a preview. The editor probes WebCodecs in a dedicated worker, checks the selected output dimensions and bitrate before encoding, and reports failures without quietly dropping sound.

| Output | Video | Sound |
| --- | --- | --- |
| MP4 | H.264 | AAC via the bundled Mediabunny encoder |
| WebM | VP9 or VP8 | Opus |

Use HTTPS or localhost. Browser builds, OS media libraries and hardware determine support. Native AAC encoding has gaps in Firefox and Linux Chrome. Older Safari releases can lack audio WebCodecs. HEVC and AV1 inputs require a working decoder on the device. Filesmith offers neither as an export codec. See [MDN on WebCodecs codec selection](https://developer.mozilla.org/en-US/docs/Web/API/WebCodecs_API/Codec_selection).

The editor works on one file at a time. It exports the primary video and optional primary audio, with up to two channels at 48 kHz. Extra streams, subtitles, chapters, transparency and metadata are not preserved by a transcode. HDR and frames above 4,096 × 2,160 pixels in area are limited to original download. The pixel limit is a Filesmith memory safeguard. A device may fail earlier, especially with high frame rates or 4K. Variable-rate material keeps its timestamps unless an output frame rate is selected. The frame rate readout estimates the source cadence from the opening packets.

## Processing and storage

[Mediabunny reads files lazily](https://mediabunny.dev/guide/reading-media-files). A BlobSource gives the worker random access to the input. Each cut seeks to the necessary decode point and rebases timestamps on the edited timeline. The worker interleaves audio samples with video frames, awaits encoder writes and closes processed samples. It avoids a canvas conversion for unchanged geometry. A separate cancellable job generates up to twelve small thumbnails. Changing settings invalidates stale results and terminates obsolete workers.

[StreamTarget](https://mediabunny.dev/guide/writing-media-files) writes positioned chunks of up to 2 MiB so the muxer can patch headers. For inputs over 32 MiB, Filesmith tries a temporary file in the [origin-private file system](https://developer.mozilla.org/en-US/docs/Web/API/File_System_API/Origin_private_file_system). A [Web Lock](https://developer.mozilla.org/en-US/docs/Web/API/Web_Locks_API) keeps another tab from reclaiming a live preview. Temporary files are released after a short download grace period when results are replaced or closed. Page exit cleanup is best effort. On a subsequent visit to the media editor, unlocked leftovers can be removed. Clearing site data also removes them.

If storage or locking is unavailable, the in-browser Blob writer stops at 128 MiB per output. Small sources use the same bounded writer. This cap does not apply to original downloads. Disk-backed output depends on [browser quotas and free space](https://developer.mozilla.org/en-US/docs/Web/API/Storage_API/Storage_quotas_and_eviction_criteria). Encoders, reference frames, packet indexes and browser playback buffers still use memory. There is no guaranteed input size or processing speed. ZIP downloads have a separate 4 GiB limit.

Bitrates are requests. The planner reserves space for the container and sound, caps automatic rates against the source and accounts for the edited duration. If the first export exceeds a byte limit, the worker can retry once at a lower rate. The final byte count controls whether Download is enabled.

## Verification on Linux

Run `PLAYWRIGHT_CHANNEL=chrome npx playwright test video-pipeline` with FFmpeg and ffprobe installed. Tests generate local fixtures and independently decode downloads. They check stream types, timing, color and pitch after rearrangement, volume, frame count, crop dimensions, size limits, audio removal and the hash of copied video packets.

Chrome, Playwright Firefox and Playwright WebKit exported MP4 and WebM in this environment. Chrome and Firefox used disk-backed output. The WebKit context lacked private storage and used the bounded writer. Its encoder sometimes overshot bitrate requests substantially even in constant-rate mode. The bundled AAC encoder and 20 ms Opus encoding blocks avoid repeated audio timestamps observed in that build.

A high-bitrate three-second 1080p test file of about 133 MB decoded to all 72 frames after compression in each engine. This checks multi-chunk processing of a short clip. Long recordings, real iPhones, macOS Safari and hardware-specific 4K performance need separate device testing.
