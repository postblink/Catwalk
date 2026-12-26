import { createHash, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { describe, expect, it } from "vitest";
import { buildFeed, isSigned } from "./update-feed.mjs";

const b64 = (data) => Buffer.from(data).toString("base64");

/** A throwaway minisign key pair, in the form Tauri keeps them. */
function keyPair() {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const id = randomBytes(8);
  const raw = Buffer.from(publicKey.export({ format: "jwk" }).x, "base64url");
  return {
    publicKey: b64(`untrusted comment: key\n${b64(Buffer.concat([Buffer.from("Ed"), id, raw]))}\n`),
    sign(file) {
      const own = sign(null, createHash("blake2b512").update(file).digest(), privateKey);
      const comment = "timestamp:1\tfile:x";
      const global = sign(null, Buffer.concat([own, Buffer.from(comment)]), privateKey);
      const main = Buffer.concat([Buffer.from("ED"), id, own]);
      return b64(`untrusted comment: sig\n${b64(main)}\ntrusted comment: ${comment}\n${b64(global)}\n`);
    },
  };
}

const ours = keyPair();

function release(change = (files) => files) {
  const files = {};
  for (const name of [
    "Catwalk_0.2.0_amd64.AppImage",
    "Catwalk_aarch64.app.tar.gz",
    "Catwalk_0.2.0_x64-setup.exe",
    "Catwalk_0.2.0_x64_en-US.msi",
    "Catwalk_0.2.0_amd64.deb",
  ]) {
    files[name] = Buffer.from(`contents of ${name}`);
    files[`${name}.sig`] = Buffer.from(ours.sign(files[name]));
  }
  files["Catwalk_0.2.0_aarch64.dmg"] = Buffer.from("dmg");
  change(files);
  return {
    names: Object.keys(files),
    read: (name) => files[name],
    tag: "v0.2.0",
    version: "0.2.0",
    publicKey: ours.publicKey,
  };
}

describe("buildFeed", () => {
  it("offers every self-updating install its own file", () => {
    const { version, platforms } = buildFeed(release());
    expect(version).toBe("0.2.0");
    const file = (key) => platforms[key].url.split("/").pop();
    expect(Object.keys(platforms)).toHaveLength(7);
    expect(file("linux-x86_64")).toBe("Catwalk_0.2.0_amd64.AppImage");
    expect(file("darwin-aarch64")).toBe("Catwalk_aarch64.app.tar.gz");
    expect(file("windows-x86_64-nsis")).toBe("Catwalk_0.2.0_x64-setup.exe");
    expect(file("windows-x86_64-msi")).toBe("Catwalk_0.2.0_x64_en-US.msi");
    expect(platforms["linux-x86_64"].url).toContain("/releases/download/v0.2.0/");
  });

  it.each([
    ["a platform is missing", (f) => delete f["Catwalk_aarch64.app.tar.gz"], /found 0/],
    ["a signature is missing", (f) => delete f["Catwalk_0.2.0_x64_en-US.msi.sig"], /no signature/],
    ["a file was changed", (f) => (f["Catwalk_0.2.0_amd64.AppImage"] = Buffer.from("x")), /isn't signed/],
    [
      "another key signed it",
      (f) => (f["Catwalk_0.2.0_x64-setup.exe.sig"] = Buffer.from(keyPair().sign(f["Catwalk_0.2.0_x64-setup.exe"]))),
      /isn't signed/,
    ],
    ["an old installer is still there", (f) => (f["Catwalk_0.1.1_x64-setup.exe"] = Buffer.from("old")), /found 2/],
  ])("refuses when %s", (_, change, message) => {
    expect(() => buildFeed(release(change))).toThrow(message);
  });

  it("refuses a tag that isn't the app's version", () => {
    expect(() => buildFeed({ ...release(), tag: "v0.2.1" })).toThrow(/the app says it is 0\.2\.0/);
    expect(() => buildFeed({ ...release(), tag: "main" })).toThrow();
  });
});

it("doesn't accept something that isn't a signature", () => {
  expect(isSigned(Buffer.from("x"), "", ours.publicKey)).toBe(false);
  expect(isSigned(Buffer.from("x"), b64("one\ntwo"), ours.publicKey)).toBe(false);
});
