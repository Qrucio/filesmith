import fs from "node:fs";
import sharp from "sharp";

const W = 612;
const H = 792;

const pages = [
  ["Form 1040-ES", "Estimated Tax for Individuals", "Department of Revenue"],
  ["Schedule A", "Itemized Deductions", "Attachment to Form 1040"],
  ["Statement of Account", "Balance summary and payment history", "Account 88-4410-2291"],
  ["Employment Verification", "Confirmation of current employment", "Human Resources"],
  ["Lease Addendum", "Parking and storage allocation", "Rider dated 12 March"],
  ["Notarised Affidavit", "Sworn statement of residence", "County of Kings"],
  ["Invoice 2291", "Consulting services, October", "Net 30"],
  ["Insurance Certificate", "Certificate of liability coverage", "Policy 77-2201-A"],
  ["Cover Letter", "Submission for review", "Reference GX-2291"],
];

function pageSvg(p, i) {
  const rows = [
    "The undersigned certifies that the information provided in this",
    "document is true and complete to the best of their knowledge.",
    "Retain a copy for your records. Submit the original with all",
    "supporting schedules attached to the address below.",
    "",
    "Full name ................................................................",
    "Reference number ........................................................",
    "Date of issue ..........................................................",
    "",
    "This page is part of a nine page submission. Pages must remain",
    "in order. Do not staple. Do not fold below the signature line.",
    "Any alteration voids the submission and requires resubmission",
    "with a covering letter and a new reference number.",
    "",
    "Signature ..............................................................",
    "Witness ................................................................",
  ];
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${W}" height="${H}" viewBox="0 0 ${W} ${H}">
  <rect width="${W}" height="${H}" fill="#fbfaf7"/>
  <g fill="#1b1a18" font-family="DejaVu Sans, Arial, Helvetica, sans-serif">
    <text x="72" y="70" font-size="9" fill="#6b645c">${p[2]}</text>
    <text x="72" y="104" font-size="22" font-weight="600">${p[0]}</text>
    <text x="72" y="128" font-size="13" fill="#4a453f">${p[1]}</text>
    <line x1="72" y1="142" x2="540" y2="142" stroke="#8f8a83" stroke-width="0.7"/>
    ${rows.map((r, j) => `<text x="72" y="${178 + j * 20}" font-size="11" fill="#2a2825">${r}</text>`).join("\n    ")}
    <text x="72" y="726" font-size="8" fill="#6b645c">Reference GX-2291 / 88-4410-2291</text>
    <text x="440" y="726" font-size="9" fill="#6b645c">Page ${i + 1} of 9</text>
  </g>
  <rect x="40" y="40" width="${W - 80}" height="${H - 80}" fill="none" stroke="#d8d3c9" stroke-width="0.6"/>
</svg>`;
}

const jpegs = [];
for (let i = 0; i < pages.length; i++) {
  const buf = await sharp(Buffer.from(pageSvg(pages[i], i)), { density: 216 })
    .resize(W * 3, H * 3, { fit: "fill" })
    .jpeg({ quality: 88, mozjpeg: true })
    .toBuffer();
  jpegs.push(buf);
}

/* objects: 1 catalog, 2 pages, 3.. font-free. per page: page obj, content, image */
const objs = [];
const pagesId = 2;
let id = 3;
const perPage = [];
for (let i = 0; i < jpegs.length; i++) perPage.push({ page: id++, content: id++, image: id++ });

objs[1] = Buffer.from("<< /Type /Catalog /Pages 2 0 R >>");
objs[pagesId] = Buffer.from(
  `<< /Type /Pages /Kids [${perPage.map((p) => `${p.page} 0 R`).join(" ")}] /Count ${perPage.length} >>`,
);

perPage.forEach((p, i) => {
  const content = `q ${W} 0 0 ${H} 0 0 cm /Im0 Do Q`;
  objs[p.page] = Buffer.from(
    `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${W} ${H}] /Contents ${p.content} 0 R /Resources << /XObject << /Im0 ${p.image} 0 R >> >> >>`,
  );
  objs[p.content] = Buffer.from(
    `<< /Length ${content.length} >>\nstream\n${content}\nendstream`,
  );
  const head = Buffer.from(
    `<< /Type /XObject /Subtype /Image /Width ${W * 3} /Height ${H * 3} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length ${jpegs[i].length} >>\nstream\n`,
  );
  objs[p.image] = Buffer.concat([head, jpegs[i], Buffer.from("\nendstream")]);
});

const chunks = [Buffer.from("%PDF-1.4\n")];
let offset = chunks[0].length;
const offsets = [];
for (let i = 1; i < objs.length; i++) {
  if (!objs[i]) continue;
  offsets[i] = offset;
  const o = Buffer.concat([Buffer.from(`${i} 0 obj\n`), objs[i], Buffer.from("\nendobj\n")]);
  chunks.push(o);
  offset += o.length;
}
const xrefAt = offset;
let xref = `xref\n0 ${objs.length}\n0000000000 65535 f \n`;
for (let i = 1; i < objs.length; i++) {
  xref += (offsets[i] !== undefined ? String(offsets[i]).padStart(10, "0") : "0000000000") + " 00000 n \n";
}
xref += `trailer\n<< /Size ${objs.length} /Root 1 0 R >>\nstartxref\n${xrefAt}\n%%EOF\n`;
chunks.push(Buffer.from(xref));

const out = Buffer.concat(chunks);
fs.writeFileSync("public/samples/scan-pack.pdf", out);
console.log("pages", jpegs.length, "bytes", out.length);

/* a raster poster of page one, for the sample card */
await sharp(Buffer.from(pageSvg(pages[0], 0)), { density: 144 })
  .resize(612, 792)
  .png()
  .toFile("public/samples/scan-pack.png");
