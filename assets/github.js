'use strict';
const el = (id) => document.getElementById(id);
const query = new URLSearchParams(location.search);
let zh = true,
  busy = false,
  ready = false;
try {
  zh = localStorage.getItem('xero-language') !== 'en';
} catch {
  /* optional */
}
const t = (cn, en) => (zh ? cn : en);
const messages = {
  membership: [
    '这个账号没有可核实的组织成员资格。请检查 GitHub 账号和邀请状态。',
    'No active membership was found. Check your GitHub account and invitations.',
  ],
  invalid: [
    '登录请求已失效，请从此页面重试。',
    'This sign-in request expired. Try again from this page.',
  ],
  cancelled: ['你已取消 GitHub 授权。', 'GitHub authorization was cancelled.'],
  unavailable: [
    '暂时无法验证 GitHub 身份，请稍后重试。',
    'GitHub verification is unavailable. Please try again shortly.',
  ],
  busy: ['请求过多，请稍后重试。', 'Too many requests. Try again shortly.'],
};
let error = Object.hasOwn(messages, query.get('error')) ? query.get('error') : '';
function render() {
  document.documentElement.lang = t('zh-CN', 'en');
  document.title = t('成员登录', 'Member sign-in') + ' · Xero Ops';
  el('language-label').textContent = t('English', '简体中文');
  el('workspace').textContent = t('项目规划与发布验收', 'Planning and release checks');
  el('description').textContent = t(
    '从下一项计划到发布前的检查，在同一处查看。',
    'Plan your next milestone and review the checks for each release.',
  );
  el('heading').textContent = t('成员登录', 'Member sign-in');
  el('hint').textContent = t(
    '使用 GitHub 账号进入 Xero Ops。',
    'Use your GitHub account to access Xero Ops.',
  );
  el('membership').textContent = ready
    ? t(
        '仅以上任一组织的正式成员可以登录。',
        'You must be an active member of one of these organizations.',
      )
    : '';
  el('duration').textContent = t('会话有效期 1 小时', 'One-hour session');
  el('submit').setAttribute('aria-busy', String(busy));
  el('submit').disabled = busy;
  el('submit-label').textContent = busy
    ? t('正在跳转', 'Redirecting')
    : t('使用 GitHub 登录', 'Continue with GitHub');
  el('error').hidden = !error;
  el('error').textContent = error ? t(...messages[error]) : '';
  const msg = query.has('expired')
    ? t('会话已过期，请重新登录。', 'Session expired. Sign in again.')
    : query.has('signed_out')
      ? t('已退出登录。', 'Signed out.')
      : '';
  el('notice').hidden = !msg || !!error;
  el('notice').textContent = msg;
}
el('language').onclick = () => {
  zh = !zh;
  try {
    localStorage.setItem('xero-language', zh ? 'zh' : 'en');
  } catch {
    /* optional */
  }
  render();
};
el('submit').onclick = async () => {
  if (busy) return;
  busy = true;
  error = '';
  render();
  try {
    const next = location.hash.slice(1);
    const res = await fetch('/auth/github/start', {
      method: 'POST',
      cache: 'no-store',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        view: query.get('view') || '',
        next: /^[a-zA-Z0-9._/-]{0,320}$/.test(next) ? next : '',
      }),
      signal: AbortSignal.timeout(12000),
    });
    if (res.status === 429) {
      error = 'busy';
      throw new Error();
    }
    if (!res.ok) throw new Error();
    const target = new URL((await res.json()).url);
    if (target.origin !== 'https://github.com' || target.pathname !== '/login/oauth/authorize')
      throw new Error();
    location.assign(target.href);
  } catch {
    busy = false;
    error = error || 'unavailable';
    render();
  }
};
async function init() {
  render();
  try {
    const res = await fetch('/api/auth/config', {
      cache: 'no-store',
      signal: AbortSignal.timeout(10000),
    });
    if (!res.ok) throw new Error();
    const info = await res.json();
    if (info.mode !== 'github') {
      location.reload();
      return;
    }
    for (const name of info.organizations) {
      const span = document.createElement('span');
      span.textContent = name;
      el('org-list').append(span);
    }
    ready = true;
  } catch {
    error = 'unavailable';
  }
  render();
}
window.addEventListener('pageshow', (e) => {
  if (e.persisted) location.reload();
});
init();
