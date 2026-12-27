'use strict';
const el = (id) => document.getElementById(id);
const make = (tag, text) => {
  const node = document.createElement(tag);
  node.textContent = text;
  return node;
};
let zh = true,
  user = '',
  busy = false,
  done = false,
  failed = false,
  checking = false,
  attempt = 0,
  preview,
  devices,
  pendingRevoke,
  removing = false,
  devicesRequest = 0;
try {
  zh = localStorage.getItem('xero-language') !== 'en';
} catch {
  /* optional */
}
const t = (cn, en) => (zh ? cn : en);
const code = () => el('code').value.trim().toUpperCase().replaceAll('-', '');
function expired() {
  location.replace('/login?view=cli&expired');
}
async function api(path, payload) {
  const res = await fetch('/api/' + path, {
    cache: 'no-store',
    signal: AbortSignal.timeout(12000),
    ...(payload
      ? {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(payload),
        }
      : {}),
  });
  if (res.status === 401) expired();
  if (!res.ok) throw new Error();
  return res.status === 204 ? null : res.json();
}
function render() {
  document.documentElement.lang = t('zh-CN', 'en');
  el('language-label').textContent = t('English', '简体中文');
  el('workspace').textContent = t('项目规划与发布验收', 'Planning and release checks');
  el('description').textContent = t(
    '终端和网页共用同一份计划。',
    'Manage the same plans from the terminal and the web.',
  );
  el('heading').textContent = done
    ? t('已授权终端', 'Terminal authorized')
    : t('连接命令行', 'Connect the CLI');
  el('hint').textContent = user ? t('当前账号 ', 'Signed in as ') + user : '';
  el('code-label').textContent = t('终端配对码', 'Pairing code');
  el('pair-warn').textContent = t(
    '只输入你在自己终端生成的配对码。授权后，该终端可读写你的个人和组织看板。',
    'Only enter a code from your own terminal. It will be able to read and edit your personal and organization boards.',
  );
  const consent = el('request');
  consent.hidden = !preview && !checking;
  if (checking) consent.textContent = t('正在核对设备…', 'Checking terminal…');
  else if (preview?.device) {
    consent.replaceChildren(
      make('b', preview.device),
      make(
        'span',
        t(
          '退出网页后仍可访问，可随时在下方撤销。',
          'Access continues after browser sign-out. Revoke it below at any time.',
        ),
      ),
    );
  } else if (preview) {
    consent.textContent = t(
      '临时连接，最晚随当前网页会话到期。',
      'Temporary login. Expires with this browser session.',
    );
  } else consent.replaceChildren();
  el('submit').textContent = preview?.device
    ? t('授权这台设备 ' + preview.days + ' 天', 'Authorize for ' + preview.days + ' days')
    : t('授权这台终端', 'Authorize this terminal');
  el('submit').setAttribute('aria-busy', String(busy || checking));
  el('submit').disabled = busy || checking || !user;
  el('code').disabled = busy;
  el('error').hidden = !failed;
  el('error').textContent = failed
    ? t(
        '配对未完成，请检查连接和 5 分钟内生成的配对码。',
        'Could not pair. Check the connection and the five-minute code.',
      )
    : '';
  el('pair').hidden = done;
  el('notice').hidden = el('again').hidden = !done;
  el('notice').textContent = t(
    '等待终端提示登录成功，再运行 xops spaces 查看可用看板。',
    'Wait for the terminal to sign in, then run xops spaces to see your boards.',
  );
  el('again').textContent = t('连接另一台设备', 'Connect another terminal');
  el('back').textContent = t('返回项目规划', 'Go to planning');
  el('how').textContent = t('如何安装和登录', 'Install and sign in');
  el('copy').textContent = t('复制命令', 'Copy commands');
  el('devices-title').textContent = t('已授权设备', 'Remembered devices');
  el('reload').textContent = t('刷新', 'Refresh');
  const safe =
    location.protocol === 'https:' ||
    ['127.0.0.1', 'localhost', '[::1]'].includes(location.hostname);
  const login =
    'xops login --server ' +
    (safe ? location.origin : 'https://YOUR-OPS-HOST') +
    ' \\\n ' +
    (devices?.device_days ? ' --remember' : '') +
    (github ? ' --space personal' : '') +
    ' --open';
  el('commands').textContent = [
    'brew tap xero-team/ops \\\n  https://github.com/Xero-Team/xero-ops.git',
    'brew install xero-team/ops/xero-ops',
    login,
    'xops current',
  ].join('\n');
  el('install-hint').textContent = safe
    ? t(
        '只在受信任的电脑上使用 --remember。省略该参数可临时登录。',
        'Use --remember only on trusted computers. Omit it for temporary access.',
      )
    : t(
        '请先将示例地址替换为本站的 HTTPS 地址。',
        'Replace the example host with this site’s HTTPS origin first.',
      );
  drawDevices();
}
let github = false;
function drawDevices() {
  const list = el('device-list');
  list.replaceChildren();
  if (!devices) return;
  if (!devices.devices.length) {
    list.append(make('p', t('还没有长期授权的设备。', 'No remembered devices yet.')));
    return;
  }
  const clock = new Intl.DateTimeFormat(t('zh-CN', 'en'), {
    dateStyle: 'medium',
    timeStyle: 'short',
  });
  for (const d of devices.devices) {
    const row = make('div', ''),
      detail = make('div', '');
    row.className = 'terminal';
    const stamp = clock.format(new Date(d.created_at));
    const expiry = clock.format(new Date(d.expires_at));
    detail.append(
      make('b', d.name),
      make('small', t('授权于 ', 'Added ') + stamp),
      make('small', t('到期于 ', 'Expires ') + expiry),
    );
    const confirm = pendingRevoke === d.id;
    const button = make('button', confirm ? t('确认撤销', 'Revoke now') : t('撤销', 'Revoke'));
    button.className = 'revoke';
    button.disabled = removing;
    button.onclick = () => {
      if (confirm) revoke(d.id);
      else {
        pendingRevoke = d.id;
        drawDevices();
      }
    };
    row.append(detail);
    if (confirm) {
      const cancel = make('button', t('取消', 'Cancel'));
      cancel.onclick = () => {
        pendingRevoke = undefined;
        drawDevices();
      };
      cancel.disabled = removing;
      row.append(cancel);
    }
    row.append(button);
    list.append(row);
  }
}
async function refresh() {
  const request = ++devicesRequest;
  el('reload').disabled = true;
  try {
    const result = await api('cli/devices');
    if (request !== devicesRequest) return;
    devices = result;
    el('device-result').textContent = '';
    render();
  } catch {
    if (request === devicesRequest)
      el('device-result').textContent = t(
        '未能加载设备，请刷新重试。',
        'Unable to list devices. Try refreshing.',
      );
  } finally {
    if (request === devicesRequest) el('reload').disabled = false;
  }
}
async function revoke(id) {
  if (removing) return;
  removing = true;
  drawDevices();
  try {
    await api('cli/revoke', { id });
    pendingRevoke = undefined;
    await refresh();
  } catch {
    el('device-result').textContent = t(
      '撤销未确认，请刷新设备列表。',
      'Could not verify revocation. Refresh the device list.',
    );
  } finally {
    removing = false;
    drawDevices();
  }
}
async function inspect() {
  const value = code(),
    request = ++attempt;
  preview = undefined;
  failed = false;
  checking = value.length === 8;
  render();
  if (!checking) return;
  try {
    const result = await api('cli/preview', { code: value });
    if (request === attempt && value === code()) preview = { ...result, code: value };
  } catch {
    if (request === attempt) failed = true;
  } finally {
    if (request === attempt) {
      checking = false;
      render();
    }
  }
}
el('code').oninput = inspect;
el('language').onclick = () => {
  zh = !zh;
  try {
    localStorage.setItem('xero-language', zh ? 'zh' : 'en');
  } catch {}
  render();
};
el('pair').onsubmit = async (event) => {
  event.preventDefault();
  if (busy || checking || !user || done) return;
  if (!preview || code() !== preview.code) {
    if (code().length === 8) await inspect();
    else {
      failed = true;
      render();
    }
    return;
  }
  busy = true;
  failed = false;
  render();
  try {
    await api('cli/approve', { code: preview.code, remember: !!preview.device });
    if (preview.device) setTimeout(refresh, 2700);
    el('code').value = '';
    preview = undefined;
    done = true;
  } catch {
    failed = true;
  }
  busy = false;
  render();
};
el('again').onclick = () => {
  done = false;
  render();
  el('code').focus();
};
el('reload').onclick = refresh;
el('copy').onclick = async () => {
  try {
    await navigator.clipboard.writeText(el('commands').textContent);
    el('copy').textContent = t('已复制', 'Copied');
  } catch {
    el('copy').textContent = t('请手动复制上方命令', 'Copy the commands above manually');
  }
};
render();
api('session')
  .then((info) => {
    if (info.cli) throw new Error();
    user = info.username;
    github = !!info.github_id;
    render();
    refresh();
  })
  .catch(() => {
    failed = true;
    render();
  });
window.addEventListener('storage', (e) => {
  if (e.key === 'xero-sign-out') expired();
});
window.addEventListener('pageshow', (e) => {
  if (e.persisted) location.reload();
});
