import {build} from 'esbuild';
await build({
  entryPoints:['desktop/main.ts'],
  outfile:'dist/main.mjs',
  bundle:true,platform:'node',format:'esm',target:'node22',
  external:['electron'],logLevel:'info',
});
