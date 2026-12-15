# Filesmith

Filesmith edits and converts text, images, PDFs, audio and video in your browser. Drop a file, paste a screenshot or choose a batch. Compression starts off. Turn on **Compression** for automatic settings or enter a **Size limit**. Use **%** to adjust the limit with a slider. In mixed batches, expand a file type to change its settings. Files stay on your device.

## Writing and editing text

Choose **Text editor**, paste on the home screen or drop a file. New documents default to Markdown. Filesmith accepts UTF-8 TXT, Markdown and HTML files up to 2 MiB and DOCX files up to 20 MiB. Word import keeps text and basic formatting but skips images and page layout. PDF files still open in the PDF editor.

- A rich paste keeps styles supported by the editor. Plain text that looks like Markdown is parsed automatically. Select **Use plain text** after pasting to undo that interpretation. Unsupported Markdown tables and images fall back to literal text.
- Type `/` at the start of a line for headings, lists, checkboxes, quotes, code blocks or dividers. **Focus** hides the controls until you press **Esc** or exit focus mode. Each cleanup action takes one undo step.
- Use **−** and **+** in the bottom row or Ctrl/Cmd with minus and plus to resize the document and source text. Click the percentage or press Ctrl/Cmd+0 to reset to 100%. Zoom leaves the exported file unchanged.
- Click **Print** beside the filename or press Ctrl/Cmd+P to open the browser’s print dialog. Printing uses the full formatted draft, independent of zoom, scroll position and source view. It defaults to A4 and 11 pt. Select PDF or DOCX to adjust the page and text sizes.
- **Drafts** switches documents or starts a new one. Closing the filename tab keeps the draft. The trash button deletes it. Filesmith saves the ProseMirror document as JSON, the filename and output settings in this tab’s session storage. If storage is unavailable or full, the status reads **In memory only**. Download before closing the tab.
- **Source** shows a read-only view alongside the editor. It matches the current TXT, Markdown or HTML export. Markdown uses canonical syntax, so punctuation and blank lines may differ from the input. For DOCX and PDF, Source shows an HTML representation of the content.
- **Copy** follows the output format. The menu offers formatted text, plain text, raw source, Markdown, HTML and the original input text when available. Copying a selection uses its text and formatting independently of output settings. For DOCX and PDF, browsers supporting custom clipboard formats also receive file data. Use **Download** for a portable file.
- **Download** (Ctrl/Cmd+S) saves the file measured in the sidebar. TXT keeps list markers but omits styling and link targets. Markdown omits alignment. HTML can be a fragment or a standalone page. DOCX and PDF include page and type size settings and use static list markers. PDF character coverage depends on the bundled font.

## Using the workbench

- Set a per-file limit such as `500 KB` or `1.5 MB`. Type a suffix or tap **KB** or **MB** to apply that unit to the number. A new empty field defaults to KB. One KB is 1,000 bytes and one MB is 1,000,000 bytes. Filesmith checks the actual encoded bytes before enabling download. If you need fixed pixel dimensions, turn off **Allow resizing to fit**.
- Choose JPEG, PNG, WebP or AVIF for images. The longest side is a maximum in pixels. Aspect ratio is preserved and small images are never enlarged. Single-canvas image conversions fit within 16,777,216 pixels and 16,384 pixels per side. Auto PNG and explicit WebP exports can process larger images in strips up to 40 megapixels. WebP limits each side to 16,383 pixels. If memory is insufficient, Filesmith retries at a smaller size only when resizing is allowed. Filesmith shows when it scales an image to fit and blocks resizing when dimensions are locked. JPEG uses a white background for transparency. Animated files are rejected.
- Auto keeps the original when compression would save no space or the file already meets the size limit. This includes WebP inputs. Auto can convert WebP photos to JPEG and WebP graphics or transparent images to PNG when that saves space. To convert regardless of size, select the desired format. Without a limit, Auto keeps AVIF and can convert opaque photographic PNGs to JPEG. Large PNG artwork can use an indexed PNG with up to 256 colors at full resolution. This reduction is lossy. Filesmith reports the palette size and falls back to full color when the image needs more colors or alpha levels. Select PNG to avoid automatic palette reduction. At native size, PNG optimization can preserve 16-bit samples and RGB values under transparent pixels. Resizing and format changes use 8-bit sRGB. The result flags detected profile and bit-depth changes. Clear the limit for manual quality control. The comparison slider, magnifier and amplified difference view help check the result. PSNR samples the image at output resolution, so it measures compression error separately from resizing.
- With a size limit, Auto compares JPEG, WebP and AVIF for oversized photos. It scores sampled fidelity and retained resolution, with a small preference for the source format. Large photos use representative crops for ranking, followed by a full encode and byte check. If the result misses the limit or loses substantial detail, the other candidates are tried. The score estimates quality and can miss local artifacts. Transparent images skip JPEG. Artwork can retain PNG, and high-depth, profiled or oversized PNG artwork keeps the PNG path. A format change appears beside the download and in the batch row. **Keep JPEG** (or the corresponding source format) and the format buttons keep the limit in place. A specific format can require more resizing or fail to fit.
- Turning on **Compression** selects **Automatic** for PDFs. It packs document structure, shares duplicate font, image and color profile data, packs diagrams into exact palettes and compresses eligible embedded photos and scans while keeping searchable text, vector graphics, links and standard form fields. Resolution is a cap on optimized images. A size limit uses automatic quality and tries lossless compression first.
- **PDF options** contains PDF mode, quality and resolution settings. **Lossless** rewrites PDF structure and compresses eligible streams without reducing image quality. **Rasterize** turns each page into a JPEG inside a new PDF. Choose it only if losing search, selection, links, form controls and other interactive features is acceptable. A small size limit never activates this mode automatically. If the image-only copy would be at least as large as its source, Filesmith discards it and uses the lossless result or the original.
- Automatic and Lossless keep the original byte-for-byte when it already fits or the rewrite would be larger. If a requested limit is unreachable, increase it or split the document. Export an unlocked, unsigned copy before rewriting encrypted documents or PDFs with signature fields. XFA forms require a static copy.
- PDF optimization retains document metadata and may keep embedded files and actions. Use a separate redaction or sanitization tool for sensitive content. For standalone images, select **Always re-encode** to strip metadata even when the original fits.
- Edit the output filename before downloading. The archive icon saves a single file as a ZIP. Batch ZIPs include ready files, disambiguate duplicate names and exclude errors. Standard ZIP limits apply (under 4 GiB and up to 65,535 entries).
- Individual settings override later batch edits. Reset a file to rejoin the batch. **Presets** stores named settings in local browser storage. Large video exports can use temporary browser-private files for preview and download.

Press **?** for shortcuts. Use **L** for the magnifier, hold **Space** for differences, use **↑** and **↓** to switch files and press **Enter** to download. Clipboard copy writes PNG pixels, regardless of export format. Clipboard access requires localhost or HTTPS and browser permission.

## Editing video

Open MP4, MOV, WebM or MKV with supported tracks. Click or drag the filmstrip to seek. Enter a time in seconds or minutes and seconds for precise placement. **Space** toggles playback. When the timeline has focus, the left and right arrows step by the estimated frame interval.

- **Trim start** and **Trim end** discard the material before or after the playhead. **Mark** sets one end of a range. Seek to the other end and choose **Cut** or **Keep range**.
- **Split** makes a clip boundary. Seek into a clip to select it, then move it left or right or remove it. Undo and redo store source ranges. Splitting alone keeps the original bytes.
- Choose a crop ratio and position, then set a maximum output height. **Video settings** contains codec, frame rate, quality and bitrate. **Audio track** lets you lower volume, change bitrate or remove sound. Removing sound alone copies compatible video packets without recompression.
- During export, a source preview shows edits. Once ready, playback switches to the encoded file. Use **Preview original** to compare. The filmstrip shows source thumbnails in edit order.
- Auto keeps the original if compression saves nothing. If edits would exceed the original size, choose a lower resolution or explicitly select an output format. A hard size limit always blocks oversized downloads.

See [local video support](docs/video.md) for codecs, browser differences, temporary storage and verification.

## Development

Use Node 22.13+ or a current Node 24 release and npm.

```sh
npm ci
npm run dev
```

`npm run build` type-checks and creates the static site in `dist/`. Serve it at the site root with JavaScript modules, workers and WebAssembly enabled. The PDF.js worker, character maps, fonts, color profiles and codecs are served locally. PDF.js, QPDF and the heavier image codecs load on demand.

Open `/?demo=1&limit=500kb` for a single sample or `/?demo=batch&limit=900kb` for a mixed batch. Run `node scripts/sample-previews.mjs` after replacing the sample assets.

## Verification

```sh
npm run lint
npm test
npx playwright install chromium firefox webkit
npm run test:e2e
```

The browser suite builds the app, serves it on loopback and checks the downloaded files. Video tests require FFmpeg with libx264 and libopus and ffprobe on the test machine. The app itself uses browser codecs and locally bundled libraries. Use `npm run test:e2e -- --project=chromium` to run one engine. Set `PLAYWRIGHT_CHANNEL=chrome` to use an installed Chrome. The clipboard permission and readback test runs in Chromium.

## Implementation

React and TypeScript handle the workbench. File routing uses the input signature. Image jobs run in cancellable workers using OffscreenCanvas, native lossy WebP encoding where available and lazy jSquash codecs for MozJPEG, AVIF, OxiPNG and WebP. JPEG encoding uses MozJPEG both with and without a size limit. If removing JPEG comments and XMP alone saves at least 10% in Auto or meets the limit, Filesmith can reuse the original compressed image data, EXIF and ICC profile. Always re-encode bypasses that shortcut. When the first attempt saves less than 10%, Auto can search for higher quality within that target while preserving the chosen dimensions. Byte estimates never trigger further resizing until the largest allowed encode is checked. The batch queue runs at most two conversions concurrently and schedules known large files individually. ZIP creation uses fflate and reads bounded slices of each file.

The classifier samples unscaled tiles so thumbnail interpolation cannot turn a flat palette into thousands of colors. Large areas of identical pixels help identify screenshots with antialiased text. For graphics, explicit JPEG exports use 4:4:4 chroma sampling, and WebP defaults to lossless encoding when the budget permits. WebP at 100% requests lossless encoding of the rendered pixels. Small AVIFs use a higher-effort encode when no byte limit is set.

### PDF processing

Automatic and Lossless run QPDF WebAssembly in a dedicated worker. A rewrite removes unreachable objects and compresses eligible streams. A secondary pdf-lib pass packs dictionaries into PDF 1.7 object streams, recompresses lightly compressed page instructions and shares exact copies of font programs, Unicode maps, Type 3 glyph streams, ICC profiles and eligible image XObjects. It checks both stream dictionaries and bytes. It runs on QPDF rewrites up to 32 MiB with classic tables or supported compressed cross-reference streams. It skips PDF 2.0, output intents and permission dictionaries. Compressed object tables have a 16 MiB inflation budget. QPDF reopens the smaller candidate before it is accepted.

Simple Flate-compressed RGB and grayscale diagrams can use indexed color if every sample is exactly representable and the palette saves space. Rows use 1, 2, 4 or 8 bits per pixel. The optimizer skips custom decode parameters, masks and interpolated images. It inspects at most 16 MiB of raw data per diagram and 32 MiB per document. No page rasterization is needed for this step.

Automatic inspects placement matrices across pages and nested forms, using the largest recorded placement of a shared image. Annotation appearances and tiling patterns are outside the placement scan. Check those details if a page photo is reused in either place. It targets 8-bit RGB and grayscale JPEGs and photographic sample streams, including images with matching RGB or grayscale ICC profiles. The original PDF profile stays attached. Unsupported color spaces, masks, nonidentity decode arrays and very small images are left to lossless processing. JPEGs up to 64 megapixels can use native scaled decoding, including images with supported Adobe color transforms. Raw sample decoding is capped at 24 megapixels. Both paths accept source images up to 16,384 pixels per side. Larger images and images that cannot be safely decoded stay unchanged. MozJPEG handles full-resolution images and preserves grayscale as a single channel. Resized RGB images use the native JPEG encoder.

PDF canvases are bounded to 16,777,216 pixels and 16,384 pixels per side. Automatic scales oversized images to fit. Rasterize checks every page and uses the highest whole-number DPI within these bounds and the selected resolution. The result shows the adjusted resolution. Page dimensions in points stay unchanged.

The byte budget includes PDF structure. A retry reads the original samples again, and the automatic fit stops at 72 DPI or the highest safe native resolution if lower, with a minimum quality setting of 35%. PDF.js reopens the result, checks the page count and renders the first preview from the output. Further previews load on demand. Only Rasterize renders every page and rebuilds the PDF. Changing settings or removing a file cancels obsolete work. Memory use still depends on the source file and decoded image sizes.

## FileSmith PDF Viewer extension

Run `npm run build:viewer` to generate both unpacked extensions. The website build stays separate. The reader uses FileSmith’s PDF pages, thumbnail rail and page counter with fit, zoom and original download controls. Press **S** to show or hide page thumbnails. Click the extension’s toolbar icon to pick a local PDF.

- **Chrome 151+** — Open `chrome://extensions`, enable Developer mode, select **Load unpacked** and choose `dist-extension/chrome`. Set Chrome’s PDF preference to open PDFs in Chrome if it currently downloads them. FileSmith handles PDF streams, including embedded documents, and requests the native viewer if opening fails.
- **Firefox 140+** — Open `about:debugging#/runtime/this-firefox`, select **Load Temporary Add-on** and choose `dist-extension/firefox/manifest.json`. Allow site access for automatic opening. Temporary installs last until Firefox restarts. Permanent installation in standard Firefox requires a signed extension.

Firefox checks response headers for top-level HTTP(S) GET requests and leaves attachments, embedded PDFs and POST requests alone. It fetches the PDF again from the source site. Single-use links and some authenticated documents can fail. The viewer URL uses a random identifier associated with the most recent PDF in that tab. Bookmark the original link instead. For protected documents, disable the extension and use the native viewer.

After rebuilding, reload the extension in the browser. To test Chrome interception locally, run `npx playwright install chromium` and `npx playwright test tests/pdf-viewer.spec.ts --project=chromium --workers=2`.
