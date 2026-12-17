// Use the browser preview fixture verbatim, before its clock starts advancing.
import {readFileSync} from 'node:fs';
import {stripTypeScriptTypes} from 'node:module';
import {runInNewContext} from 'node:vm';
const source = readFileSync(new URL('../../../src/lib/api/downloads.ts', import.meta.url), 'utf8');
const start = source.indexOf('const samples:');
const end = source.indexOf('function advanceSamples()');
if (start < 0 || end <= start) throw Error('The browser sample source changed');
const script = 'const mb = 1000000;\n' + source.slice(start, end) + '\nsamples;';
console.log(JSON.stringify(runInNewContext(stripTypeScriptTypes(script), {}, {timeout: 1000})));
