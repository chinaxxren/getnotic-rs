const status = document.getElementById('status');
const chinese = navigator.language.toLowerCase().startsWith('zh');
const label = (en, zh) => chinese ? zh : en;
document.documentElement.lang = chinese ? 'zh-Hans' : 'en';
const controls = [...document.querySelectorAll('button')];
const MAX_CAPTURE_BYTES = 48 * 1024;
let activeTab = null;

controls.forEach(control => control.disabled = true);
chrome.tabs.query({active: true, currentWindow: true}).then(([tab]) => {
  activeTab = tab && /^https?:\/\//.test(tab.url || '') ? tab : null;
  controls.forEach(control => control.disabled = !activeTab);
  if (!activeTab) status.textContent = label('This tab is not a web page.', '当前标签页不是网页。');
}).catch(() => {
  status.textContent = label('Could not read the current tab.', '无法读取当前标签页。');
});

async function send(kind, tab) {
  const endpoint = 'http://127.0.0.1:48631/capture';
  const options = {credentials: 'omit', redirect: 'error', signal: AbortSignal.timeout(10000)};
  let response;
  let cookies = null;
  if (new URL(tab.url).protocol === 'https:') {
    try {
      const stores = await chrome.cookies.getAllCookieStores();
      const store = stores.find(candidate => candidate.tabIds.includes(tab.id));
      const items = store
        ? await chrome.cookies.getAll({url: tab.url, storeId: store.id})
        : [];
      cookies = items.map(cookie => ({
        domain: cookie.domain,
        path: cookie.path,
        name: cookie.name,
        value: cookie.value,
        secure: Boolean(cookie.secure),
        httpOnly: Boolean(cookie.httpOnly),
        hostOnly: cookie.hostOnly ?? !cookie.domain.startsWith('.'),
        ...(Number.isFinite(cookie.expirationDate) ? {expirationDate: cookie.expirationDate} : {}),
      }));
    } catch {
      throw Error(label('Could not read cookies for this site.', '无法读取此网站的 Cookie。'));
    }
  }
  const body = JSON.stringify({kind, url: tab.url, cookies});
  if (new TextEncoder().encode(body).byteLength > MAX_CAPTURE_BYTES) {
    throw Error(label('Too many site cookies to submit safely.', '本站 Cookie 数量过多，无法安全提交。'));
  }
  try {
    const probe = await fetch(endpoint, {...options, method: 'OPTIONS'});
    if (probe.status !== 204 || probe.headers.get('X-GetNotic-Capture') !== '1') throw Error();
    response = await fetch(endpoint, {
      ...options, method: 'POST', headers: {'Content-Type': 'application/json'}, body,
    });
  } catch {
    throw Error(label('Cannot reach GetNotic. Open the desktop app and try again.', '无法连接 GetNotic，请打开桌面应用后重试。'));
  }
  if (response.status === 409) throw Error(label('This task already exists in GetNotic.', 'GetNotic 中已有此任务。'));
  if (response.status !== 202) throw Error(label('GetNotic could not accept this task.', 'GetNotic 暂时无法接收此任务。'));
}

for (const [id, text, kind] of [['capture', '抓取网页', 'web_link'], ['media', '下载音视频', 'media']]) {
  const button = document.getElementById(id);
  if (chinese) button.textContent = text;
  button.addEventListener('click', () => {
    const tab = activeTab;
    if (!tab) return;
    controls.forEach(control => control.disabled = true);
    status.textContent = label('Working…', '正在处理…');
    void (async () => {
      try {
        await send(kind, tab);
        status.textContent = label('Added to GetNotic.', '已提交到 GetNotic。');
      } catch (error) {
        status.textContent = error.message;
      } finally {
        controls.forEach(control => control.disabled = !activeTab);
      }
    })();
  });
}
