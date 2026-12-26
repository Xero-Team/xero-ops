'use strict';
const byId = (id) => document.getElementById(id);
const node = (tag, cls, value) => {
  const el = document.createElement(tag);
  if (cls) el.className = cls;
  if (value !== undefined) el.textContent = value;
  return el;
};
const link = (label, url, cls) => {
  const a = node('a', cls, label);
  a.href = url;
  a.target = '_blank';
  a.rel = 'noopener noreferrer';
  return a;
};
let zh = true;
try {
  zh = localStorage.getItem('xero-language') !== 'en';
} catch {
  /* optional preference */
}
const t = (a, b) => (zh ? a : b);
let leaving = false;
let expiryTimer;
function leave(reason) {
  if (leaving) return;
  leaving = true;

  document.body.replaceChildren();
  const view = ['/plans', '/board'].includes(location.pathname)
    ? '&view=' + location.pathname.slice(1)
    : '';
  location.replace('/login?' + reason + view + location.hash);
}
async function session() {
  try {
    const response = await fetch('/api/session', {
      cache: 'no-store',
      signal: AbortSignal.timeout(11000),
    });
    if (response.status === 401) {
      leave('expired');
      return;
    }
    if (!response.ok || leaving) return;
    const info = await response.json();
    if (leaving) return;
    byId('user-name').textContent = info.username;
    clearTimeout(expiryTimer);
    expiryTimer = setTimeout(() => leave('expired'), (info.expires_in + 1) * 1000);
  } catch {
    /* The report request shows connection errors. */
  }
}
byId('logout').onclick = async () => {
  const button = byId('logout');
  if (button.disabled) return;
  button.disabled = true;
  try {
    const result = await fetch('/api/logout', {
      method: 'POST',
      cache: 'no-store',
      signal: AbortSignal.timeout(11000),
    });
    if (!result.ok) throw new Error();
    try {
      localStorage.setItem('xero-sign-out', String(Date.now()));
    } catch {
      /* optional */
    }
    leave('signed_out');
  } catch {
    if (leaving) return;
    byId('warning').hidden = false;
    byId('warning').textContent = t(
      '未能退出登录，请检查连接后重试。',
      'Could not sign out. Check your connection and try again.',
    );
    button.disabled = false;
  }
};
window.addEventListener('storage', (event) => {
  if (event.key === 'xero-sign-out') leave('signed_out');
});
window.addEventListener('pageshow', (event) => {
  if (event.persisted) location.reload();
});
window.addEventListener('pagehide', () => {
  document.body.hidden = true;
});
document.addEventListener('visibilitychange', () => {
  if (!document.hidden && !leaving) session();
});
byId('language').onclick = () => {
  zh = !zh;
  try {
    localStorage.setItem('xero-language', zh ? 'zh' : 'en');
  } catch {
    /* optional */
  }
  labels();
  render();
};

function labels() {
  document.documentElement.lang = t('zh-CN', 'en');
  byId('language').textContent = t('EN', '中文');
  byId('logout-label').textContent = t('退出登录', 'Sign out');
  byId('logout').title = byId('logout-label').textContent;
  byId('checks-link').textContent = t('发布验收', 'Releases');
  byId('board-link').textContent = t('关联看板', 'Board');
  byId('plans-link').textContent = t('项目规划', 'Planning');
}
labels();
session();
