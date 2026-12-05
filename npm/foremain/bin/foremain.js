#!/usr/bin/env node
// Run the foremain binary of this package's version without installing it
// (design 35.10). The release archive for this computer and SHA256SUMS are
// downloaded into a temporary directory, the archive's SHA-256 is checked
// against SHA256SUMS, the binary runs with this command's arguments, and the
// directory is removed. No install script; no dependencies.
//
// FOREMAIN_BASE_URL: the directory holding the archives and SHA256SUMS
// (https://, http:// or file://), for a mirror or a local copy.
'use strict';

const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const { version } = require('../package.json');

const REPO = 'dfarrel1/foremain';
const TARGETS = {
  'darwin-arm64': 'aarch64-apple-darwin',
  'darwin-x64': 'x86_64-apple-darwin',
  'linux-x64': 'x86_64-unknown-linux-musl',
  'linux-arm64': 'aarch64-unknown-linux-musl',
};

async function get(url) {
  if (url.startsWith('file://')) return fs.readFileSync(new URL(url));
  const res = await fetch(url);
  if (!res.ok) throw new Error(`could not download ${url}: HTTP ${res.status}`);
  return Buffer.from(await res.arrayBuffer());
}

function find(dir, name) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) {
      const f = find(p, name);
      if (f) return f;
    } else if (e.name === name) {
      return p;
    }
  }
  return null;
}

async function main() {
  const target = TARGETS[`${process.platform}-${process.arch}`];
  if (!target) {
    throw new Error(`no release archive for ${process.platform} ${process.arch}; build from source: cargo install --git https://github.com/${REPO} foremain`);
  }
  const base = (process.env.FOREMAIN_BASE_URL || `https://github.com/${REPO}/releases/download/v${version}`).replace(/\/$/, '');
  const archive = `foremain-${target}.tar.gz`;
  const [sums, data] = await Promise.all([get(`${base}/SHA256SUMS`), get(`${base}/${archive}`)]);
  const row = sums
    .toString()
    .split('\n')
    .map((l) => l.trim().split(/\s+/))
    .find(([, f]) => f && f.replace(/^\*/, '') === archive);
  if (!row) throw new Error(`${archive} is not listed in SHA256SUMS`);
  const got = crypto.createHash('sha256').update(data).digest('hex');
  if (got !== row[0]) throw new Error(`${archive}: SHA-256 is ${got}, SHA256SUMS says ${row[0]}; not running it`);

  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'foremain-'));
  try {
    fs.writeFileSync(path.join(dir, archive), data);
    const untar = spawnSync('tar', ['-xzf', archive], { cwd: dir, stdio: 'inherit' });
    if (untar.status !== 0) throw new Error('tar could not unpack the archive');
    const bin = find(dir, 'foremain');
    if (!bin) throw new Error(`${archive} holds no foremain binary`);
    fs.chmodSync(bin, 0o755);
    const run = spawnSync(bin, process.argv.slice(2), { stdio: 'inherit' });
    if (run.error) throw run.error;
    return run.status === null ? 1 : run.status;
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

main().then(
  (code) => process.exit(code),
  (e) => {
    console.error(`foremain: ${e.message}`);
    process.exit(1);
  },
);
