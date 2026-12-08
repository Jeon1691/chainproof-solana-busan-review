import {readFileSync, writeFileSync} from 'node:fs';

const manifest = new URL('../../rust/Cargo.toml', import.meta.url);
const contents = readFileSync(manifest, 'utf8');
writeFileSync(manifest, contents.trimEnd() + '\n');
