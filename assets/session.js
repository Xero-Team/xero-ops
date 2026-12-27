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
// Reuse locale formatters across the many dates in a chart or ticket lane.
const formatters = new Map();
function formatDate(kind, date, options) {
  const locale = t('zh-CN', 'en');
  const key = kind + locale;
  if (!formatters.has(key)) formatters.set(key, new Intl.DateTimeFormat(locale, options));
  return formatters.get(key).format(date);
}
let leaving = false;
let expiryTimer;
let memberSession, currentSpace, spaceNav, initialData;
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
  let links = strip.querySelector('.space-tabs');
  if (!links) {
    links = node('div', 'space-tabs');
    links.setAttribute('role', 'navigation');
    const choices = memberSession.spaces
      .slice()
      .sort((a, b) => Number(b.kind === 'personal') - Number(a.kind === 'personal'));
    for (const option of choices) {
      const tab = node('a', 'space-tab');
      tab.href = spacePath(location.pathname, option);
      tab.dataset.space = option.key;
      tab.append(scopeIcon(option.kind === 'personal'), node('span'));
      tab.onpointerenter = (e) => {
        if (e.pointerType !== 'touch') spaceNav?.prepare(option);
      };
      tab.onfocus = () => spaceNav?.prepare(option);
      tab.onclick = (e) => {
        if (!spaceNav || !currentSpace || !plainClick(e)) return;
        e.preventDefault();
        spaceNav.select(option);
      };
      links.append(tab);
    }
    const caption = node('div', 'scope-help');
    caption.setAttribute('role', 'status');
    strip.replaceChildren(links, caption);
  }
  links.setAttribute('aria-label', t('切换看板', 'Choose a board'));
  for (const tab of links.children) {
    const option = memberSession.spaces.find((s) => s.key === tab.dataset.space);
    tab.lastChild.textContent = spaceName(option);
    if (option === currentSpace) tab.setAttribute('aria-current', 'page');
    else tab.removeAttribute('aria-current');
  }
  const help = currentSpace
    ? personalBoard()
      ? t('仅你可见', 'Only you') + ' · @' + memberSession.username
      : currentSpace.name + t(' 组织成员可查看和编辑', ' members can view and edit')
    : t('当前账号无法访问这个看板，请选择其他看板。', 'This board is unavailable. Choose another.');
  strip.querySelector('.scope-help').textContent = help;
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
function plainClick(e) {
  return e.button === 0 && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey;
}
function sessionChanged() {
  leaving = true;
  spaceNav?.cancel();
  document.body.replaceChildren();
  location.reload();
}
async function spaceFetch(path, init, space = currentSpace) {
  if (!space || leaving) throw new Error('board unavailable');
  const headers = new Headers(init?.headers);
  headers.set('X-Xero-Space', space.binding);
  const res = await fetch(spacePath(path, space), { ...init, headers });
  if (init?.signal?.aborted || leaving) throw new Error('cancelled');
  const binding = res.headers.get('X-Xero-Space');
  if (res.status === 401) {
    leave('expired');
    return res;
  }
  if (res.status === 403) await session();
  if (leaving) throw new Error('session ended');
  if ((binding && space.binding !== binding) || (!binding && res.status === 409)) {
    sessionChanged();
    throw new Error('board changed');
  }
  if (res.ok && !binding) throw new Error('missing board identifier');
  return res;
}

function leave(reason) {
  if (leaving) return;
  leaving = true;
  spaceNav?.cancel();
  document.body.replaceChildren();
  const view = planningPage ? '&view=' + location.pathname.slice(1) : '';
  const selector =
    view && currentSpace && currentSpace.kind !== 'local'
      ? '&space=' + encodeURIComponent(currentSpace.key)
      : '';
  location.replace('/login?' + reason + view + selector + location.hash);
}
function fromLocation(info) {
  const keys = new URLSearchParams(location.search).getAll('space');
  if (!keys.length || !info.github_id) return info.spaces[0];
  if (keys.length === 1)
    return info.spaces.find((s) => s.key.toLowerCase() === keys[0].toLowerCase());
}
function applySession(info, binding) {
  if (leaving) return;
  if (!Array.isArray(info.spaces) || !info.spaces.length) throw new Error('no boards');
  if (
    memberSession &&
    (memberSession.github_id !== info.github_id ||
      memberSession.username !== info.username ||
      JSON.stringify(memberSession.spaces) !== JSON.stringify(info.spaces))
  ) {
    sessionChanged();
    return;
  }
  if (!memberSession) {
    memberSession = info;
    currentSpace =
      binding === undefined ? fromLocation(info) : info.spaces.find((s) => s.binding === binding);
    if (planningPage && currentSpace && info.github_id) {
      history.replaceState(null, '', spacePath(location.pathname + location.hash));
    }
    showSpaces();
  }
  byId('user-name').textContent = info.username;
  clearTimeout(expiryTimer);
  expiryTimer = setTimeout(() => leave('expired'), (info.expires_in + 1) * 1000);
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
    applySession(await response.json());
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
  spaceNav?.cancel();
  document.body.hidden = true;
});
document.addEventListener('visibilitychange', () => {
  if (document.hidden) spaceNav?.discard();
  else if (!leaving) session();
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
const initial = byId('initial-space');
if (initial) {
  try {
    const page = JSON.parse(initial.content.textContent);
    applySession(page.session, page.binding);
    if (currentSpace && page.binding === currentSpace.binding) initialData = page.data;
  } catch {
    // An unavailable snapshot can still be loaded through the API.
  } finally {
    initial.content.replaceChildren();
    initial.remove();
  }
}
const spaceReady = memberSession ? Promise.resolve() : session();

// Only the current board lives in the view. One speculative read can be
// reused briefly, in this document only, if the user follows a board link.
function mountSpace(path, blocked, accept, warn) {
  const view = byId('space-view'),
    loader = byId('space-loader'),
    refresh = byId('refresh');
  let active, prepared;
  function read(space) {
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), 15000);
    const result = spaceFetch(path, { cache: 'no-store', signal: controller.signal }, space)
      .then((res) => (res.ok ? res.json() : null))
      .catch(() => null)
      .finally(() => clearTimeout(timeout));
    return { space, controller, result };
  }
  function discard() {
    if (!prepared) return;
    clearTimeout(prepared.timer);
    prepared.controller.abort();
    prepared = undefined;
  }
  function prepare(space) {
    if (
      leaving ||
      document.hidden ||
      blocked() ||
      !currentSpace ||
      active ||
      space === currentSpace ||
      prepared?.space === space ||
      navigator.connection?.saveData
    )
      return;
    discard();
    const job = read(space);
    prepared = job;
    job.timer = setTimeout(discard, 2000);
    job.result.then((value) => {
      if (!value && prepared === job) discard();
    });
  }
  function busy(target) {
    const changing = !!target && target !== currentSpace;
    view.inert = changing;
    view.setAttribute('aria-busy', String(!!target));
    refresh.disabled = target === currentSpace && !!target;
    for (const tab of document.querySelectorAll('.space-tab')) {
      if (changing && tab.dataset.space === target.key) tab.setAttribute('aria-busy', 'true');
      else tab.removeAttribute('aria-busy');
    }
  }
  function cancel() {
    discard();
    active?.controller.abort();
    active = undefined;
    busy();
  }
  function display(value, changed) {
    const initial = view.hidden;
    view.hidden = false;
    loader.hidden = true;
    warn('');
    accept(value, initial || changed, changed);
  }
  // A browser history traversal changes the URL *before* its read succeeds.
  // Restore the displayed board's URL if that read fails or is cancelled.
  function restoreLocation() {
    if (fromLocation(memberSession) !== currentSpace)
      history.replaceState(null, '', spacePath(location.pathname));
  }
  async function update(space) {
    const changed = space !== currentSpace;
    let job;
    if (prepared?.space === space) {
      job = prepared;
      clearTimeout(job.timer);
      prepared = undefined;
    }
    discard();
    active?.controller.abort();
    active = job || read(space);
    const request = active;
    busy(space);
    const value = await request.result;
    // Superseded reads may finish after another click or a write.
    if (active !== request || leaving) return;
    active = undefined;
    busy();
    if (blocked()) return restoreLocation();
    if (!value || !Array.isArray(value.projects)) {
      restoreLocation();
      if (view.hidden) {
        loader.textContent = t('看板加载失败。', 'Unable to load the board.') + ' ';
        const retry = node('button', 'btn', t('重试', 'Retry'));
        retry.onclick = reload;
        loader.append(retry);
      } else if (changed) {
        warn(
          t(
            '切换失败，仍显示原看板。请重试。',
            'Could not switch. Your previous board is still open.',
          ),
        );
      } else {
        byId('connection').className = 'waiting';
        byId('connection').textContent = t('未同步', 'Offline');
        warn(
          t(
            '刷新失败，已保留上次获取的内容。',
            'Refresh failed. Showing the last available snapshot.',
          ),
        );
      }
      return;
    }
    if (changed) {
      currentSpace = space;
      if (fromLocation(memberSession) !== currentSpace)
        history.pushState(null, '', spacePath(location.pathname));
      showSpaces();
    }
    display(value, changed);
  }
  function select(space) {
    if (leaving || blocked()) return;
    if (space === currentSpace) {
      if (active && active.space !== currentSpace) {
        cancel();
        restoreLocation();
      }
      return;
    }
    if (active?.space !== space) return update(space);
  }
  function reload() {
    if (currentSpace && !active && !blocked() && !leaving) return update(currentSpace);
  }
  window.addEventListener('popstate', () => {
    if (leaving || !memberSession) return;
    const space = fromLocation(memberSession);
    if (!space) return sessionChanged();
    if (blocked()) return restoreLocation();
    select(space);
  });
  const here = document.querySelector('.workspace-tabs [aria-current]');
  here.onclick = (event) => {
    if (plainClick(event) && currentSpace && here.href === location.href) event.preventDefault();
  };
  if (initialData) {
    display(initialData, false);
    initialData = undefined;
  } else {
    spaceReady.then(() => {
      if (leaving) return;
      if (currentSpace) return reload();
      if (memberSession?.github_id) return; // The switcher shows the access error.
      const retry = node('a', 'btn', t('重新打开看板', 'Reopen board'));
      retry.href = location.pathname;
      loader.replaceChildren(retry);
    });
  }
  return { prepare, select, reload, discard, cancel };
}
