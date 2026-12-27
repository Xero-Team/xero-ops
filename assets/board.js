'use strict';
const project = byId('project'),
  statusFilter = byId('status'),
  taskFilter = byId('task-filter'),
  search = byId('search');
const panel = byId('link-sheet'),
  choice = byId('plan-choice');
let data,
  target,
  fetching = false,
  writing = false,
  refreshed = 0;
const isOpen = (e) => ['open', 'draft'].includes(e.state);
const stateLabels = () => ({
  open: t('开放', 'Open'),
  draft: t('草稿', 'Draft'),
  closed: t('已关闭', 'Closed'),
  merged: t('已合并', 'Merged'),
  unknown: t('待同步', 'Unknown'),
  active: t('进行中', 'Active'),
  planned: t('未开始', 'Planned'),
  blocked: t('受阻', 'Blocked'),
  done: t('已完成', 'Done'),
});
const laneLabels = () => ({
  inbox: t('待规划', 'Triage'),
  planned: t('已排期', 'Planned'),
  working: t('处理中', 'In progress'),
  closed: t('已关闭与完成', 'Closed & done'),
});
const basisText = (b) =>
  ({
    github: t('GitHub 关联', 'GitHub link'),
    reference: t('文本引用', 'Mention'),
    document: t('文档引用', 'Document'),
    manual: t('手动绑定', 'Linked'),
  })[b];
const stamp = (v) =>
  new Date(v).toLocaleString(zh ? 'zh-CN' : 'en', {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
function icon(kind) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', '0 0 20 20');
  svg.setAttribute('width', '16');
  svg.setAttribute('height', '16');
  svg.setAttribute('aria-hidden', 'true');
  const path = document.createElementNS(svg.namespaceURI, 'path');
  path.setAttribute(
    'd',
    {
      issue: 'M18 10a8 8 0 1 1-16 0 8 8 0 1 1 16 0 M11 10a1 1 0 1 1-2 0 1 1 0 1 1 2 0',
      pull: 'M4 6V14M6 4a2 2 0 1 1-4 0 2 2 0 1 1 4 0M6 16a2 2 0 1 1-4 0 2 2 0 1 1 4 0M18 16a2 2 0 1 1-4 0 2 2 0 1 1 4 0M16 14V8Q16 4 12 4H9m3-3-3 3 3 3',
      linked: 'M8 7l3-3a4 4 0 0 1 6 6l-3 3M12 13l-3 3a4 4 0 0 1-6-6l3-3M7 13l6-6',
      plan: 'M3 3v14h14M6 5h7M9 9h8M6 13h5',
    }[kind] || 'M3 10h14',
  );
  path.setAttribute('stroke', 'currentColor');
  path.setAttribute('stroke-width', '1.6');
  path.setAttribute('fill', 'none');
  path.setAttribute('stroke-linecap', 'round');
  path.setAttribute('stroke-linejoin', 'round');
  svg.append(path);
  return svg;
}
const badge = (state) => node('span', 'ticket-state ' + state, stateLabels()[state]);
function warn(text) {
  byId('warning').textContent = text;
  byId('warning').hidden = !text;
}
function options(el, pairs, description) {
  const v = el.value;
  el.replaceChildren();
  el.setAttribute('aria-label', description);
  for (const [id, name] of pairs) {
    const opt = node('option', '', name);
    opt.value = id;
    el.append(opt);
  }
  if (pairs.some(([id]) => String(id) === v)) el.value = v;
}
function selected() {
  return data.projects.filter((p) => (project.value ? String(p.id) === project.value : !p.archived));
}
function setPlans() {
  const tasks = [['', t('全部路线图条目', 'All roadmap items')]];
  for (const p of selected())
    for (const it of Object.values(p.plans)) tasks.push([it.id, p.name + ' / ' + it.title]);
  options(taskFilter, tasks, t('按路线图条目筛选', 'Filter by roadmap task'));
  byId('roadmap').href = spacePath('/plans' + (project.value ? '#project/' + project.value : ''));
}
function render() {
  if (leaving) return;
  byId('title').textContent = t('关联看板', 'Delivery board');
  document.title = [byId('title').textContent, spaceName(), 'Xero Ops'].filter(Boolean).join(' · ');
  byId('add-project').textContent = t('新建项目', 'New project');
  byId('add-project').href = spacePath('/plans#new-project');
  byId('add-project').hidden = !data;
  byId('roadmap').hidden = !data;
  byId('roadmap').textContent = t('查看甘特图 ↗', 'View Gantt ↗');
  byId('refresh').textContent = t('刷新', 'Refresh');
  byId('clear').textContent = t('重置', 'Reset');
  search.placeholder = t('搜索标题、#Issue 或 PR', 'Search title, #issue or PR');
  search.setAttribute('aria-label', search.placeholder);
  byId('footer').textContent = t(
    'GitHub 数据只读 · 修改计划不会改变仓库状态',
    'GitHub is read only · Planning does not change repository state',
  );
  if (!data) return;
  options(
    project,
    [
      ['', t('全部活跃项目', 'All active projects')],
      ...data.projects.map((p) => [p.id, p.name + (p.archived ? t(' · 归档', ' · Archived') : '')]),
    ],
    t('按项目筛选', 'Project filter'),
  );
  options(
    statusFilter,
    [
      ['', t('全部关联状态', 'All links')],
      ['open', t('开放 Issue', 'Open issues')],
      ['pulls', t('开放 PR', 'Open PRs')],
      ['linked', t('已关联计划', 'On roadmap')],
      ['missing', t('未关联计划', 'Off roadmap')],
      ['no-pr', t('开放 Issue 无 PR', 'Open issue, no PR')],
      ['follow', t('已合并，Issue 未关', 'Merged, issue open')],
      ['blocked', t('计划受阻', 'Blocked tasks')],
      ['orphan', t('计划尚无 GitHub 关联', 'Roadmap only')],
    ],
    t('按关联状态筛选', 'Relationship filter'),
  );
  setPlans();
  draw();
}
function stats(projects) {
  const insights = byId('insights');
  insights.replaceChildren();
  let issues = 0,
    pulls = 0,
    drafts = 0,
    missing = 0,
    linked = 0,
    noPr = 0;
  for (const p of projects) {
    for (const e of Object.values(p.entries)) {
      if (e.kind === 'pull' && isOpen(e)) {
        pulls++;
        if (e.state === 'draft') drafts++;
      }
      if (e.kind === 'issue' && isOpen(e)) issues++;
    }
    for (const c of p.cards) {
      if (c.issue && isOpen(p.entries[c.issue])) {
        if (Object.keys(c.plans).length) linked++;
        else missing++;
        if (!Object.keys(c.pulls).length) noPr++;
      }
    }
  }
  const rows = [
    ['open', 'issue', t('开放 Issue', 'Open issues'), issues, noPr + t(' 项无 PR', ' without PRs')],
    ['pulls', 'pull', t('开放 PR', 'Open PRs'), pulls, drafts + t(' 个草稿', ' drafts')],
    [
      'linked',
      'linked',
      t('已关联计划的 Issue', 'Issues on roadmap'),
      linked,
      issues ? Math.round((linked * 100) / issues) + '%' : '—',
    ],
    ['missing', 'plan', t('待关联的 Issue', 'Off-roadmap issues'), missing, t('查看详情 →', 'Review →')],
  ];
  for (const [key, symbol, title, n, detail] of rows) {
    const button = node('button', 'stat'),
      head = node('span', 'metric-line'),
      bottom = node('span', 'metric-line');
    button.type = 'button';
    button.setAttribute('aria-pressed', String(statusFilter.value === key));
    head.append(title, icon(symbol));
    bottom.append(node('b', '', n), node('small', '', detail));
    button.append(head, bottom);
    button.onclick = () => {
      statusFilter.value = statusFilter.value === key ? '' : key;
      taskFilter.value = '';
      search.value = '';
      draw();
    };
    insights.append(button);
  }
}
function match(p, c) {
  const issue = c.issue ? p.entries[c.issue] : null;
  const prs = Object.keys(c.pulls).map((id) => p.entries[id]);
  const tasks = Object.keys(c.plans).map((id) => p.plans[id]);
  if (taskFilter.value && !Object.hasOwn(c.plans, taskFilter.value)) return false;
  const q = search.value.toLowerCase().trim();
  if (q) {
    const docs = [issue, ...prs, ...tasks].filter(Boolean);
    const hit = /^#?\d+$/.test(q)
      ? docs.some((x) => x.number === Number(q.replace('#', '')))
      : [p.name, p.repo, ...docs.map((x) => x.title)].some((v) => v.toLowerCase().includes(q));
    if (!hit) return false;
  }
  switch (statusFilter.value) {
    case 'open':
      return issue && isOpen(issue);
    case 'pulls':
      return prs.some(isOpen);
    case 'linked':
      return tasks.length && issue && isOpen(issue);
    case 'missing':
      return !tasks.length && issue && isOpen(issue);
    case 'no-pr':
      return issue && isOpen(issue) && !prs.length;
    case 'follow':
      return issue && isOpen(issue) && prs.some((e) => e.state === 'merged');
    case 'blocked':
      return tasks.some((a) => a.status === 'blocked');
    case 'orphan':
      return !issue && !prs.length;
    default:
      return true;
  }
}
function githubLink(p, e, cls) {
  const title = e.title || t('在 GitHub 查看 #', 'Open on GitHub #') + e.number;
  if (data.demo) return node('span', cls, title);
  return link(
    title,
    'https://github.com/' + p.repo + (e.kind === 'pull' ? '/pull/' : '/issues/') + e.number,
    cls,
  );
}
function kindLabel(e, repo) {
  const value = node('span', 'kind');
  value.append(
    icon(e.kind),
    node('span', 'truncate', repo),
    node('em', '', (e.kind === 'pull' ? 'PR ' : e.kind === 'issue' ? 'Issue ' : '') + '#' + e.number),
  );
  return value;
}
function ticket(p, c) {
  const item = node('article', 'ticket');
  const issue = c.issue ? p.entries[c.issue] : null;
  const prs = Object.keys(c.pulls).map((n) => p.entries[n]);
  const primary = issue || prs[0];
  const head = node('div', 'issue-line');
  if (primary) {
    head.append(kindLabel(primary, p.name), badge(primary.state));
    item.append(head, githubLink(p, primary, 'issue-title'));
    item.dataset.ref = p.id + '-' + primary.number;
  } else {
    const kind = node('span', 'kind');
    kind.append(icon('plan'), p.name);
    head.append(kind, node('span', 'source-tag', t('路线图', 'Roadmap')));
    item.append(head);
  }
  if (issue)
    for (const e of prs) {
      const why = c.pulls[e.number],
        rel = node('div', 'relation'),
        inner = node('div'),
        caption = node('div', 'issue-line');
      const label = node('small', why === 'github' ? 'verified' : '', basisText(why));
      if (why === 'github' && p.links_at) label.title = stamp(p.links_at);
      caption.append(kindLabel(e, ''), badge(e.state), label);
      inner.append(caption, githubLink(p, e, ''));
      rel.append(inner);
      item.append(rel);
    }
  if (issue && isOpen(issue) && prs.some((e) => e.state === 'merged')) {
    item.append(node('p', 'await', t('已有 PR 合并，Issue 仍开放。', 'Merged PR, issue still open.')));
  }
  if (primary?.state === 'unknown')
    item.append(node('span', 'await', t('当前快照未覆盖这个编号。', 'Outside the current snapshot.')));
  if (!primary) item.append(node('p', 'provenance', t('尚未关联 Issue 或 PR', 'No issue or PR linked.')));
  for (const [id, why] of Object.entries(c.plans)) {
    const plan = p.plans[id],
      conn = node('a', 'connection');
    conn.href = spacePath('/plans#task/' + id);
    const line = node('span', 'plan-row');
    line.append(icon('plan'), 'Roadmap', badge(plan.status));
    conn.append(
      line,
      node('span', 'plan-label', (plan.milestone ? '◆ ' : '') + plan.title),
      node(
        'span',
        'provenance',
        plan.end +
          '  ·  ' +
          plan.progress +
          '%' +
          (plan.tentative ? t('  ·  建议', '  ·  Suggested') : '') +
          (primary ? '  ·  ' + basisText(why) : ''),
      ),
    );
    item.append(conn);
  }
  if (primary) {
    const foot = node('div', 'ticket-footer');
    foot.append(node('span', '', primary.updated_at ? stamp(primary.updated_at) : '—'));
    if (!p.archived) {
      const b = node(
        'button',
        '',
        Object.keys(c.plans).length ? t('＋ 追加关联', '＋ Link task') : t('＋ 关联计划', '＋ Plan'),
      );
      b.type = 'button';
      b.onclick = () => openLink(p, primary, c);
      foot.append(b);
    }
    item.append(foot);
  }
  return item;
}
function draw() {
  if (!data || leaving) return;
  const projects = selected();
  const empty = data.projects.length === 0;
  for (const el of document.querySelectorAll('#insights, .filters, #subline, #lanes, #sources, #add-project'))
    el.hidden = empty;
  const intro = byId('first-project');
  intro.hidden = !empty;
  if (empty) {
    const create = node('a', 'btn solid', t('＋ 新建项目', '＋ New project'));
    create.href = spacePath('/plans#new-project');
    const title = personalBoard()
      ? t('安排你的第一个项目', 'Plan your first project')
      : t('一起规划第一个项目', 'Start planning together');
    const text = personalBoard()
      ? t('记录个人计划，或关联公开仓库来跟进 Issue 和 PR。个人计划不会同步到组织看板。', 'Make a personal plan or follow issues and pull requests from a public repository. Your plans stay on this board.')
      : t('把成员协作的项目加到这里。关联公开仓库后，团队就能一起跟进 Issue、PR 和路线图。', 'Add a project your team works on. Link a public repository to track issues, pull requests and your roadmap together.');
    intro.replaceChildren(scopeIcon(personalBoard()), node('h2', '', title), node('p', '', text), create);
    byId('connection').textContent = t('已同步', 'Synced') + ' · r' + data.revision;
    byId('time').textContent = '';
    warn('');
    return;
  }
  stats(projects);
  const lanes = byId('lanes'),
    sources = byId('sources');
  lanes.replaceChildren();
  sources.replaceChildren();
  const rows = { inbox: [], planned: [], working: [], closed: [] };
  let count = 0;
  for (const p of projects) {
    for (const c of p.cards) {
      if (!match(p, c)) continue;
      rows[c.lane].push([p, c]);
      count++;
    }
    const src = node('div', 'sources-line');
    const name = node('span', '', p.repo || p.name);
    src.append(name);
    if (p.document) src.append(link(t('路线图原文 ↗', 'Roadmap ↗'), p.document));
    if (p.repo && !data.demo)
      src.append(link(t('全部 Issue ↗', 'All issues ↗'), 'https://github.com/' + p.repo + '/issues'));
    const info = [
      p.synced_at
        ? t('状态 ', 'Status ') + stamp(p.synced_at)
        : p.repo
          ? t('尚未同步', 'Not synced')
          : t('未设置仓库', 'No repository'),
      p.links_at ? t('关联凭据 ', 'Link evidence ') + stamp(p.links_at) : '',
      p.failed ? t('刷新失败', 'Fetch failed') : '',
      p.partial ? t('部分数据', 'Partial') : '',
    ].filter(Boolean);
    src.append(node('span', '', info.join(' · ')));
    sources.append(src);
  }
  const names = laneLabels();
  for (const [key, items] of Object.entries(rows)) {
    const lane = node('section', 'lane'),
      head = node('div', 'column-heading'),
      body = node('div', 'lane-body');
    const state = { inbox: 'blocked', planned: 'planned', working: 'active', closed: 'done' }[key];
    head.append(
      node('span', 'dot ' + state),
      node('h2', '', names[key]),
      node('span', 'total', items.length),
    );
    lane.append(head, body);
    lanes.append(lane);
    if (!items.length) body.append(node('div', 'empty-lane', t('暂无匹配项', 'No matching items')));
    let loaded = 0;
    const more = node('button', 'more');
    more.type = 'button';
    const add = () => {
      more.remove();
      for (const [p, c] of items.slice(loaded, loaded + 12)) body.append(ticket(p, c));
      loaded += 12;
      if (loaded < items.length) {
        more.textContent = t('显示更多', 'Show more') + ' · ' + (items.length - loaded);
        body.append(more);
      }
    };
    more.onclick = add;
    add();
  }
  const pending = projects.some((p) => p.repo && !p.synced_at && !p.archived),
    incomplete = projects.some((p) => p.partial || p.failed);
  byId('connection').className = incomplete || pending || data.demo ? 'waiting' : '';
  byId('connection').textContent = data.demo
    ? t('离线演示', 'Demo')
    : incomplete
      ? t('部分数据', 'Partial')
      : pending
        ? t('等待同步', 'Pending')
        : t('已同步', 'Synced') + ' · r' + data.revision;
  byId('time').textContent = t(
    '从路线图追踪到 Issue 和 PR，分别查看计划进度与 GitHub 状态。',
    'Track roadmap tasks, issues and pull requests with their own statuses.',
  );
  byId('found').textContent =
    projects.length + t(' 个项目 · ', ' projects · ') + count + t(' 张卡片', ' cards');
  byId('origin').textContent = t(
    '引用仅作线索 · GitHub 关联按下方凭据时间显示',
    'Mentions are hints · GitHub links are dated below',
  );
  if (data.demo)
    warn(
      t(
        '离线演示使用模拟的编号、标题和状态。',
        'Offline example. Numbers, titles and statuses are simulated.',
      ),
    );
  else if (incomplete || pending)
    warn(
      t(
        '部分仓库数据尚未同步或不完整，请核对下方采集时间。',
        'Some repositories are pending or incomplete. See collection times below.',
      ),
    );
  else warn('');
}
function openLink(p, e, card) {
  target = { pid: p.id, number: e.number, repo: p.repo };
  byId('link-title').textContent = t('关联已有计划', 'Link a roadmap task');
  byId('subject').textContent = p.name + ' #' + e.number + ' · ' + e.title;
  byId('plan-label').textContent = t('选择同一项目内的计划', 'Select a task in this project');
  const pairs = Object.values(p.plans)
    .filter((a) => !Object.hasOwn(card.plans, a.id))
    .map((a) => [a.id, a.title]);
  options(choice, [['', t('请选择计划', 'Choose a task')], ...pairs], t('已建计划', 'Roadmap tasks'));
  choice.value = '';
  choice.disabled = !pairs.length;
  byId('link-info').textContent = pairs.length
    ? t(
        '只修改 Ops 内的计划。不会在 GitHub 上发消息或改变 Issue 和 PR。',
        'Only the Ops task changes. No GitHub comments or updates will be sent.',
      )
    : t('没有其他可关联的计划。可以新建一项。', 'No other tasks are available. Create one below.');
  const create = byId('create-linked');
  create.href = spacePath('/plans#new/' + p.id + '/' + e.number);
  create.textContent = t('为此条目新建计划 →', 'Create a new task for this item →');
  byId('confirm').disabled = !pairs.length;
  byId('confirm').textContent = t('确认关联', 'Link task');
  byId('cancel').textContent = t('取消', 'Cancel');
  byId('close').setAttribute('aria-label', t('关闭', 'Close'));
  byId('validation').hidden = true;
  panel.showModal();
}
byId('link-form').onsubmit = async (event) => {
  event.preventDefault();
  if (writing || !choice.value) return;
  writing = true;
  byId('confirm').disabled = true;
  try {
    const current = await spaceFetch('/api/workspace', {
      cache: 'no-store',
      signal: AbortSignal.timeout(14000),
    });
    if (current.status === 401) {
      leave('expired');
      return;
    }
    if (!current.ok) throw new Error();
    const w = await current.json(),
      it = w.tasks.find((i) => i.id === Number(choice.value) && i.project === target.pid);
    if (
      !it ||
      w.revision !== data.revision ||
      w.projects.find((p) => p.id === target.pid)?.repo !== target.repo
    )
      throw new Error();
    const { id, project: pid, updated_at, updated_by, ...item } = it;
    item.github = [...new Set([...(item.github || []), target.number])];
    const res = await spaceFetch('/api/workspace', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ revision: w.revision, command: { op: 'update_task', id, item } }),
      signal: AbortSignal.timeout(16000),
    });
    if (res.status === 401) {
      leave('expired');
      return;
    }
    if (!res.ok) throw new Error();
    panel.close();
    await load();
  } catch {
    byId('validation').hidden = false;
    byId('validation').textContent = t(
      '未确认保存。请先刷新，并检查计划是否已达到 32 个关联上限。',
      'Could not verify save. Refresh and check the 32-link limit.',
    );
  } finally {
    writing = false;
    byId('confirm').disabled = false;
  }
};
byId('close').onclick = byId('cancel').onclick = () => {
  if (!writing) panel.close();
};
panel.oncancel = (e) => {
  if (writing) e.preventDefault();
};
async function load() {
  if (fetching || panel.open || leaving) return;
  fetching = true;
  byId('refresh').disabled = true;
  try {
    const res = await spaceFetch('/api/board', { cache: 'no-store', signal: AbortSignal.timeout(15000) });
    if (res.status === 401) {
      leave('expired');
      return;
    }
    if (!res.ok) throw new Error();
    const initial = !data,
      next = await res.json();
    if (leaving || panel.open) return;
    data = next;
    refreshed = Date.now();
    render();
    const match = /^#project\/(\d+)$/.exec(location.hash);
    if (initial && match && data.projects.some((p) => p.id === Number(match[1]))) {
      project.value = match[1];
      setPlans();
      draw();
    }
    const task = /^#task\/(\d+)$/.exec(location.hash);
    if (initial && task) {
      const active = data.projects.find((p) => Object.hasOwn(p.plans, task[1]));
      if (active) {
        project.value = active.id;
        setPlans();
        taskFilter.value = task[1];
        draw();
      }
    }
  } catch {
    if (!leaving) {
      warn(
        t(
          '未能刷新，请检查连接。保留上次获取的内容。',
          'Refresh failed. Showing the last available snapshot.',
        ),
      );
      byId('connection').textContent = t('未同步', 'Offline');
    }
  } finally {
    fetching = false;
    if (!leaving) byId('refresh').disabled = false;
  }
}
project.onchange = () => {
  if (!data) return;
  taskFilter.value = '';
  setPlans();
  draw();
};
statusFilter.onchange = taskFilter.onchange = search.oninput = draw;
byId('clear').onclick = () => {
  if (!data) return;
  project.value = '';
  statusFilter.value = '';
  search.value = '';
  taskFilter.value = '';
  setPlans();
  draw();
};
byId('refresh').onclick = load;
document.addEventListener('visibilitychange', () => {
  if (!document.hidden && Date.now() - refreshed > 15000) load();
});
setInterval(() => {
  if (!document.hidden) load();
}, 120000);
render();
load();
