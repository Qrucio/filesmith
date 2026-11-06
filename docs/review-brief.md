# UI review brief (sent verbatim to Gemini 3.8 Flash high)

Review this interface with the unslop method (Damir Sokolovsky, CC BY 4.0). Do not edit any files. Give a rating and a list of issues.

## The method

Unslopping fixes craft and keeps the product. Features, content and order of sections stay. Every size, color, word and image becomes deliberate. The work runs in nine passes, in this order: spacing, color, icons, copy, type, layout, details, visuals, motion. The screen must not read as a template: swap the product name for another product's and it should no longer fit.

Audit these signs, and note where each one lives:

- Surfaces and color: hue gradients on backgrounds, cards or buttons; gradient text; colored glows or shadows; radial washes or blurred blobs; neon borders; many near-identical tints of one hue; every element highlighted; glass cards with white inner highlights.
- Type: headings at weight 700 to 900; uppercase labels with wide tracking; negative letter spacing on small text; more than a few sizes, or sizes chosen per element instead of from a scale; italic for emphasis; centered long headlines.
- Icons: emoji used as icons; mixed icon sets; mixed sizes or strokes; icons in their own colors; icons that add nothing.
- Copy: exclamation marks; greeting headlines; hype words (supercharge, seamless, unlock, magic); unverifiable claims; mock data like `[X]` or `123,456`; trailing periods on short strings; shouting labels.
- Layout: everything stacked and centered; equal-width cards in a row with identical content shapes; a dead empty band on the first screen; app content shrunk into a narrow centered column; content that does not fill the viewport like a real app.
- Details: inconsistent nested radii; pills everywhere; glowing status pills instead of quiet meta; charts with rainbow bars or glowing bars; stat cards filled with sparklines or icons.
- Visuals: decorative filler (blobs, orbs, floating cubes, glowing grids); a hero with no real visual; placeholder content that means nothing.
- Motion: looping animation on things that are not live; `transition-all`; hover scale; animated width, height, top, left or margins; more than one entrance animation; more than one easing curve.

Checklist to grade against:

- Direction is written and every pass follows it
- Every spacing value is on the 4px scale and equal things have equal sizes
- Icons, labels and numbers each sit in one aligned column
- One tinted neutral ramp, three text roles, one accent with enough contrast
- No hue gradients, gradient text, glows, colored shadows or color blobs
- No emoji left in the interface
- One icon set at one size and stroke
- Type chosen for the character, weights 400 to 600, no uppercase tracked labels, no italic, no negative tracking on small text
- No exclamation marks, no trailing periods on short strings, no greeting headline, no unverified claims
- Numbers in one format with tabular figures
- Nested radii add up
- A hero has a real visual or a product preview with at least one moment, never filler and never a labeled placeholder
- The first screen is composed as a whole with no dead empty band
- No looping or bouncy motion, one easing curve, no animated layout properties
- Template check: if the product name were swapped for another product's, would the screen still fit?

## The product

filesmith, a file converter that runs entirely in the browser. Images now, PDFs now, video later. People arrive with a file and a size limit from somewhere else (an upload form, an inbox) and need the file under that limit without wrecking it. It is not a dropdown, a Convert button, a progress bar and a download: the file is measured on a bench, the size limit is a control you feel, and every output is judged against its source at native resolution with a PSNR verdict.

Direction the designer committed to:

- Product: a local bench for shrinking or reshaping one file until it fits a size limit.
- Character: calibrated, quiet, precise.
- World: an optical bench and a darkroom.
- Moments: the image under a loupe, and the oversized tabular size readout.
- Signature: a hairline tick ruler with a target stop.

## What to look at

Live app, runs on this machine:

- http://localhost:5188/ (empty state)
- http://localhost:5188/?demo=1&limit=500kb (one image at a 500 KB ceiling)
- http://localhost:5188/?demo=1&limit=2mb&loupe=1 (same bench with the loupe open)
- http://localhost:5188/?demo=batch&limit=900kb (four files under one shared limit)

Screenshots, 1440 x 900 at 1x:

- C:\Users\divya\codingfiles\apps\filesmith\shot-empty.png
- C:\Users\divya\codingfiles\apps\filesmith\shot-500.png
- C:\Users\divya\codingfiles\apps\filesmith\shot-pdf.png
- C:\Users\divya\codingfiles\apps\filesmith\shot-loupe.png
- C:\Users\divya\codingfiles\apps\filesmith\shot-diff.png
- C:\Users\divya\codingfiles\apps\filesmith\shot-batch.png

## What to answer

1. A single rating out of 10 for design quality, judged as a designer doing a redline pass, not as a feature review.
2. Every issue you would redline, ordered by severity, each with the file or screen region it lives in and the exact fix you would apply (values, not adjectives).
3. Which checklist lines fail, and which pass.
4. One sentence on whether the screen could belong to another product.
