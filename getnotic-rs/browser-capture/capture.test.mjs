import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import {setImmediate} from 'node:timers/promises';
import {runInNewContext} from 'node:vm';

const source = readFileSync(new URL('./capture.js', import.meta.url), 'utf8');
const url = 'https://example.test/article';
const browserCookies = [{domain: '.example.test', path: '/', name: 'session', value: 'fixture-secret', secure: true, httpOnly: true, hostOnly: false}];
for (const {name, button, code, kind, cookies, cookieReadFails} of [
  {name: 'web capture submits the active site URL and cookies without a site prompt', button: 'capture', code: 202, kind: 'web_link', cookies: browserCookies},
  {name: 'duplicate web task reports conflict after cookie delivery', button: 'capture', code: 409, kind: 'web_link', cookies: browserCookies},
  {name: 'media capture also submits active site cookies', button: 'media', code: 202, kind: 'media', cookies: browserCookies},
  {name: 'cookie API errors are reported without submitting a misleading task', button: 'capture', code: 202, kind: 'web_link', cookies: null, cookieReadFails: true},
]) {
  test(name, async () => {
    const buttons = ['capture', 'media'].map(id => [id, {addEventListener: (_, fn) => {click[id] = fn;}}]);
    const click = {};
    const elements = {status: {}, ...Object.fromEntries(buttons)};
    const posts = [];
    const cookieReads = [];
    runInNewContext(source, {
      AbortSignal,
      TextEncoder,
      URL,
      navigator: {language: 'en'},
      document: {
        documentElement: {},
        getElementById: id => elements[id],
        querySelectorAll: () => buttons.map(([, element]) => element),
      },
      chrome: {
        tabs: {query: async () => [{id: 1, url}]},
        cookies: {
          getAllCookieStores: async () => [{id: 'store-1', tabIds: [1]}],
          getAll: async value => {
            cookieReads.push(value);
            if (cookieReadFails) throw Error('permission denied');
            return cookies;
          },
        },
      },
      fetch: async (endpoint, {method, body, credentials}) => {
        assert.equal(endpoint, 'http://127.0.0.1:48631/capture');
        assert.equal(credentials, 'omit');
        if (method === 'OPTIONS') return {status: 204, headers: new Map([['X-GetNotic-Capture', '1']])};
        posts.push(JSON.parse(body));
        return {status: posts.length === 1 ? code : 202};
      },
    });
    await setImmediate();
    click[button]();
    for (let i = 0; i < 10 && !elements.status.textContent?.includes('GetNotic'); i++) await setImmediate();
    assert.deepEqual(JSON.parse(JSON.stringify(cookieReads)), [{url, storeId: 'store-1'}]);
    assert.deepEqual(posts, cookieReadFails ? [] : [{kind, url, cookies}]);
    assert.equal(JSON.stringify(posts).includes('<main>'), false);
    assert.equal(elements.status.textContent, cookieReadFails
      ? 'Could not read cookies for this site.'
      : code === 202 ? 'Added to GetNotic.' : code === 409 ? 'This task already exists in GetNotic.' : 'GetNotic could not accept this task.');
  });
}
