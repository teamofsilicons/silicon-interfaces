import {build} from 'esbuild';
import {readFile, writeFile} from 'node:fs/promises';

await build({
  entryPoints:['ui-src/catalog-ui.tsx'], bundle:true, platform:'node', format:'cjs',
  target:'node20', jsx:'automatic', define:{'process.env.NODE_ENV':'"production"'},
  minify:true, outfile:'public/ui.cjs',
});

// The bundle contains dependency CSS template literals with whitespace-only
// lines. Remove that inert trailing whitespace for reproducible clean diffs.
const bundle = 'public/ui.cjs';
await writeFile(bundle, (await readFile(bundle, 'utf8')).replace(/^[\t ]+$/gm, ''));
