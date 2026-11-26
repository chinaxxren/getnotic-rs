const status = document.getElementById('status');
const chinese = navigator.language.toLowerCase().startsWith('zh');
const label = (en, zh) => chinese ? zh : en;
document.documentElement.lang = chinese ? 'zh-Hans' : 'en';

async function send(kind, url) {
  const endpoint = 'http://127.0.0.1:48631/capture';
  const options = {credentials: 'omit', redirect: 'error', signal: AbortSignal.timeout(10000)};
  let response;
  try {
    const probe = await fetch(endpoint, {...options, method: 'OPTIONS'});
    if (probe.status !== 204 || probe.headers.get('X-GetNotic-Capture') !== '1') throw Error();
    response = await fetch(endpoint, {
      ...options, method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify({kind, url}),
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
  button.addEventListener('click', async () => {
    const controls = [...document.querySelectorAll('button')];
    controls.forEach(control => control.disabled = true);
    status.textContent = label('Working…', '正在处理…');
    try {
      const [tab] = await chrome.tabs.query({active: true, currentWindow: true});
      if (!/^https?:\/\//.test(tab?.url || '')) throw Error(label('This tab is not a web page.', '当前标签页不是网页。'));
      await send(kind, tab.url);
      status.textContent = label('Added to GetNotic.', '已提交到 GetNotic。');
    } catch (error) {
      status.textContent = error.message;
    } finally {
      controls.forEach(control => control.disabled = false);
    }
  });
}
