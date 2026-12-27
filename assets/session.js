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
let memberSession, currentSpace;
const planningPage = ['/plans', '/board'].includes(location.pathname);
function spacePath(path, space = currentSpace) {
  if (!space || space.kind === 'local') return path;
  const [base, hash] = path.split('#');
  const key = encodeURIComponent(space.key).replace('%3A', ':');
  return base + '?space=' + key + (hash ? '#' + hash : '');
}
function personalBoard() {
  return currentSpace?.kind === 'personal';
}
function spaceName(s = currentSpace) {
  if (!s || s.kind === 'local') return '';
  return s.kind === 'personal' ? t('个人看板', 'Personal') : s.name;
}
function scopeIcon(personal) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('aria-hidden', 'true');
  const path = document.createElementNS(svg.namespaceURI, 'path');
  path.setAttribute(
    'd',
    personal
      ? 'M7.5 10V7a4.5 4.5 0 0 1 9 0v3M5 10h14v11H5zM12 14v3'
      : 'M3 21h18M5 21V4h10v17M15 10h5v11M8 8h1m3 0h.1M8 12h1m3 0h.1M9 21v-5h3v5',
  );
  svg.append(path);
  return svg;
}
function showSpaces() {
  if (!memberSession || !memberSession.github_id) return;
  byId('plans-link').href = spacePath('/plans');
  byId('board-link').href = spacePath('/board');
  byId('checks-link').href = spacePath('/');
  const strip = byId('space-strip');
  if (!strip) return;
  const links = node('div', 'space-tabs');
  links.setAttribute('role', 'navigation');
  links.setAttribute('aria-label', t('切换看板', 'Choose a board'));
  const choices = memberSession.spaces.slice().sort((a, b) =>
    Number(b.kind === 'personal') - Number(a.kind === 'personal'),
  );
  for (const option of choices) {
    const tab = node('a', 'space-tab');
    tab.href = spacePath(location.pathname, option);
    tab.append(scopeIcon(option.kind === 'personal'), node('span', '', spaceName(option)));
    if (option === currentSpace) tab.setAttribute('aria-current', 'page');
    links.append(tab);
  }
  const help = currentSpace
    ? personalBoard()
      ? t('仅你可见', 'Only you') + ' · @' + memberSession.username
      : currentSpace.name + t(' 组织成员可查看和编辑', ' members can view and edit')
    : t('当前账号无法访问这个看板，请选择其他看板。', 'This board is unavailable. Choose another.');
  const caption = node('div', 'scope-help', help);
  strip.replaceChildren(links, caption);
  strip.hidden = false;
  if (!currentSpace) {
    for (const child of strip.parentElement.children) {
      if (child !== strip) child.hidden = true;
    }
    return;
  }
  const inside = byId('space-caption');
  if (inside) {
    inside.replaceChildren(scopeIcon(personalBoard()), node('span', '', help));
    inside.hidden = false;
  }
}
function sessionChanged() {
  leaving = true;
  document.body.replaceChildren();
  location.reload();
}
async function spaceFetch(path, init) {
  await spaceReady;
  if (!memberSession && !leaving) await session();
  if (!currentSpace || leaving) throw new Error('board unavailable');
  const headers = new Headers(init?.headers);
  headers.set('X-Xero-Space', currentSpace.binding);
  const res = await fetch(spacePath(path), { ...init, headers });
  const binding = res.headers.get('X-Xero-Space');
  if (res.status === 403) await session();
  if ((binding && currentSpace.binding !== binding) || (!binding && res.status === 409)) {
    sessionChanged();
    throw new Error('board changed');
  }
  if (res.ok && !binding) throw new Error('missing board identifier');
  return res;
}

function leave(reason) {
  if (leaving) return;
  leaving = true;

  document.body.replaceChildren();
  const view = planningPage ? '&view=' + location.pathname.slice(1) : '';
  const selector = view && currentSpace && currentSpace.kind !== 'local'
    ? '&space=' + encodeURIComponent(currentSpace.key)
    : '';
  location.replace('/login?' + reason + view + selector + location.hash);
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
    if (!Array.isArray(info.spaces) || !info.spaces.length) throw new Error('no boards');
    if (memberSession && (memberSession.github_id !== info.github_id ||
        memberSession.username !== info.username ||
        JSON.stringify(memberSession.spaces) !== JSON.stringify(info.spaces))) {
      sessionChanged();
      return;
    }
    if (!memberSession) {
      const keys = new URLSearchParams(location.search).getAll('space');
      memberSession = info;
      currentSpace = keys.length === 0 || !info.github_id
        ? info.spaces[0]
        : keys.length === 1 && info.spaces.find((s) => s.key.toLowerCase() === keys[0].toLowerCase());
      if (planningPage && currentSpace && info.github_id) {
        history.replaceState(null, '', spacePath(location.pathname + location.hash));
      }
      showSpaces();
    }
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
  showSpaces();
}
labels();
const spaceReady = session();
