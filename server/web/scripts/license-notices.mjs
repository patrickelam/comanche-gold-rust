// npm third-party license audit and notices generator.
//
// Modes:
//   node scripts/license-notices.mjs            audit + write notices file
//   node scripts/license-notices.mjs --check    audit only, no file written
//   node scripts/license-notices.mjs --output <path>   override output path
//
// The audit covers production dependencies — the packages whose code is
// bundled into the distributed web build. Build tooling (vite, typescript,
// tailwind) is dev-only and never ships, matching the cargo-about policy of
// ignoring dev-dependencies. Any license outside the accepted list fails
// with a nonzero exit so CI catches copyleft or unclear licensing before it
// reaches the Docker image.
//
// The implementation deliberately uses only Node's standard library. npm's
// lockfile marks packages needed only by devDependencies with `dev: true`;
// entries without that marker are production or production-transitive
// packages. Scanning the lockfile therefore gives the same production
// closure without pulling a package-management dependency tree into the
// audit tool itself.

import fs from 'node:fs';
import path from 'node:path';
import process from 'node:process';

// Permissive licenses accepted without review. Copyleft (GPL/LGPL/AGPL/EPL)
// is deliberately absent so a transitive copyleft dependency fails CI.
// MPL-2.0 is file-level weak copyleft satisfied by notices and public
// source. CC-BY-style licenses are absent so content licenses get human
// review — mirror of the cargo-about accept policy in server/about.toml.
const ACCEPTED = new Set([
  '0BSD',
  'Apache-2.0',
  'BSD-2-Clause',
  'BSD-3-Clause',
  'BSL-1.0',
  'CC0-1.0',
  'ISC',
  'MIT',
  'MPL-2.0',
  'Unicode-3.0',
  'Unicode-DFS-2016',
  'WTFPL',
  'Zlib',
]);

const UNKNOWN = 'UNKNOWN';
const WEB_ROOT = path.resolve(import.meta.dirname, '..');

function splitExpression(raw) {
  // SPDX-ish strings encountered in package metadata include forms like
  // "MIT", "(MIT OR Apache-2.0)", and "MIT AND Zlib". Strip decoration and
  // flatten the simple operator forms needed for the accept decision.
  const cleaned = String(raw)
    .replace(/[()]/g, ' ')
    .replace(/\*/g, '')
    .trim();
  if (/\bor\b/i.test(cleaned) && !/\band\b/i.test(cleaned)) {
    return { op: 'or', parts: cleaned.split(/\s+or\s+/i).map((p) => p.trim()) };
  }
  if (/\band\b/i.test(cleaned)) {
    return { op: 'and', parts: cleaned.split(/\s+and\s+/i).map((p) => p.trim()) };
  }
  return { op: 'single', parts: [cleaned] };
}

function licenseAccepted(raw) {
  if (!raw || String(raw).trim() === '' || raw === UNKNOWN) return false;
  const expr = splitExpression(raw);
  if (expr.op === 'single') return ACCEPTED.has(expr.parts[0]);
  if (expr.op === 'or') return expr.parts.some((p) => ACCEPTED.has(p));
  return expr.parts.every((p) => ACCEPTED.has(p));
}

function parseArgs(argv) {
  const args = { check: false, output: 'npm-third-party-notices.txt' };
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--check') args.check = true;
    else if (argv[i] === '--output') {
      args.output = argv[i + 1];
      i++;
    }
  }
  return args;
}

function readJson(file) {
  return JSON.parse(fs.readFileSync(file, 'utf8'));
}

function packageNameFromLockKey(key) {
  const marker = 'node_modules/';
  return key.slice(key.lastIndexOf(marker) + marker.length);
}

function normalizeLicenseValue(value) {
  if (typeof value === 'string') return value;
  if (value && typeof value === 'object' && typeof value.type === 'string') return value.type;
  return UNKNOWN;
}

function licenseValues(lockMeta, packageJson) {
  const raw = lockMeta.license ?? packageJson.license ?? packageJson.licenses;
  if (Array.isArray(raw)) return raw.map(normalizeLicenseValue);
  return [normalizeLicenseValue(raw)];
}

function normalizeRepository(repository) {
  let url = typeof repository === 'string' ? repository : repository?.url;
  if (!url) return '';
  if (/^[^/\s]+\/[^/\s]+$/.test(url)) return `https://github.com/${url}`;
  url = url.replace(/^github:/, 'https://github.com/');
  url = url.replace(/^git\+/, '');
  url = url.replace(/^git:\/\//, 'https://');
  url = url.replace(/^git@github\.com:/, 'https://github.com/');
  url = url.replace(/^ssh:\/\/git@github\.com\//, 'https://github.com/');
  return url.replace(/\.git$/, '');
}

function normalizeAuthor(author) {
  if (!author) return '';
  if (typeof author === 'object') return author.name || '';
  return String(author)
    .replace(/<[^>]*>/g, '')
    .replace(/\([^)]*\)/g, '')
    .trim();
}

function licenseFileRank(name) {
  const lower = name.toLowerCase();
  if (lower === 'license' || lower === 'license.txt' || lower === 'license.md') return 0;
  if (lower === 'copying' || lower === 'copying.txt' || lower === 'copying.md') return 1;
  if (lower === 'notice' || lower === 'notice.txt' || lower === 'notice.md') return 2;
  return 3;
}

function findLicenseFile(packageDir) {
  const candidates = fs
    .readdirSync(packageDir, { withFileTypes: true })
    .filter((entry) => entry.isFile())
    .map((entry) => entry.name)
    .filter((name) => /^(licen[cs]e|copying|notice)([-_.].*)?$/i.test(name))
    .sort((a, b) => licenseFileRank(a) - licenseFileRank(b) || a.localeCompare(b));
  return candidates.length > 0 ? path.join(packageDir, candidates[0]) : '';
}

async function collectPackages() {
  const lock = readJson(path.join(WEB_ROOT, 'package-lock.json'));
  const result = {};
  for (const [key, meta] of Object.entries(lock.packages || {})) {
    if (!key.startsWith('node_modules/') || meta.dev === true) continue;

    const name = packageNameFromLockKey(key);
    const packageDir = path.join(WEB_ROOT, key);
    const packageJsonPath = path.join(packageDir, 'package.json');
    if (!fs.existsSync(packageJsonPath)) {
      throw new Error(`locked production package is not installed: ${name}@${meta.version || UNKNOWN}`);
    }
    const packageJson = readJson(packageJsonPath);
    const identity = `${name}@${meta.version || packageJson.version || UNKNOWN}`;
    if (result[identity]) continue;

    result[identity] = {
      licenses: licenseValues(meta, packageJson),
      repository: normalizeRepository(packageJson.repository),
      author: normalizeAuthor(packageJson.author),
      licenseFile: findLicenseFile(packageDir),
    };
  }
  return result;
}

function formatNotices(packages) {
  const lines = [];
  lines.push('Third-Party Notices — npm packages');
  lines.push('');
  lines.push(
    'The distributed web mission editor bundles compiled copies of the',
    'open-source npm packages below. Their licenses are reproduced here as',
    'required by those licenses; inclusion does not imply endorsement by',
    'their authors. The project\u2019s own license is in the LICENSE file',
    'accompanying this distribution.',
  );
  lines.push('');
  const names = Object.keys(packages).sort();
  for (const key of names) {
    const pkg = packages[key];
    lines.push('='.repeat(72));
    lines.push(`${key} — ${pkg.licenses.join(', ')}`);
    if (pkg.repository) lines.push(pkg.repository);
    if (pkg.author) lines.push(`Author: ${pkg.author}`);
    lines.push('-'.repeat(72));
    let text = '';
    if (pkg.licenseFile) {
      try {
        text = fs.readFileSync(pkg.licenseFile, 'utf8').trim();
      } catch {
        text = '';
      }
    }
    lines.push(text || '(license text not found in package)');
    lines.push('');
  }
  return lines.join('\n') + '\n';
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  const packages = await collectPackages();
  const names = Object.keys(packages).sort();

  const failures = [];
  for (const key of names) {
    const licenses = packages[key].licenses;
    // Legacy array-valued license metadata is ambiguous in npm packages;
    // the conservative rule requires every entry to be accepted. Genuine
    // dual-licensed packages normally surface as one "(X OR Y)" string,
    // which the expression splitter handles permissively.
    if (!licenses.every((license) => licenseAccepted(license))) {
      failures.push(`${key}: ${licenses.join(', ')}`);
    }
  }

  if (failures.length > 0) {
    console.error('npm license audit FAILED — unacceptable licenses:');
    for (const failure of failures) console.error(`  ${failure}`);
    process.exit(1);
  }

  console.log(`npm license audit passed: ${names.length} production packages, all licenses accepted`);
  if (!args.check) {
    fs.writeFileSync(args.output, formatNotices(packages));
    console.log(`notices written to ${args.output}`);
  }
}

main().catch((error) => {
  console.error(`license audit error: ${error.message}`);
  process.exit(2);
});
