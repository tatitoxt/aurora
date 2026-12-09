// Ships browser bridge extensions next to the web build. Chromium browsers
// (Chrome, Brave, Edge, Arc, Vivaldi) share one MV3 package; Firefox gets a
// Gecko-specific manifest with an extension id and data-collection disclosure.
import { existsSync, mkdirSync, readdirSync, rmSync, statSync, createWriteStream, readFileSync, writeFileSync } from "node:fs";
import { deflateRawSync } from "node:zlib";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const src = join(root, "extension");
const outDir = join(root, "dist");

if (!existsSync(src)) process.exit(0);

const files = [];
(function walk(dir) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) walk(p);
    else if (name !== "store-listing.md") files.push(p);
  }
})(src);

const baseManifest = JSON.parse(readFileSync(join(src, "manifest.json"), "utf8"));
const firefoxManifest = {
  ...baseManifest,
  background: { scripts: ["background.js"] },
  browser_specific_settings: {
    gecko: {
      id: "bridge@noctbeat.app",
      strict_min_version: "115.0",
      data_collection_permissions: {
        // The bridge reads the playing title/artist/artwork from supported
        // music sites and sends it to the local Noctbeat app on 127.0.0.1.
        // It does not send browsing data to a remote server.
        required: ["websiteActivity"],
      },
    },
  },
};

const variants = [
  { file: "noctbeat-bridge.zip", manifest: baseManifest },
  { file: "noctbeat-bridge-chromium.zip", dir: "bridge-chromium", manifest: baseManifest },
  { file: "noctbeat-bridge-firefox.zip", dir: "bridge-firefox", manifest: firefoxManifest },
];

mkdirSync(outDir, { recursive: true });
for (const variant of variants) {
  const entries = files.map((file) => ({
    path: file,
    name: relative(src, file),
    data: file.endsWith("manifest.json")
      ? Buffer.from(JSON.stringify(variant.manifest, null, 2))
      : readFileSync(file),
  }));
  await writeZip(join(outDir, variant.file), entries);
  if (variant.dir) writeUnpacked(join(outDir, variant.dir), entries);
  console.log(`pack-extension: dist/${variant.file} (${files.length} files)`);
}

function writeUnpacked(out, entries) {
  rmSync(out, { recursive: true, force: true });
  for (const entry of entries) {
    const file = join(out, entry.name);
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, entry.data);
  }
}

async function writeZip(out, entries) {
  // Valid DOS timestamps. A fixed date keeps release packages reproducible;
  // zeroed fields otherwise surface as the invalid date "1980-00-00".
  const dosTime = 0;
  const dosDate = ((2026 - 1980) << 9) | (1 << 5) | 1;
  const chunks = [];
  const central = [];
  let offset = 0;
  for (const entry of entries.sort((a, b) => a.name.localeCompare(b.name))) {
    const name = Buffer.from(entry.name, "utf8");
    const data = entry.data;
    const crc = crc32(data);
    const head = Buffer.alloc(30);
    head.writeUInt32LE(0x04034b50, 0);
    head.writeUInt16LE(20, 4);
    head.writeUInt16LE(0x0800, 6); // UTF-8 names
    head.writeUInt16LE(8, 8); // deflate
    head.writeUInt16LE(dosTime, 10);
    head.writeUInt16LE(dosDate, 12);
    head.writeUInt32LE(crc, 14);
    const deflated = deflateRawSync(data);
    head.writeUInt32LE(deflated.length, 18);
    head.writeUInt32LE(data.length, 22);
    head.writeUInt16LE(name.length, 26);
    chunks.push(head, name, deflated);
    central.push({ name, crc, csize: deflated.length, usize: data.length, offset });
    offset += head.length + name.length + deflated.length;
  }

  const cdStart = offset;
  const cdChunks = [];
  for (const e of central) {
    const h = Buffer.alloc(46);
    h.writeUInt32LE(0x02014b50, 0);
    h.writeUInt16LE(20, 4);
    h.writeUInt16LE(20, 6);
    h.writeUInt16LE(0x0800, 8);
    h.writeUInt16LE(8, 10);
    h.writeUInt16LE(dosTime, 12);
    h.writeUInt16LE(dosDate, 14);
    h.writeUInt32LE(e.crc, 16);
    h.writeUInt32LE(e.csize, 20);
    h.writeUInt32LE(e.usize, 24);
    h.writeUInt16LE(e.name.length, 28);
    h.writeUInt32LE(e.offset, 42);
    cdChunks.push(h, e.name);
    offset += h.length + e.name.length;
  }
  const cdSize = offset - cdStart;
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(central.length, 8);
  end.writeUInt16LE(central.length, 10);
  end.writeUInt32LE(cdSize, 12);
  end.writeUInt32LE(cdStart, 16);

  await new Promise((resolve, reject) => {
    const stream = createWriteStream(out);
    stream.on("error", reject);
    stream.on("finish", resolve);
    stream.end(Buffer.concat([...chunks, ...cdChunks, end]));
  });
}

function crc32(buf) {
  let c = ~0;
  for (let i = 0; i < buf.length; i++) {
    c ^= buf[i];
    for (let k = 0; k < 8; k++) c = c & 1 ? (c >>> 1) ^ 0xedb88320 : c >>> 1;
  }
  return ~c >>> 0;
}
