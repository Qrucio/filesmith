import { deflateSync } from "node:zlib";
import { readFileSync } from "node:fs";

// Keep the exact JPEG and uncompressed drawing commands available for byte-level assertions.
export const photo = readFileSync("public/samples/photo-1018.jpg");
export const title = "Alpine field notes";
export const link = "https://example.org/trail";

function stream(data: string, attributes = "") {
  return `<< ${attributes} /Length ${data.length} >>\nstream\n${data}\nendstream`;
}

export function interactivePdf(signature?: "flagged" | "unflagged", gray?: Buffer) {
  const flags = signature === "flagged" ? "/SigFlags 3" : "";
  const fonts = "<< /Font << /F1 5 0 R >> >>";
  const contents = `q 504 0 0 336 54 330 cm /Photo Do Q
    BT /F1 26 Tf 54 704 Td (${title}) Tj ET
    BT /F1 14 Tf 54 278 Td (Observer) Tj ET
    0.1 0.3 0.6 rg BT /F1 14 Tf 54 218 Td (Trail map) Tj ET
    ${"q 0.1 0.3 0.6 rg 54 186 504 1 re f Q\n".repeat(300)}`;
  const objects = [
    "<< /Type /Catalog /Pages 2 0 R /AcroForm 9 0 R >>",
    "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
    `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R
      /Resources << /Font << /F1 5 0 R >> /XObject << /Photo 6 0 R >> >>
      /Annots [7 0 R 8 0 R${signature ? " 11 0 R" : ""}] >>`,
    stream(contents),
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    stream(
      (gray ?? photo).toString("latin1"),
      `/Type /XObject /Subtype /Image /Width 3200 /Height 2133 /ColorSpace /${gray ? "DeviceGray" : "DeviceRGB"} /BitsPerComponent 8 /Filter /DCTDecode`,
    ),
    `<< /Type /Annot /Subtype /Link /Rect [54 214 115 231] /Border [0 0 0] /A << /S /URI /URI (${link}) >> >>`,
    `<< /Type /Annot /Subtype /Widget /FT /Tx /T (Observer) /V (Ada) /F 4 /Rect [130 270 400 296]
      /P 3 0 R /AP << /N 10 0 R >> >>`,
    `<< /Fields [8 0 R${signature ? " 11 0 R" : ""}] /DR ${fonts} /DA (/F1 14 Tf 0 g) ${flags} >>`,
    stream(
      "0.95 g 0 0 270 26 re f 0 g BT /F1 14 Tf 8 8 Td (Ada) Tj ET",
      `/Type /XObject /Subtype /Form /BBox [0 0 270 26] /Resources ${fonts}`,
    ),
  ];
  // A signature marker, not a cryptographically valid signature.
  if (signature) {
    objects.push(`<< /Type /Annot /Subtype /Widget /FT /Sig /T (Approval) /Rect [0 0 0 0]
      /V << /Type /Sig /ByteRange [0 80 100 200] /Contents <0000> >> >>`);
  }
  return assemble(objects);
}

// A blank page with a Ghostscript-generated password dictionary (open password "demo").
export function lockedPdf() {
  const id = "<E82CE69B0C47041CABB34146243A9F6A>";
  return assemble(
    [
      "<< /Type /Catalog /Pages 2 0 R >>",
      "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
      "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>",
      `<< /Filter /Standard /V 2 /Length 128 /R 3 /P -4
        /O <e686304519e26c00ab0430b351d9db2bff9e0b4a5406322b666626cb139ee9d8>
        /U <ed95968c270848a7a4722d8c0766a90c28bf4e5e4e758a4164004e56fffa0108> >>`,
    ],
    `/ID [${id} ${id}] /Encrypt 4 0 R`,
  );
}

function assemble(objects: string[], trailer = "") {
  let pdf = "%PDF-1.7\n";
  let xref = `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (const [index, object] of objects.entries()) {
    xref += `${String(pdf.length).padStart(10, "0")} 00000 n \n`;
    pdf += `${index + 1} 0 obj\n${object}\nendobj\n`;
  }
  return Buffer.from(
    `${pdf}${xref}trailer\n<< /Root 1 0 R ${trailer} /Size ${objects.length + 1} >>\nstartxref\n${pdf.length}\n%%EOF\n`,
    "latin1",
  );
}

// Like a phone scan, the image is placed at one pixel per point and the
// color space is an indirect object separate from the JPEG.
export function profiledScan(jpeg: Buffer, profile: Buffer) {
  return assemble([
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
    `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1200 800] /Contents 4 0 R
      /Resources << /XObject << /Scan 5 0 R >> >> >>`,
    stream("q 1200 0 0 800 0 0 cm /Scan Do Q"),
    stream(
      jpeg.toString("latin1"),
      "/Type /XObject /Subtype /Image /Width 1200 /Height 800 /ColorSpace 6 0 R /BitsPerComponent 8 /Filter /DCTDecode",
    ),
    "[/ICCBased 7 0 R]",
    stream(profile.toString("latin1"), "/N 3 /Alternate /DeviceRGB"),
  ]);
}

// A compressed wrapper around an EXIF-tagged JPEG, with an indirect
// device color space and an explicit but identity sample mapping.
export function wrappedPhoto(jpeg: Buffer) {
  return assemble([
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
    `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 360 240] /Contents 4 0 R
      /Resources << /XObject << /Scan 5 0 R >> >> >>`,
    stream("q 360 0 0 240 0 0 cm /Scan Do Q"),
    stream(
      deflateSync(jpeg).toString("latin1"),
      "/Type /XObject /Subtype /Image /Width 1200 /Height 800 /ColorSpace 6 0 R /BitsPerComponent 8 /Decode [0 1 0 1 0 1] /Filter [/FlateDecode /DCTDecode]",
    ),
    "/DeviceRGB",
  ]);
}

export function ownerProtectedPdf() {
  const id = "<9b3f121f39a5d4d4290149f39abf366c>";
  return assemble(
    [
      "<< /Type /Catalog /Pages 2 0 R >>",
      "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
      "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>",
      `<< /Filter /Standard /V 2 /Length 128 /R 3 /P -4
      /O <63e5268dacfd2347341f2d7a468233c2e8dd0f4c3657e16eb994ea329652f52f>
      /U <507344c488bdad248deba57652f68e1728bf4e5e4e758a4164004e56fffa0108> >>`,
    ],
    `/ID [${id} ${id}] /Encrypt 4 0 R`,
  );
}

export function oversizePages(padded = false) {
  return assemble([
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 72] /Contents 5 0 R /Resources << >> >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 841.89 1190.55] /Rotate 90 /Contents 5 0 R /Resources << >> >>",
    stream("0 0 1 rg 0 0 72 72 re f\n" + (padded ? "% padding\n".repeat(50000) : "")),
  ]);
}

export function largeScan(jpeg: Buffer, width: number, height: number) {
  const adobe = Buffer.from([0xff, 0xee, 0, 14, 65, 100, 111, 98, 101, 0, 100, 0, 0, 0, 0, 1]);
  const scan = Buffer.concat([jpeg.subarray(0, 2), adobe, jpeg.subarray(2)]);
  return assemble([
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
    `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${width} ${height}] /Contents 4 0 R
      /Resources << /XObject << /Scan 5 0 R >> >> >>`,
    stream(`q ${width} 0 0 ${height} 0 0 cm /Scan Do Q`),
    stream(
      scan.toString("latin1"),
      `/Type /XObject /Subtype /Image /Width ${width} /Height ${height} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode`,
    ),
  ]);
}

// Like a browser print job, each subset has its own encoding and a copy
// of the same glyph instructions. Only the instruction streams can be shared.
export function repeatedGlyphs() {
  const font = (base: number) => `<< /Type /Font /Subtype /Type3 /FontBBox [0 0 600 700]
    /FontMatrix [0.001 0 0 0.001 0 0] /FirstChar 65 /LastChar 66 /Widths [600 600]
    /Encoding << /Type /Encoding /Differences [65 /A /B] >>
    /CharProcs << /A ${base} 0 R /B ${base + 1} 0 R >> /Resources << >> >>`;
  const glyph = (offset: number) => {
    const lines = Array.from(
      { length: 220 },
      (_, i) => `${(i * 77) % 513} ${(i * 23 + offset) % 680} 4 4 re f`,
    ).join("\n");
    return stream(deflateSync("600 0 0 0 600 700 d1\n" + lines).toString("latin1"), "/Filter /FlateDecode");
  };
  return assemble([
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Annots [11 0 R] /Resources << /Font << /F1 5 0 R /F2 6 0 R >> >> >>",
    stream("BT /F1 72 Tf 60 600 Td (AB) Tj /F2 72 Tf 0 -100 Td (BA) Tj ET"),
    font(7),
    font(9),
    glyph(0),
    glyph(80),
    glyph(0),
    glyph(80),
    `<< /Type /Annot /Subtype /Link /Rect [60 600 160 650] /A << /S /URI /URI (${link}) >> >>`,
  ]);
}

export function repeatedPhoto() {
  const image = stream(
    photo.toString("latin1"),
    "/Type /XObject /Subtype /Image /Width 3200 /Height 2133 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode",
  );
  return assemble([
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>",
    ...[0, 1].map(
      (i) => `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents ${5 + i} 0 R
      /Resources << /XObject << /Photo ${7 + i} 0 R >> >> >>`,
    ),
    stream("q 126 0 0 84 0 0 cm /Photo Do Q"),
    stream("q 504 0 0 336 0 0 cm /Photo Do Q"),
    image,
    image,
  ]);
}

export function partialRedactionPdf() {
  const fonts = "<< /Font << /F1 7 0 R >> >>";
  return assemble([
    "<< /Type /Catalog /Pages 2 0 R /AcroForm 13 0 R /StructTreeRoot 16 0 R >>",
    "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>",
    `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 5 0 R
      /Resources << /Font << /F1 7 0 R >> /XObject << /Photo 8 0 R >> >>
      /Annots [9 0 R 11 0 R] >>`,
    `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 6 0 R
      /Resources << /Font << /F1 7 0 R >> >>
      /Annots [10 0 R 12 0 R] >>`,
    stream("q 504 0 0 336 54 330 cm /Photo Do Q\nBT /F1 24 Tf 54 704 Td (CONFIDENTIAL CODE 9942) Tj ET"),
    stream("BT /F1 20 Tf 54 704 Td (Public summary) Tj ET\nBT /F1 14 Tf 54 218 Td (Public guide) Tj ET"),
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    stream(
      photo.toString("latin1"),
      "/Type /XObject /Subtype /Image /Width 3200 /Height 2133 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode",
    ),
    "<< /Type /Annot /Subtype /Link /StructParent 7 /Rect [54 690 280 725] /Border [0 0 0] /A << /S /URI /URI (https://example.org/secret) >> >>",
    "<< /Type /Annot /Subtype /Link /StructParent 8 /Rect [54 214 160 231] /Border [0 0 0] /A << /S /URI /URI (https://example.org/public) >> >>",
    `<< /Type /Annot /Subtype /Widget /FT /Tx /T (SecretKey) /V (TOP-SECRET-KEY) /F 4 /Rect [130 270 400 296]
      /P 3 0 R /AP << /N 14 0 R >> >>`,
    `<< /Type /Annot /Subtype /Widget /FT /Tx /T (Reviewer) /V (Ada) /F 4 /Rect [130 270 400 296]
      /P 4 0 R /AP << /N 15 0 R >> >>`,
    `<< /Fields [11 0 R 12 0 R] /DR ${fonts} /DA (/F1 14 Tf 0 g) >>`,
    stream(
      "0.95 g 0 0 270 26 re f 0 g BT /F1 14 Tf 8 8 Td (TOP-SECRET-KEY) Tj ET",
      `/Type /XObject /Subtype /Form /BBox [0 0 270 26] /Resources ${fonts}`,
    ),
    stream(
      "0.95 g 0 0 270 26 re f 0 g BT /F1 14 Tf 8 8 Td (Ada) Tj ET",
      `/Type /XObject /Subtype /Form /BBox [0 0 270 26] /Resources ${fonts}`,
    ),
    "<< /Type /StructTreeRoot /K [17 0 R 18 0 R] /ParentTree << /Nums [7 17 0 R 8 18 0 R] >> >>",
    "<< /Type /StructElem /P 16 0 R /S /Link /Pg 3 0 R /Alt (PRIVATE LINK LABEL) /K << /Type /OBJR /Obj 9 0 R >> >>",
    "<< /Type /StructElem /P 16 0 R /S /Link /Pg 4 0 R /Alt (Public link label) /K << /Type /OBJR /Obj 10 0 R >> >>",
  ]);
}

// Separate JPEG objects with per-page comments, large enough to exercise
// concurrent inspection and image encoding without storing a large fixture.
export function scanBatch(signed = false) {
  const pages = Array.from({ length: 8 }, (_, i) => 3 + 3 * i);
  const form = signed ? "/AcroForm << /Fields [] /SigFlags 3 >>" : "";
  const objects = [
    `<< /Type /Catalog /Pages 2 0 R ${form} >>`,
    `<< /Type /Pages /Count 8 /Kids [${pages.map((id) => id + " 0 R").join(" ")}] >>`,
  ];
  for (const id of pages) {
    const jpeg = Buffer.concat([
      photo.subarray(0, 2),
      Buffer.from([0xff, 0xfe, 0, id + 2]),
      Buffer.alloc(id, 65),
      photo.subarray(2),
    ]);
    objects.push(
      `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 720 480] /Contents ${id + 1} 0 R
        /Resources << /XObject << /Photo ${id + 2} 0 R >> >> >>`,
      stream("q 720 0 0 480 0 0 cm /Photo Do Q"),
      stream(jpeg.toString("latin1"),
        "/Type /XObject /Subtype /Image /Width 3200 /Height 2133 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode"),
    );
  }
  return assemble(objects);
}
