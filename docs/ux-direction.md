# filesmith, UX direction

Working notes from a design debate. Not a spec yet. Reviewed adversarially by Gemini 3.8 Flash across four revisions, ending at 8.88/10.

---

## The thesis

Every converter asks the wrong question. Ours asks "what format do you want" when the user is really thinking "where is this file going, and what will let it through".

So filesmith stops being a format picker and becomes a destination solver. You state the requirement. It works backward to the best file that satisfies it.

That single inversion is what makes it both powerful and simple. Simple, because the app does the thinking. Powerful, because it shows its work and lets you override any part of it.

---

## Four ideas carry the whole product

### 1. You type the constraint, not slide a dial

The primary control is one editable sentence.

```
keep under [ 2 MB ]  →  1.94 MB via quality 75, 2400 px. It had to soften the sky.
```

Type a number, click a detent (500 KB, 1 MB, 5 MB, 25 MB), or paste a requirement. The engine binary-searches quality and downscale together to find the highest fidelity that fits under the ceiling. Every number in the result is a scrub handle. Touch one and the sentence flips to `manual override`, with a single glyph to snap back.

There is no separate dial. A dial next to a constraint is two ways to do the same thing, and the presence of a knob invites people to fiddle with something they already told the app to solve.

### 2. The ceiling is the promise. Quality is the currency.

The invariant is "nothing leaves over the limit". Never "the estimate was accurate".

So when the real encode disagrees with the sample, the engine re-solves that file downward until it fits. The size in the row updates. The verdict badge updates. The ceiling holds.

But a ceiling with no floor turns the app into a machine that quietly destroys documents to hit a number. So there is a breaker: if holding the ceiling would push the file from `softened` into `artifacted`, it stops and asks.

> 1 MB limit requires severe artifacting. [Force it] [Keep original] [Change format]

A tool that refuses to silently ruin your file is worth more than one that always says yes.

### 3. Evidence, not adjectives

Everyone claims "high quality" and "excellent compression". We measure and show.

- **Three states, no score.** `indistinguishable`, `softened`, `artifacted`. A 0 to 100 quality score is fabricated precision. SSIM and Butteraugli are non-linear and task-dependent, and turning them into "94/100" makes the number up.
- **Two anchors, not a thumbnail.** A whole-image preview hides damage, because damage is invisible at thumbnail scale. So the verdict comes from two native-resolution 512 px patches. One from the highest-detail region, where detail loss shows. One from the smoothest gradient region, where banding and blocking show. Worst of the two decides the verdict.
- **The loupe.** Hover anywhere and get a native-resolution tile of that exact spot. Hold a modifier to flick between source, output, and an amplified difference matte.
- **A before/after wipe** that opens pre-zoomed to the worst patch, never a full frame.

The verdict is the app's opinion. The loupe is yours.

### 4. Nothing is saved until you mean it

Staged bytes live in a temp cache, capped and evicted LRU. The dock shows the real measured size and the real verdict. Nothing hits your disk until you press Enter, drag it out, copy it, or hit Save All.

This kills the three things that make utilities feel dangerous: orphaned files in the source folder, `photo (1).jpg` litter after every experiment, and cloud sync clients locking a file mid-encode.

Drag-out materializes a real temp file at drag start. Platform file promises are unreliable across apps, and a 40 ms write beats a broken drop.

---

## The three screens

### No file

Drop zone, recent files, saved constraints.

A saved constraint is a named thing you can reuse and hand to someone: `Grant portal, PDF, under 2 MB, 300 DPI`. Portals publish the same rules every month. Decode once, reuse forever.

### One file

```
┌────────────────────────────────────────────────┐
│                                                │
│          [ preview · before/after wipe ]       │
│                                                │
├────────────────────────────────────────────────┤
│ keep under [ 2 MB ] → 1.94 MB · q75 · 2400 px  │
│ indistinguishable        [loupe]  [receipt]    │
├────────────────────────────────────────────────┤
│  photo.optimized.jpg    1.94 MB     staged  ▤  │
└────────────────────────────────────────────────┘
```

On arrival, before anyone touches anything, the app picks the knee: the point on the quality-to-size curve where more quality starts costing disproportionate bytes. The result is one sentence.

> 18.4 MB → 1.9 MB. No visible change.

That is the whole simple path. A user who came to make a thing smaller is done in one gesture and never sees a control.

Three refinements on top of that default:

**Small files exempt themselves.** Under the active ceiling, or under 250 KB, the file locks to lossless pass-through. "Already 78 KB, well under the 2 MB limit. Nothing to do." Options are change format, or force it smaller anyway. The app does not invent a compression problem for a file that already cleared the hurdle.

**Unreachable targets are negotiated, not faked.** PNG photos cannot hit 200 KB at full quality. The app says so and offers the trade: "Under 200 KB requires JPEG. Accept, or stay PNG at 340 KB?"

**Upscaling is refused.** Ask for 300 DPI from a 120 DPI scan and it answers: "This source is 120 DPI. Asking for 300 adds bytes, not detail."

### Many files

Rows, not cards. One line per file with name, input size, output size, delta, and status. At 180 files a carousel is unscannable and wastes the whole vertical axis.

```
260 files · under 2 MB each · measuring 34/80
─────────────────────────────────────────────
 scan_001.pdf    18.4 MB  →  1.94 MB   -89%   ✓
 scan_002.pdf    12.1 MB  →  1.82 MB   -85%   ✓
 scan_003.pdf    31.0 MB  →  ~1.9 MB   -94%   ·
```

The list measures itself. On ingest each file gets a stratified native-resolution sample: eight 512 px tiles per image, five spread pages per PDF. Tens of milliseconds each, which turns guessing into measuring. Rows appear with a tilde, then resolve to exact numbers, and the header shows progress. By the time a human has looked at anything, the numbers are real.

Total-budget mode works the same way as a running budget, so "under 100 MB across the batch" is one constraint, not arithmetic homework.

**Many-to-one is a different shape.** Merging 40 scans into one PDF switches to an orderable page view, because order is the entire job and a list hides it. Many-to-many keeps the list.

### Precedence, in one sentence

Files inherit the session baseline until individually touched. A touched file is pinned, is excluded from later baseline edits, and Option-click snaps it back. Mixed selections show `Mixed` on the chip with exactly two choices: align to selection, or reset to baseline.

Pinned uses its own glyph. Amber is reserved for one meaning only: the engine traded fidelity to hold the ceiling.

---

## PDFs are not images, and the UI should admit it

A PDF has no single quality setting. Its size comes from embedded images, their effective DPI, fonts, vectors, and metadata.

So opening a PDF runs a one-time parse that builds an image inventory: every embedded image with its pixel dimensions, effective DPI, and compression. Output size becomes an analytic sum, which is why the sentence updates at 60 fps on a 300-page document instead of re-rendering it. Commit is the only time pages get touched, and it streams: page one lands in about 200 ms, the rest fill in, cancel is instant.

The surface is identical to the image case. Only the mechanics change. Users should not have to learn two apps.

---

## Small details that do a lot of work

**Cmd+C round trip.** Paste a screenshot, tune it, copy back to the clipboard, paste into Slack. No filesystem at all. This is probably the most-used path in the whole app.

**The receipt.** On save, one line you can screenshot or paste:

> photo.jpg · 18.4 MB → 1.9 MB · 90% smaller · visually identical · fits Gmail's 25 MB limit

This is what replaces the progress bar psychologically. Confirmation without the wait.

**Filename is a chip.** Portals reject weird names and nobody remembers to fix it until the rejection.

**No "Download".** The app never downloads anything. The file is on your machine, and you drag it out or copy it.

**Portable constraints.** A named constraint exports as a small plain-text profile a teammate can import. One person decodes a hostile portal once for fifty applicants.

**No network indicator, no offline switch.** That is security theatre, and it needs firewall permissions that trip antivirus. Trust comes from shipping no network code, signing the binary, and one honest line in the footer.

---

## What the debate killed

Recorded because the reasoning matters more than the conclusion.

| Killed | Why |
| --- | --- |
| Live full-res encoding on every slider tick | Hitting a byte target requires a binary search of re-encodes. Continuous means pegged cores and thermal throttling. Fixed with a proxy resolution for preview, a native tile for the verdict, and the full encode only on commit. |
| Converting with no commit step at all | Reads as "no brakes". Users need to know which thing is a preview and which is a file. The staging dock keeps the instant feedback and restores the distinction. |
| An 800 ms auto-commit timer | Ghost writes. Cloud sync clients lock the file mid-encode, then you get `EBUSY` or `photo (1).jpg`. Filesystem writes never happen on a timer. |
| The size dial as the primary control | Redundant with the constraint sentence, and a knob invites fiddling with a solved problem. |
| A 0 to 100 perceptual quality score | Fabricated precision in an app whose whole voice is "we do not pretend". Replaced with three states and a diff. |
| A horizontal card carousel for batch | Unscannable past four items. Vertical rows, delta column. |
| Parsing portal instruction text with a regex | Real portal rules are contradictory and badly written. A scraper guessing numbers is exactly the silent ambiguity this app is built to avoid. Named portable profiles instead. |
| The offline toggle and network LED | Theatre, and it needs packet filtering drivers. |

Scores through the revisions: 5.2, 7.1, 8.1, 8.88.

---

## Still open

- Does the ceiling matter more, or does "just make it smaller" matter more? If it is the second, the constraint field is third in the hierarchy, not first.
- Eight tiles per image is a heuristic. One small busy subject against a huge empty sky can sample badly. The amber dot discloses it, but it is still a wobble.
- The constraint sentence is a lot of text to be the primary control. It wraps on narrow windows, and dynamic number widths cause reflow jitter during a scrub. Needs fixed-width numerals and a deliberate two-line break.
- `measuring 34 of 80` is a progress bar by another name. It is different because it runs while the user is doing something else, but that is an argument, not a proof.
- Pinned, re-snap, and amber are three words the user has to learn in an app that otherwise has one.
- What happens on a file that is already tiny, already the right format, and already under the limit. The honest answer might be "do nothing and say so", which is a strange thing for a converter to do.
