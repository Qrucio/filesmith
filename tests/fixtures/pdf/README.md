Public-domain regression fixtures, embedded locally so tests need no network.

- [Charles May receipt, 1828–29](https://commons.wikimedia.org/wiki/File:Charles_May_Receipt,_1828-9.jpg) includes faded handwriting and printed type.
- [Edison electric lamp patent, 1880](https://www.archives.gov/files/historical-docs/doc-content/images/edison-patent-light-bulb-l.jpg) from the US National Archives includes fine lines and signatures. Re-encoded at JPEG quality 94.

Run `npx playwright test tests/pdf-performance.spec.ts --project=chromium --workers=2` with Poppler's `pdftoppm` on PATH. The test renders the originals and exports at 432 DPI and compares them at 150 DPI, including a separate error limit on high-contrast edges.

Cold timing starts with the production PDF module import after the file is in memory and ends after output verification. The default workload is 40 numbered photos. To rerun an existing 40-scan benchmark, set `PDF_SCAN_40` to the local path of a PDF with 40 optimizable JPEGs. Use synthetic data only. The emulated mobile profile changes the user agent, touch and viewport on the same host CPU and RAM.

Linux runs sample proportional resident memory across the launched browser process tree. Both baseline and peak include browser overhead. Short-lived spikes between samples can be missed. CI archives the measurements per browser without timing gates on shared runners.
