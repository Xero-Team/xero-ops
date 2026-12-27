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
    'GitHub 未能确认该账号的成员资格。请重新选择账号。如果你已加入组织，请让管理员核对应用的成员读取权限。',
    'GitHub could not confirm membership. Choose your account again. If you have joined, ask an admin to check the app’s member access.',
  ],
  personal: [
    '请选择已加入组织的 GitHub 个人账号。机器人和组织账号无法登录。',
    'Choose your personal GitHub account. Bot and organization accounts cannot sign in.',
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
    '请选择你的 GitHub 个人账号。授权页里的应用名称代表登录服务。',
    'Choose your personal GitHub account. The app name identifies the sign-in service.',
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
    : ['membership', 'personal'].includes(error)
      ? t('重新选择 GitHub 账号', 'Choose a GitHub account')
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
        space: query.get('space') || '',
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
