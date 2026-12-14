# FileSmith workbench

Someone with a file to upload needs to see what they can change, whether the result fits, and exactly what will download. Keep the file, page, waveform, filmstrip or batch list in the largest area.

## Layout

- Keep editing tools beside the material they change. Put output settings in the inspector, 360–424px wide on desktop. Keep presets and reset in its heading.
- Start with opt-in compression and a size limit. A blank limit means no ceiling. Accept exact values and unit suffixes. Put KB and MB beside the number as mutually exclusive buttons. Default to KB. The % button reveals the relative slider. A batch limit applies to each file, and the slider uses the largest file as its reference.
- Show format choices directly for one file type. For mixed batches, use one disclosure per type with its current format or PDF mode in the summary. Keep manual quality, codec, effects and page controls near their owning format.
- When Auto changes an image format, show the source and output beside a one-click source format action. Preserve the byte limit on any format change. Warn when the available quality or resolution is poor.
- Keep measured bytes, savings or a blocking error beside the filename and download. Reserve orange Download for changed output. A blocked result must never look ready.
- On narrow screens, stack the editor, settings, result and export controls in reading order. Keep all settings reachable without a floating footer covering them.

## Visual rules

Use the existing theme tokens. Charcoal canvas, graphite inspector, inset fields, warm white text and orange selections keep previews legible. Use thin borders between functional groups. Reserve green for measured savings and warning colors for consequences or errors.

Use IBM Plex Sans at 14px for labels, 13px for metadata, 16px for section headings and 22px for the output size. Use tabular figures and IBM Plex Mono for precise inputs and timecodes. Space related items by 4–8px and separate groups by 16–20px. Use a 40px compression row, 44px export actions and the shared segmented format selector.

Keep instructions local and short. Explain irreversible consequences such as loss of PDF text or JPEG transparency. Remove instructions that repeat a visible control or status.

## Review

Check the four sample files separately and together at desktop and phone widths. Inspect untouched, processing, compressed, over-limit and reset states. Check that a mixed batch retains per-file edits, that a long filename can shrink, and that keyboard focus reaches the percentage slider and advanced controls.
