#!/usr/bin/env node
import { readFileSync } from "node:fs";

const errors = [];
const branding = JSON.parse(readFileSync(new URL("../branding.json", import.meta.url), "utf8"));
const fail = (message) => errors.push(message);

if (!Number.isSafeInteger(branding.licenseProductId) || branding.licenseProductId <= 0) {
  fail("licenseProductId must be a positive Lemon Squeezy product ID.");
}

let checkout;
try {
  checkout = new URL(branding.checkoutUrl);
} catch {
  fail("checkoutUrl must be a valid URL.");
}
if (
  !checkout ||
  checkout.protocol !== "https:" ||
  checkout.hostname !== "noctbeat.lemonsqueezy.com" ||
  !/^\/checkout\/buy\/[A-Za-z0-9_-]+$/.test(checkout.pathname) ||
  /REPLACE_WITH|placeholder|example/i.test(branding.checkoutUrl)
) {
  fail("checkoutUrl must be a real HTTPS noctbeat.lemonsqueezy.com checkout URL.");
}

let homepage;
try {
  homepage = new URL(branding.homepage);
} catch {
  fail("homepage must be a valid public HTTPS URL.");
}
if (!homepage || homepage.protocol !== "https:" || /REPLACE_WITH|placeholder|example/i.test(branding.homepage)) {
  fail("homepage must be a real public HTTPS domain.");
}

const tauriConfig = JSON.parse(readFileSync(new URL("../src-tauri/tauri.conf.json", import.meta.url), "utf8"));
const updaterPubkey = tauriConfig.plugins?.updater?.pubkey;
if (typeof updaterPubkey !== "string" || !updaterPubkey.startsWith("dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6") || updaterPubkey.length < 80) {
  fail("src-tauri/tauri.conf.json needs the real minisign updater public key.");
}

if (errors.length) {
  for (const error of errors) console.error(`Release configuration error: ${error}`);
  process.exitCode = 1;
} else {
  console.log("Public release configuration is complete.");
}
