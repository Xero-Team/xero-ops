'use strict';
const el = (id) => document.getElementById(id);
let zh = true,
  user = '',
  busy = false,
  done = false,
  failed = false;
try {
  zh = localStorage.getItem('xero-language') !== 'en';
} catch {
  /* optional */
}
const t = (cn, en) => (zh ? cn : en);
function render() {
  document.documentElement.lang = t('zh-CN', 'en');
  el('language-label').textContent = t('English', '简体中文');
  el('workspace').textContent = t('项目规划与发布验收', 'Planning and release checks');
  el('description').textContent = t(
    '终端和网页共用同一份计划。',
    'Manage the same plans from the terminal and the web.',
  );
  el('heading').textContent = done
    ? t('终端已连接', 'Terminal connected')
    : t('连接命令行', 'Connect the CLI');
  el('hint').textContent = user ? t('当前账号 ', 'Signed in as ') + user : '';
  el('code-label').textContent = t('终端配对码', 'Pairing code');
  el('pair-warn').textContent = t(
    '只输入你刚在自己终端生成的配对码。授权后，该终端可访问你的个人看板及所属组织看板。',
    'Only enter the code you generated in your own terminal. It will have access to your personal and organization boards.',
  );
  el('submit').textContent = t('授权这台终端', 'Authorize this terminal');
  el('submit').setAttribute('aria-busy', String(busy));
  el('submit').disabled = busy || !user;
  el('error').hidden = !failed;
  el('error').textContent = failed
    ? t(
        '配对未完成，请检查连接和 5 分钟内生成的配对码。',
        'Could not pair. Check the connection and the five-minute code.',
      )
    : '';
  el('pair').hidden = done;
  el('notice').hidden = !done;
  el('notice').textContent = t(
    '返回终端运行 xero-ops spaces 查看可用看板。',
    'Run xero-ops spaces in your terminal to see available boards.',
  );
  el('back').textContent = t('返回项目规划', 'Go to planning');
}
el('language').onclick = () => {
  zh = !zh;
  try {
    localStorage.setItem('xero-language', zh ? 'zh' : 'en');
  } catch {}
  render();
};
function expired() {
  location.replace('/login?view=cli&expired');
}
el('pair').onsubmit = async (event) => {
  event.preventDefault();
  if (busy || !user || done) return;
  busy = true;
  failed = false;
  render();
  try {
    const res = await fetch('/api/cli/approve', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ code: el('code').value.trim() }),
      signal: AbortSignal.timeout(10000),
    });
    if (res.status === 401) {
      expired();
      return;
    }
    if (!res.ok) throw new Error();
    el('code').value = '';
    done = true;
  } catch {
    failed = true;
  }
  busy = false;
  render();
};
render();
fetch('/api/session', { cache: 'no-store' })
  .then(async (res) => {
    if (res.status === 401) {
      expired();
      return;
    }
    if (!res.ok) throw new Error();
    user = (await res.json()).username;
    render();
  })
  .catch(() => {
    failed = true;
    render();
  });
window.addEventListener('storage', (e) => {
  if (e.key === 'xero-sign-out') expired();
});
