# FileSmith identity

Use FileSmith consistently. The folded F has polished edges with reflections in cream `#fff0dc`, orange `#ff8f2b`, red `#e8382c` and cobalt `#1f4bff` over midnight `#07080f`. In light mode use cool paper gray surfaces with deep ink text.

Keep the liquid metal reflections near the lower edge of the dark welcome screen and on the fallback record sleeve. Preserve the colors of documents, images, video and album art. Use a fine gradient for music playback progress. Give the selected tab one tonal fill. Keep video controls neutral, with playback above the timeline.

Regenerate the static artwork and launcher icons with `node scripts/brand.mjs` after changing the reflection recipe or `public/favicon.svg`. Keep the welcome artwork lazy and idle screens still. Center the 32–38px semibold wordmark and Open action. Load the sample thumbnails only when the picker opens.

# FileSmith desktop viewer

Give the file the entire window. A single file uses the native title bar. Show the compact tab strip and its Open action only when several files are open. Keep playback and image controls on the content and let them disappear when idle. Keep PDF navigation in one row with a plain page count. The optional thumbnail rail follows the current page while allowing independent browsing.

Keep the welcome screen focused on Open. Show up to four recently closed files when available. Use Ctrl+K for filename and folder search across open and recently closed files. In crowded tab strips, preserve distinguishing numbers and folder names. Keep full paths available on hover. Reordering tabs must preserve the current file, playback and scroll position.

Replace PDF navigation in place during search. Keep the search field stationary as matches arrive and open results over the document. Use the same time display toggle for music and video. Keep the current track visible when advancing the music queue. Let the zoom readout double as a drag control for images.

Use IBM Plex Sans with regular body copy, medium labels and semibold headings. Use 12px for secondary detail, 13px for counters and tabs, 14px for controls, 18px for section titles and 28px for display text. Use tabular figures for changing values. Reserve orange for selections and actions. Use cream for the main Open action on dark backgrounds.

Use Rune hover and press feedback on controls. Floating controls rise 3px over 140ms and fade out over 120ms. Let Rune handle reduced motion. Keep scrolling, scrubbing and manual zoom immediate. When switching PDF fit modes, position the current page first and animate only the sheet inside its slot for 180ms. Check the 680 × 460 minimum window, light and dark appearances, keyboard interaction and the idle state.

# FileSmith web workbench

Someone with a file to upload needs to see what they can change, whether the result fits, and exactly what will download. Keep the file, page, waveform, filmstrip or batch list in the largest area.

## Layout

- Keep editing tools beside the material they change. Put output settings in the inspector, 360–424px wide on desktop. Keep presets and reset in its heading.
- Start with opt-in compression and a size limit. A blank limit means no ceiling. Accept exact values and unit suffixes. Put KB and MB beside the number as mutually exclusive buttons. Default to KB. The % button reveals the relative slider. A batch limit applies to each file, and the slider uses the largest file as its reference.
- Show format choices directly for one file type. For mixed batches, use one disclosure per type with its current format or PDF mode in the summary. Keep manual quality, codec, effects and page controls near their owning format.
- When Auto changes an image format, show the source and output beside a one-click source format action. Preserve the byte limit on any format change. Warn when the available quality or resolution is poor.
- Keep measured bytes, savings or a blocking error beside the filename and download. Reserve orange Download for changed output. A blocked result must never look ready.
- On narrow screens, stack the editor, settings, result and export controls in reading order. Keep all settings reachable without a floating footer covering them.

## Visual rules

Use the existing theme tokens. An ink blue canvas, slightly lighter inspector, inset fields, warm white text and orange selections keep previews legible. Use thin borders between functional groups. Reserve green for measured savings and warning colors for consequences or errors.

Use IBM Plex Sans at 14px for labels, 13px for metadata, 16px for section headings and 22px for the output size. Use tabular figures and IBM Plex Mono for precise inputs and timecodes. Space related items by 4–8px and separate groups by 16–20px. Use a 40px compression row, 44px export actions and the shared segmented format selector.

Keep instructions local and short. Explain irreversible consequences such as loss of PDF text or JPEG transparency. Remove instructions that repeat a visible control or status.

## Review

Check the four sample files separately and together at desktop and phone widths. Inspect untouched, processing, compressed, over-limit and reset states. Check that a mixed batch retains per-file edits, that a long filename can shrink, and that keyboard focus reaches the percentage slider and advanced controls.
