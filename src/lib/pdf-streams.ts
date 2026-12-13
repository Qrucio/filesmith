// Optional secondary passes only run on the single-revision output of QPDF.
// Limit decoded data before handing compressed object tables to pdf-lib.
export async function inflateBounded(input: Uint8Array, limit: number) {
  if (typeof DecompressionStream === "undefined" || limit <= 0) return;
  const reader = new Blob([input as BlobPart])
    .stream()
    .pipeThrough(new DecompressionStream("deflate"))
    .getReader();
  const chunks: Uint8Array[] = [];
  let length = 0;
  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    length += value.length;
    if (length > limit) {
      await reader.cancel();
      return;
    }
    chunks.push(value);
  }
  if (chunks.length === 1) return chunks[0];
  const result = new Uint8Array(length);
  let offset = 0;
  for (const chunk of chunks) {
    result.set(chunk, offset);
    offset += chunk.length;
  }
  return result;
}

// Count ordinary objects in QPDF's contiguous table. For a packed rewrite,
// the parser consumes the xref and object containers, so exclude those IDs.
// Accept only QPDF's known PNG Up predictor layout. Anything else can still
// use the original QPDF rewrite and the standard image optimizer.
export async function objectCount(bytes: Uint8Array) {
  const decoder = new TextDecoder();
  const tail = decoder.decode(bytes.subarray(-512));
  const offset = Number(/startxref\s+(\d+)\s+%%EOF\s*$/.exec(tail)?.[1]);
  if (bytes[5] !== 0x31 || !Number.isSafeInteger(offset) || offset >= bytes.length) return;
  const header = decoder.decode(bytes.subarray(offset, offset + 512));
  const classic = Number(/^xref\s+0\s+(\d+)/.exec(header)?.[1]);
  if (classic) return classic <= 100000 ? classic - 1 : undefined;
  const xref =
    /^(\d+) 0 obj\n<< \/Type \/XRef \/Length (\d+) \/Filter \/FlateDecode \/DecodeParms << \/Columns (\d+) \/Predictor 12 >> \/W \[ 1 ([1-4]) ([1-2]) \] [ -~]*?\/Size (\d+) [ -~]*?>>\nstream\n/.exec(
      header,
    );
  if (!xref) return;
  const [id, length, columns, width, generation, size] = xref.slice(1).map(Number);
  if (size > 100000 || id !== size - 1 || columns !== 1 + width + generation) return;
  const start = offset + xref[0].length;
  const stride = columns + 1;
  const rows = await inflateBounded(bytes.subarray(start, start + length), stride * size);
  if (rows?.length !== stride * size) return;
  const positions = new Map<number, number>();
  const containers = new Map<number, number>();
  for (let i = 0; i < size; i++) {
    const pos = i * stride;
    if (rows[pos] !== 2) return;
    if (i) for (let j = 1; j <= columns; j++) rows[pos + j] += rows[pos + j - stride];
    if (!i) continue;
    let value = 0;
    for (let j = 0; j < width; j++) value = value * 256 + rows[pos + 2 + j];
    const type = rows[pos + 1];
    if (type === 1) positions.set(i, value);
    else if (type === 2) containers.set(value, (containers.get(value) ?? 0) + 1);
    else return;
  }
  if (positions.get(id) !== offset || containers.size > 512) return;
  let remaining = 16 * 1024 * 1024;
  for (const [ref, count] of containers) {
    const at = positions.get(ref);
    if (!at || at >= offset) return;
    const obj =
      /^(\d+) 0 obj\n<< \/Type \/ObjStm \/Length (\d+) \/Filter \/FlateDecode \/N (\d+) \/First \d+ >>\nstream\n/.exec(
        decoder.decode(bytes.subarray(at, at + 160)),
      );
    if (!obj || Number(obj[1]) !== ref || Number(obj[3]) !== count) return;
    const dataStart = at + obj[0].length;
    const data = await inflateBounded(bytes.subarray(dataStart, dataStart + Number(obj[2])), remaining);
    if (!data) return;
    remaining -= data.length;
  }
  return size - 2 - containers.size;
}
