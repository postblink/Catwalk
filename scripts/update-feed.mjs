// Writes latest.json, the file installed copies of Catwalk read to find updates.
//
//   node scripts/update-feed.mjs <folder with the release's files> <tag>
//
// Runs once, after every installer is on the release. It refuses to write a
// feed that would leave a platform behind or offer an update that installed
// copies would reject.

import { createHash, createPublicKey, verify } from "node:crypto";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const DOWNLOADS = "https://github.com/postblink/Catwalk/releases/download";

/** Every kind of install that updates itself, and the file it updates from. */
export const TARGETS = [
  { ending: "_amd64.AppImage", keys: ["linux-x86_64", "linux-x86_64-appimage"] },
  { ending: "_aarch64.app.tar.gz", keys: ["darwin-aarch64", "darwin-aarch64-app"] },
  { ending: "-setup.exe", keys: ["windows-x86_64", "windows-x86_64-nsis"] },
  { ending: ".msi", keys: ["windows-x86_64-msi"] },
];

const lines = (base64) => Buffer.from(base64, "base64").toString().split("\n");

/** Is this file signed with the key built into the app? Both are minisign files, as Tauri stores them. */
export function isSigned(file, signature, publicKey) {
  const key = Buffer.from(lines(publicKey)[1] ?? "", "base64");
  const [, main, comment = "", global = ""] = lines(signature);
  const signed = Buffer.from(main ?? "", "base64");
  if (key.length !== 42 || signed.length !== 74) return false;
  if (signed.subarray(0, 2).toString() !== "ED" || !signed.subarray(2, 10).equals(key.subarray(2, 10))) return false;
  const ed25519 = createPublicKey({
    key: { kty: "OKP", crv: "Ed25519", x: key.subarray(10).toString("base64url") },
    format: "jwk",
  });
  const own = signed.subarray(10);
  const trusted = Buffer.from(comment.replace(/^trusted comment: /, ""));
  return (
    verify(null, createHash("blake2b512").update(file).digest(), ed25519, own) &&
    verify(null, Buffer.concat([own, trusted]), ed25519, Buffer.from(global, "base64"))
  );
}

export function buildFeed({ names, read, tag, version, publicKey, date = new Date() }) {
  if (tag !== `v${version}`) throw new Error(`The tag is ${tag}, but the app says it is ${version}.`);
  const platforms = {};
  for (const { ending, keys } of TARGETS) {
    const found = names.filter((name) => name.endsWith(ending));
    if (found.length !== 1) throw new Error(`Expected one file ending in ${ending}, found ${found.length}.`);
    const [name] = found;
    // The Mac file has no version in its name, so it isn't checked here.
    if (!name.endsWith(".app.tar.gz") && !name.includes(`_${version}_`)) {
      throw new Error(`${name} isn't version ${version}.`);
    }
    if (!names.includes(`${name}.sig`)) throw new Error(`${name} has no signature.`);
    const signature = read(`${name}.sig`).toString().trim();
    if (!isSigned(read(name), signature, publicKey)) {
      throw new Error(`${name} isn't signed with the key that installed copies of Catwalk trust.`);
    }
    const url = `${DOWNLOADS}/${encodeURIComponent(tag)}/${encodeURIComponent(name)}`;
    for (const key of keys) platforms[key] = { signature, url };
  }
  return { version, pub_date: date.toISOString(), platforms };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [folder, tag] = process.argv.slice(2);
  const config = JSON.parse(readFileSync(new URL("../src-tauri/tauri.conf.json", import.meta.url), "utf8"));
  const feed = buildFeed({
    names: readdirSync(folder),
    read: (name) => readFileSync(join(folder, name)),
    tag,
    version: config.version,
    publicKey: config.plugins.updater.pubkey,
  });
  writeFileSync(join(folder, "latest.json"), JSON.stringify(feed, null, 2));
  console.log(`latest.json offers ${feed.version} to ${Object.keys(feed.platforms).join(", ")}`);
}
