import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import {setImmediate} from 'node:timers/promises';
import {runInNewContext} from 'node:vm';

const source = readFileSync(new URL('./capture.js', import.meta.url), 'utf8');
const url = 'https://example.test/article';
for (const {name, button, code, kind} of [
  {name: 'new web task only submits its URL', button: 'capture', code: 202, kind: 'web_link'},
  {name: 'duplicate web task only submits its URL', button: 'capture', code: 409, kind: 'web_link'},
  {name: 'older desktop cannot request browser content', button: 'capture', code: 428, kind: 'web_link'},
  {name: 'media only submits its URL', button: 'media', code: 202, kind: 'media'},
]) {
  test(name, async () => {
    const buttons = ['capture', 'media'].map(id => [id, {addEventListener: (_, fn) => {click[id] = fn;}}]);
    const click = {};
    const elements = {status: {}, ...Object.fromEntries(buttons)};
    const posts = [];
    let reads = 0;
    runInNewContext(source, {
      AbortSignal,
      navigator: {language: 'en'},
      document: {
        documentElement: {},
        getElementById: id => elements[id],
        querySelectorAll: () => buttons.map(([, element]) => element),
      },
      chrome: {
        tabs: {query: async () => [{id: 1, url}]},
        scripting: {executeScript: async () => {
          reads++;
          throw Error('the extension must not read the DOM');
        }},
      },
      fetch: async (endpoint, {method, body, credentials}) => {
        assert.equal(endpoint, 'http://127.0.0.1:48631/capture');
        assert.equal(credentials, 'omit');
        if (method === 'OPTIONS') return {status: 204, headers: new Map([['X-GetNotic-Capture', '1']])};
        posts.push(JSON.parse(body));
        return {status: posts.length === 1 ? code : 202};
      },
    });
    click[button]();
    await setImmediate();
    assert.equal(reads, 0);
    assert.deepEqual(posts, [{kind, url}]);
    assert.equal(elements.status.textContent, code === 202 ? 'Added to GetNotic.' : code === 409 ? 'This task already exists in GetNotic.' : 'GetNotic could not accept this task.');
  });
}
