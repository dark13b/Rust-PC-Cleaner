import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const localesDir = path.resolve(__dirname, '..', 'src', 'locales');

function extractKeys(filePath) {
  const source = fs.readFileSync(filePath, 'utf8');
  const keys = new Set();
  const duplicates = [];
  const keyPattern = /^\s*['"]([^'"]+)['"]\s*:/gm;
  let match;
  while ((match = keyPattern.exec(source)) !== null) {
    const key = match[1];
    if (keys.has(key)) {
      duplicates.push(key);
    }
    keys.add(key);
  }
  return { keys, duplicates };
}

const enPath = path.join(localesDir, 'en.ts');
if (!fs.existsSync(enPath)) {
  console.error(`Reference locale not found: ${enPath}`);
  process.exit(1);
}

const { keys: enKeys, duplicates: enDuplicates } = extractKeys(enPath);
if (enKeys.size === 0) {
  console.error('Reference locale en.ts contains 0 parsed keys.');
  process.exit(1);
}

let hasFailure = false;
if (enDuplicates.length > 0) {
  console.error(`en.ts has ${enDuplicates.length} duplicate key(s): ${enDuplicates.slice(0, 10).join(', ')}`);
  hasFailure = true;
}

const localeFiles = fs
  .readdirSync(localesDir)
  .filter((name) => name.endsWith('.ts') && !name.endsWith('.test.ts') && name !== 'en.ts')
  .sort();

if (localeFiles.length === 0) {
  console.error(`No non-English locale files found in ${localesDir}`);
  process.exit(1);
}

for (const file of localeFiles) {
  const filePath = path.join(localesDir, file);
  const { keys, duplicates } = extractKeys(filePath);
  const missing = [...enKeys].filter((k) => !keys.has(k));
  const extra = [...keys].filter((k) => !enKeys.has(k));

  if (missing.length > 0 || extra.length > 0 || duplicates.length > 0) {
    hasFailure = true;
    console.error(
      `[FAIL] ${file}: ${keys.size}/${enKeys.size} keys (${missing.length} missing, ${extra.length} extra, ${duplicates.length} duplicate)`
    );
    if (missing.length > 0) {
      console.error(`  missing: ${missing.slice(0, 10).join(', ')}${missing.length > 10 ? ` (+${missing.length - 10} more)` : ''}`);
    }
    if (extra.length > 0) {
      console.error(`  extra: ${extra.slice(0, 10).join(', ')}${extra.length > 10 ? ` (+${extra.length - 10} more)` : ''}`);
    }
    if (duplicates.length > 0) {
      console.error(`  duplicates: ${duplicates.slice(0, 10).join(', ')}`);
    }
  } else {
    console.log(`[OK]   ${file}: ${keys.size}/${enKeys.size} keys`);
  }
}

if (hasFailure) {
  console.error('Locale key-parity check failed.');
  process.exit(1);
}

console.log(`Locale key-parity check passed (${localeFiles.length + 1} locales, ${enKeys.size} keys each).`);
