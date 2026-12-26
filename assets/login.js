'use strict';
const el = id => document.getElementById(id);
const form = el('login');
const user = el('username');
const password = el('password');
let zh = true;
try { zh = localStorage.getItem('xero-language') !== 'en'; } catch { /* optional preference */ }
const t = (cn, en) => zh ? cn : en;
const query = new URLSearchParams(location.search);
const messages = {
  expired: ['登录已过期，请重新登录。','Your session expired. Sign in again.'],
  signedOut: ['已安全退出。','You have signed out.'],
  username: ['请输入用户名。','Enter your username.'],
  password: ['请输入密码。','Enter your password.'],
  credentials: ['用户名或密码不正确，请重试。','Incorrect username or password. Try again.'],
  origin: ['请使用已配置的看板地址登录。','Use a configured dashboard address to sign in.'],
  blocked: ['尝试次数过多，请稍后重试。','Too many attempts. Please try again shortly.'],
  offline: ['暂时无法连接到看板，请检查网络后重试。','Cannot reach the dashboard. Check your connection and try again.'],
  cookies: ['请允许此网站使用 Cookie 后重试。','Allow cookies for this site and try again.'],
  unavailable: ['登录服务暂时不可用，请稍后重试。','Sign-in is unavailable. Please try again later.'],
};
let busy = false;
let error = '';
let remaining = 0;
function render() {
  document.documentElement.lang = t('zh-CN','en');
  document.title = t('登录','Sign in') + ' · Xero Ops';
  el('language-label').textContent = t('English','简体中文');
  el('workspace').textContent = t('发布验收工作台','Release desk');
  el('description').textContent = t('核对每次提交的测试结果，追踪服务与恢复状态。','Review test runs, service health and recovery records in one place.');
  el('heading').textContent = t('登录','Sign in');
  el('hint').textContent = t('使用你的 Xero Ops 账号访问看板。','Use your Xero Ops account to access the dashboard.');
  el('user-label').textContent = t('用户名','Username');
  user.placeholder = t('输入用户名','Enter username');
  el('password-label').textContent = t('密码','Password');
  password.placeholder = t('输入密码','Enter password');
  el('caps').textContent = t('大写锁定已开启','Caps Lock is on');
  const visible = password.type === 'text';
  el('reveal').setAttribute('aria-pressed', String(visible));
  el('reveal').setAttribute('aria-label', visible ? t('隐藏密码','Hide password') : t('显示密码','Show password'));
  el('submit-label').textContent = busy ? t('正在登录','Signing in') : remaining
    ? t(remaining+' 秒后重试','Try again in '+remaining+'s') : t('登录','Sign in');
  user.readOnly = password.readOnly = busy;
  el('reveal').disabled = busy;
  el('submit').disabled = busy || remaining > 0;
  el('submit').setAttribute('aria-busy', String(busy));
  el('duration').textContent = t('登录状态最长保留 12 小时','Stay signed in for up to 12 hours');
  const notice = query.has('expired') ? 'expired' : query.has('signed_out') ? 'signedOut' : '';
  el('notice').hidden = !notice || !!error || busy;
  el('notice').textContent = notice ? t(...messages[notice]) : '';
  el('error').hidden = !error;
  el('error').textContent = error ? t(...messages[error]) : '';
  for (const field of [user, password]) {
    field.setAttribute('aria-invalid',String(error===field.id || error==='credentials'));
  }
}
el('language').onclick = () => {
  zh = !zh;
  try { localStorage.setItem('xero-language', zh ? 'zh' : 'en'); } catch { /* optional */ }
  render();
};
el('reveal').onclick = () => {
  password.type = password.type === 'password' ? 'text' : 'password';
  render();
  password.focus();
};
function caps(event) { el('caps').hidden = !event.getModifierState('CapsLock'); }
password.onkeyup = caps;
password.onkeydown = caps;
password.onblur = () => { el('caps').hidden = true; };
form.addEventListener('input', () => {
  if (!remaining && error) { error = ''; render(); }
});
function retry(seconds) {
  remaining = Math.min(60, Math.max(1, Number(seconds) || 30));
  const until = Date.now() + remaining * 1000;
  const timer = setInterval(() => {
    remaining = Math.ceil((until - Date.now()) / 1000);
    if (remaining <= 0) {
      clearInterval(timer);
      error = '';
      remaining = 0;
    }
    render();
  }, 1000);
}
form.addEventListener('submit', async event => {
  event.preventDefault();
  if (busy || remaining) return;
  if (!user.value.trim() || !password.value) {
    error = user.value.trim() ? 'password' : 'username';
    render();
    el(error).focus();
    return;
  }
  busy = true;
  error = '';
  password.type = 'password';
  render();
  try {
    const res = await fetch('/api/login', {
      method: 'POST', credentials: 'same-origin', cache: 'no-store',
      headers: {'Content-Type':'application/json'},
      body: JSON.stringify({ username:user.value.trim(), password:password.value }),
      signal: AbortSignal.timeout(15000)
    });
    if (res.status === 204) {
      password.value = '';
      const verify = await fetch('/api/session',{cache:'no-store',signal:AbortSignal.timeout(10000)});
      if (verify.ok) {
        const view = query.get('view');
        location.replace((view==='cli'?'/cli':view==='plans'?'/plans':view==='board'?'/board':'/')+location.hash);
        return;
      }
      error = verify.status===401 ? 'cookies' : 'unavailable';
    } else if (res.status === 429) {
      error = 'blocked';
      retry(res.headers.get('Retry-After'));
    } else if (res.status === 401) {
      password.value = '';
      error = 'credentials';
      password.focus();
    } else {
      error = res.status===403 ? 'origin' : 'unavailable';
    }
  } catch { error = 'offline'; }
  busy = false;
  render();
});
window.addEventListener('pageshow', event => {
  if (event.persisted) location.reload();
});
render();
