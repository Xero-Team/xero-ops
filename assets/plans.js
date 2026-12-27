'use strict';
// The timeline works with calendar days. UTC arithmetic avoids local DST changes.
const DAY = 86400000;
const iso = (d) => new Date(d * DAY).toISOString().slice(0, 10);
const day = (s) => Date.parse(s + 'T00:00:00Z') / DAY;
const now = new Date();
const today = Date.UTC(now.getFullYear(), now.getMonth(), now.getDate()) / DAY;
const monday = (d) => d - ((new Date(d * DAY).getUTCDay() + 6) % 7);
const short = (d) => iso(d).slice(5).replace('-', '/');
const month = (d) =>
  new Date(d * DAY).toLocaleDateString(zh ? 'zh-CN' : 'en', { month: 'short', timeZone: 'UTC' });
const taskDate = (it) => (it.milestone ? it.start : it.start + ' – ' + it.end);
const statusText = (s) =>
  ({
    planned: t('未开始', 'Planned'),
    active: t('进行中', 'Active'),
    blocked: t('受阻', 'Blocked'),
    done: t('已完成', 'Done'),
  })[s];
const states = ['planned', 'active', 'blocked', 'done'];
const btn = (cls, text, fn) => {
  const b = node('button', cls, text);
  b.type = 'button';
  b.onclick = fn;
  return b;
};
const describe = (el, text) => {
  el.title = text;
  el.setAttribute('aria-label', text);
  return el;
};
function option(parent, value, text) {
  const o = node('option', '', text);
  o.value = String(value);
  parent.append(o);
}
let mode = matchMedia('(max-width:700px)').matches ? 'list' : 'timeline';
let scale = '120',
  anchor = monday(today),
  board,
  pending = false,
  refreshed = 0,
  messageTimeout;
const collapsed = new Set(),
  expandedRanges = new Set();
const panel = byId('panel'),
  form = byId('editor'),
  fields = byId('fields');
const projectFilter = byId('project'),
  statusFilter = byId('status'),
  search = byId('search');
let taskIndex = new Map(),
  reading = false;
const projectById = (id) => board.projects.find((p) => p.id === Number(id));
const currentProject = () => projectById(projectFilter.value);
function announce(text) {
  const toast = byId('toast');
  toast.textContent = text;
  toast.hidden = false;
  clearTimeout(messageTimeout);
  messageTimeout = setTimeout(() => {
    toast.hidden = true;
  }, 3100);
}
function warning(text) {
  byId('warning').textContent = text;
  byId('warning').hidden = !text;
}
function setText(id, cn, en) {
  byId(id).textContent = t(cn, en);
}
function render() {
  if (leaving) return;
  setText('title', '项目规划', 'Project planning');
  document.title = [byId('title').textContent, spaceName(), 'Xero Ops'].filter(Boolean).join(' · ');
  setText('new-project', '新建项目', 'New project');
  setText('new-task', '＋ 新建计划', '＋ New task');
  setText('history', '变更记录', 'History');
  setText('timeline', '甘特图', 'Gantt');
  setText('list', '列表', 'List');
  setText('today', '今天', 'Today');
  setText('refresh', '刷新', 'Refresh');
  describe(byId('prev'), t('上一时段', 'Previous period'));
  describe(byId('next'), t('下一时段', 'Next period'));
  describe(byId('close'), t('关闭', 'Close'));
  describe(projectFilter, t('项目筛选', 'Filter by project'));
  describe(statusFilter, t('状态筛选', 'Filter by status'));
  search.placeholder = t('搜索计划、负责人或 #编号', 'Task, owner or #number');
  search.setAttribute('aria-label', search.placeholder);
  byId('footer').textContent = t(
    '建议日期可在编辑计划时确认',
    'Confirm suggested dates in the task editor',
  );
  [...byId('zoom').children].forEach(
    (b, i) =>
      (b.textContent = t(
        ['两周', '六周', '四个月', '一年', '全部'][i],
        ['2 wk', '6 wk', '4 mo', 'Year', 'Fit'][i],
      )),
  );
  for (const id of ['history', 'new-project', 'new-task']) byId(id).disabled = !board;
  if (!board) return;
  const pf = projectFilter.value,
    sf = statusFilter.value;
  projectFilter.replaceChildren();
  statusFilter.replaceChildren();
  option(projectFilter, '', t('全部活跃项目', 'All active projects'));
  for (const p of board.projects)
    option(projectFilter, p.id, p.name + (p.archived ? t(' · 归档', ' · Archived') : ''));
  if (projectById(pf)) projectFilter.value = pf;
  option(statusFilter, '', t('全部状态', 'All statuses'));
  for (const s of states) option(statusFilter, s, statusText(s));
  option(statusFilter, 'milestone', t('仅里程碑', 'Milestones'));
  option(statusFilter, 'tentative', t('建议排期', 'Suggested'));
  statusFilter.value = sf;
  taskIndex = new Map(board.tasks.map((it) => [it.id, it]));
  byId('connection').className = '';
  byId('connection').textContent = t('已同步', 'Synced') + ' · r' + board.revision;
  draw();
}
function filtered() {
  const selected = currentProject(),
    status = statusFilter.value,
    q = search.value.toLowerCase().trim();
  const projects = selected ? [selected] : board.projects.filter((p) => !p.archived);
  const groups = new Map(projects.map((p) => [p.id, { p, items: [] }]));
  for (const it of board.tasks) {
    if (!groups.has(it.project)) continue;
    if (
      status &&
      status !== it.status &&
      !(status === 'milestone' && it.milestone) &&
      !(status === 'tentative' && it.tentative)
    )
      continue;
    if (
      q &&
      ![it.title, it.owner, it.note, '#' + it.id, ...(it.github || []).map((n) => '#' + n)].some((s) =>
        s.toLowerCase().includes(q),
      )
    )
      continue;
    groups.get(it.project).items.push(it);
  }
  for (const g of groups.values()) g.items.sort((a, b) => a.start.localeCompare(b.start) || a.id - b.id);
  return [...groups.values()].filter((g) => g.items.length || (!q && !status));
}
function summary(items, groups) {
  const wrap = byId('overview');
  wrap.replaceChildren();
  const done = items.filter((i) => i.status === 'done').length;
  const active = items.filter((i) => i.status === 'active').length;
  const blocked = items.filter((i) => i.status === 'blocked').length;
  const next = items
    .filter((i) => i.milestone && i.status !== 'done' && day(i.start) >= today)
    .sort((a, b) => a.start.localeCompare(b.start))[0];
  function metric(label, n, sub, style) {
    const el = node('div', 'summary'),
      head = node('span', 'caption'),
      count = node('div', 'count');
    if (style) head.append(node('span', 'dot ' + style));
    head.append(label);
    count.append(node('strong', '', n), node('small', '', sub));
    el.append(head, count);
    wrap.append(el);
  }
  metric(t('计划总数', 'Total tasks'), items.length, groups.length + t(' 个项目', ' projects'));
  metric(t('进行中', 'Active'), active, blocked + t(' 项受阻', ' blocked'), 'active');
  metric(
    t('已完成', 'Completed'),
    done,
    (items.length ? Math.round((done / items.length) * 100) : 0) + '%',
    'done',
  );
  const box = next ? btn('summary feature', '', () => openTask(next)) : node('div', 'summary feature');
  box.append(node('span', 'caption', t('◆ 下个里程碑', '◆ Next milestone')));
  const title = node(
    'strong',
    'truncate',
    next ? next.title : t('暂无待办里程碑', 'No upcoming milestone'),
  );
  title.title = title.textContent;
  box.append(title);
  if (next)
    box.append(
      node(
        'span',
        'details truncate',
        projectById(next.project).name +
          '  ·  ' +
          next.start +
          (next.tentative ? t('  ·  建议', '  ·  Suggested') : ''),
      ),
    );
  wrap.append(box);
  byId('time').textContent =
    items.filter((i) => i.tentative).length +
    t(' 项为建议排期', ' suggested dates') +
    '  ·  ' +
    t('更新于 ', 'Refreshed ') +
    new Date(refreshed).toLocaleTimeString(zh ? 'zh-CN' : 'en', { hour: '2-digit', minute: '2-digit' });
}
function period(items) {
  let start = anchor,
    length = Number(scale);
  if (scale === 'all') {
    const min = Math.min(...items.map((it) => day(it.start)), today);
    const max = Math.max(...items.map((it) => day(it.end)), today + 14);
    length = max - min + 1;
    const pad = Math.ceil(length * 0.025);
    start = min - pad;
    length += 2 * pad;
  }
  const end = start + length - 1;
  const step =
    length <= 14
      ? 1
      : length <= 45
        ? 7
        : length <= 135
          ? 14
          : length <= 400
            ? 0
            : -Math.ceil(((length / 365) * 12) / 10);
  const ticks = [];
  let d = start;
  while (d <= end) {
    const date = new Date(d * DAY),
      weekday = date.getUTCDay();
    const m = date.getUTCMonth(),
      y = date.getUTCFullYear();
    const next = step > 0 ? d + step : Date.UTC(y, m + (step === 0 ? 1 : -step), 1) / DAY;
    let top = step === 1 ? ['日', '一', '二', '三', '四', '五', '六'][weekday] : month(d);
    if (!zh && step === 1) top = ['Su', 'Mo', 'Tu', 'We', 'Th', 'Fr', 'Sa'][weekday];
    const bottom = step === 1 ? date.getUTCDate() : step > 0 ? short(d) : y;
    ticks.push({
      d,
      top,
      bottom,
      extra: step === 1 && [0, 6].includes(weekday) ? ' sat' : date.getUTCDate() <= 7 ? ' major' : '',
      size: Math.min(next, end + 1) - d,
    });
    d = next;
  }
  byId('range').textContent =
    iso(start).replaceAll('-', '/') +
    ' – ' +
    (iso(end).slice(0, 4) === iso(start).slice(0, 4) ? short(end) : iso(end).replaceAll('-', '/'));
  for (const key of ['next', 'prev']) byId(key).disabled = scale === 'all';
  return { start, end, length, ticks, pct: (n) => (n * 100) / length + '%' };
}
function grid(s, header = false) {
  const fragment = document.createDocumentFragment();
  for (const tick of s.ticks) {
    const line = node('div', (header ? 'tick' : 'gridline') + tick.extra);
    line.style.left = s.pct(tick.d - s.start);
    line.style.width = s.pct(tick.size);
    if (header && tick.size / s.length > 0.04)
      line.append(node('span', '', tick.top), node('b', '', tick.bottom));
    fragment.append(line);
  }
  if (today >= s.start && today <= s.end) {
    const line = node('span', 'now-line');
    line.title = t('今天', 'Today');
    line.style.left = s.pct(today - s.start + 0.5);
    fragment.append(line);
  }
  return fragment;
}
function selectPeriod(d) {
  if (scale === 'all') scale = '120';
  anchor = monday(d);
  draw();
  byId('scroll').scrollLeft = 0;
}
function groupHeader(g, s) {
  const { p, items } = g,
    left = node('div', 'group-title');
  const closed = collapsed.has(p.id);
  const toggle = btn('expand-group', closed ? '▸' : '▾', () => {
    if (closed) collapsed.delete(p.id);
    else collapsed.add(p.id);
    draw();
  });
  toggle.setAttribute('aria-expanded', String(!closed));
  describe(toggle, (closed ? t('展开 ', 'Expand ') : t('收起 ', 'Collapse ')) + p.name);
  const title = btn('name truncate', p.name, () => openProject(p));
  title.title = (p.summary || p.repo || p.name) + ' · ' + t('编辑项目', 'Edit project');
  left.append(toggle, title, node('span', 'total', items.length));
  if (p.document) left.append(link(t('文档 ↗', 'Docs ↗'), p.document));
  if (!p.archived)
    left.append(
      describe(
        btn('add', '＋', () => openTask(null, p.id)),
        t('新建计划 · ', 'New task · ') + p.name,
      ),
    );
  if (mode === 'list') return left;
  const row = node('div', 'line-item group-row'),
    right = node('div', 'span-track');
  const a = Math.max(s.start, Math.min(...items.map((it) => day(it.start))));
  const b = Math.min(s.end, Math.max(...items.map((it) => day(it.end))));
  if (a <= b) {
    right.style.setProperty('--start', s.pct(a - s.start));
    right.style.setProperty('--length', s.pct(b - a + 1));
  } else right.classList.add('no-span');
  right.append(grid(s));
  row.append(left, right);
  return row;
}
function tooltip(it) {
  const deps = it.depends_on.map((n) => '#' + n + ' ' + (taskIndex.get(n)?.title || ''));
  return [
    it.title,
    taskDate(it),
    statusText(it.status) + ' ' + it.progress + '%',
    it.owner,
    it.tentative ? t('建议日期', 'Suggested dates') : '',
    deps.length ? t('前置计划 ', 'Depends on ') + deps.join(' / ') : '',
    it.note,
  ]
    .filter(Boolean)
    .join('\n');
}
function labelFor(it) {
  const b = btn((mode === 'list' ? 'list-row ' : 'task-label ') + it.status, '', () => openTask(it));
  b.dataset.task = it.id;
  b.title = tooltip(it);
  const body = node('span', 'body'),
    meta = node('span', 'meta');
  const late = day(it.end) < today && it.status !== 'done' && !it.tentative;
  meta.append(
    node(
      'span',
      late ? 'late' : '',
      late
        ? t('逾期', 'Late')
        : it.milestone
          ? short(day(it.start))
          : short(day(it.start)) + '–' + short(day(it.end)),
    ),
  );
  if (it.tentative) meta.append(node('span', 'mini', t('建议', 'Draft')));
  if (mode === 'list' && !late) meta.firstChild.remove();
  if (it.owner) meta.append(node('span', 'truncate extra', it.owner));
  if (it.depends_on.length) meta.append(node('span', 'extra', '↳ ' + it.depends_on.length));
  if (it.github?.length)
    meta.append(node('span', 'truncate extra', it.github.map((n) => '#' + n).join(' ')));
  body.append(node('span', 'title truncate', it.title), meta);
  b.append(node('span', 'dot' + (it.milestone ? ' diamond' : '')), body);
  if (mode === 'list')
    b.append(
      node('span', 'date-range', taskDate(it)),
      node('span', 'list-state', statusText(it.status) + ' · ' + it.progress + '%'),
    );
  else b.append(node('span', 'percent', it.progress + '%'));
  return b;
}
function placeTask(it, s, lines) {
  if (mode === 'list') return labelFor(it);
  const row = node('div', 'line-item'),
    track = node('div', 'track');
  track.append(lines.cloneNode(true));
  const a = day(it.start),
    b = day(it.end);
  if (a > s.end || b < s.start) {
    const after = a > s.end;
    track.append(
      btn('jump ' + (after ? 'right' : 'left'), after ? it.start + ' →' : '← ' + it.end, () =>
        selectPeriod(a),
      ),
    );
  } else {
    const start = Math.max(a, s.start) - s.start,
      duration = Math.min(b, s.end) - Math.max(a, s.start) + 1;
    const cls = 'band ' + it.status + (it.tentative ? ' tentative' : '') + (it.milestone ? ' point' : '');
    const bar = describe(
      btn(cls, '', () => openTask(it)),
      tooltip(it),
    );
    bar.style.left = s.pct(start + (it.milestone ? 0.5 : 0));
    if (!it.milestone) {
      bar.style.width = s.pct(duration);
      const fill = node('span', 'fill');
      fill.style.width =
        Math.max(0, Math.min(100, ((b - a + 1) * it.progress - (start + s.start - a) * 100) / duration)) +
        '%';
      bar.append(fill);
      if (duration / s.length > 0.08) {
        const shortId = it.title.split(' · ')[0];
        const label = duration / s.length < 0.18 && shortId.length <= 8 ? shortId : it.title;
        bar.append(node('span', 'bar-title truncate', label));
      }
    }
    if (!projectById(it.project).archived) enableMove(bar, track, it, s);
    track.append(bar);
  }
  row.append(labelFor(it), track);
  return row;
}
// A drag only proposes a change. The editor must be saved before it commits.
function enableMove(bar, track, it, s) {
  let x = null,
    offset = 0,
    skip = false;
  bar.onpointerdown = (e) => {
    if (e.button !== 0 || e.pointerType === 'touch') return;
    x = e.clientX;
    offset = 0;
    skip = false;
    bar.setPointerCapture(e.pointerId);
  };
  bar.onpointermove = (e) => {
    if (x === null) return;
    const width = track.getBoundingClientRect().width / s.length;
    offset = Math.abs(e.clientX - x) < 4 ? 0 : Math.round((e.clientX - x) / width);
    bar.classList.toggle('dragging', !!offset);
    bar.style.translate = offset * width + 'px 0';
    if (offset) bar.title = iso(day(it.start) + offset) + ' – ' + iso(day(it.end) + offset);
  };
  function reset() {
    x = null;
    bar.style.translate = '';
    bar.classList.remove('dragging');
    bar.title = tooltip(it);
  }
  bar.onpointercancel = reset;
  bar.onpointerup = () => {
    if (x === null) return;
    reset();
    if (!offset) return;
    skip = true;
    openTask(it, it.project, offset);
    setTimeout(() => {
      skip = false;
    }, 300);
  };
  bar.onclick = () => {
    if (!skip) openTask(it);
  };
}
function draw() {
  if (!board || leaving) return;
  for (const b of byId('mode').children) b.setAttribute('aria-pressed', String(mode === b.value));
  for (const b of byId('zoom').children) b.setAttribute('aria-pressed', String(scale === b.value));
  byId('period').hidden = mode === 'list';
  const chart = byId('chart'),
    legend = byId('legend'),
    content = document.createDocumentFragment();
  chart.className = mode;
  const groups = filtered(),
    items = groups.flatMap((g) => g.items),
    s = period(items),
    lines = grid(s);
  summary(items, groups);
  byId('new-task').disabled = !!currentProject()?.archived;
  if (mode === 'timeline') {
    const head = node('div', 'line-item header-row'),
      axis = node('div', 'axis');
    const caption = node('div', 'axis-label', t('项目 / 计划', 'Project / Task'));
    caption.append(
      btn('', collapsed.size ? t('全部展开', 'Expand all') : t('全部收起', 'Collapse all'), () => {
        if (collapsed.size) collapsed.clear();
        else groups.forEach((g) => collapsed.add(g.p.id));
        draw();
      }),
    );
    axis.append(grid(s, true));
    head.append(caption, axis);
    content.append(head);
  }
  if (!groups.length) {
    const noFilter = !statusFilter.value && !search.value;
    const box = node(
      'div',
      'empty',
      noFilter
        ? t('先新建项目，再安排第一项计划。', 'Start by adding a project.')
        : t('没有符合条件的计划。', 'No matching tasks.'),
    );
    box.append(
      noFilter
        ? btn('btn', t('新建项目', 'New project'), () => openProject())
        : btn('btn', t('清除筛选', 'Clear filters'), clearFilters),
    );
    content.append(box);
    chart.className = 'list';
    if (mode === 'timeline') content.firstChild.remove();
  }
  for (const group of groups) {
    content.append(groupHeader(group, s));
    if (collapsed.has(group.p.id)) continue;
    if (!group.items.length) {
      const blank = node(
        'div',
        'empty',
        t(
          '尚未排期。可在这里新建计划，或使用 CLI 导入文档。',
          'No tasks yet. Add one here or import with the CLI.',
        ),
      );
      if (!group.p.archived)
        blank.append(btn('btn', t('新建计划', 'New task'), () => openTask(null, group.p.id)));
      content.append(blank);
    }
    const visible = (it) => day(it.end) >= s.start && day(it.start) <= s.end;
    const inRange = group.items.filter(visible),
      more = group.items.length - inRange.length;
    const canFold = more > 2 && mode === 'timeline' && !search.value && !statusFilter.value;
    const expanded = expandedRanges.has(group.p.id);
    for (const it of canFold && !expanded ? inRange : group.items)
      content.append(placeTask(it, s, lines));
    if (canFold) {
      const text = expanded
        ? t('收起时段外的计划', 'Hide tasks outside period')
        : t('展开时段外的 ', 'Show ') + more + t(' 项计划', ' more outside period');
      const row = node('div', 'line-item folded');
      const toggle = btn('', text, () => {
        if (expanded) expandedRanges.delete(group.p.id);
        else expandedRanges.add(group.p.id);
        draw();
      });
      toggle.setAttribute('aria-expanded', String(expanded));
      row.append(
        toggle,
        btn('', t('查看全部时段 →', 'Fit all dates →'), () => {
          scale = 'all';
          draw();
        }),
      );
      content.append(row);
    }
  }
  chart.replaceChildren(content);
  legend.replaceChildren();
  for (const state of states) {
    const tag = node('span');
    tag.append(node('i', 'dot ' + state), statusText(state));
    legend.append(tag);
  }
  legend.append(
    node('span', '', '◆ ' + t('里程碑', 'Milestone')),
    node('span', 'mini', t('建议排期', 'Suggested dates')),
  );
  if (mode === 'timeline')
    legend.append(
      node(
        'span',
        'tip',
        t('橙线标记今天 · 拖动色条可预览改期', 'Orange marks today · Drag a bar to propose new dates'),
      ),
    );
}
function clearFilters() {
  projectFilter.value = '';
  statusFilter.value = '';
  search.value = '';
  collapsed.clear();
  draw();
}

function field(id, label, value, kind = 'text', max = 0, required = false) {
  const el = node(kind === 'textarea' ? 'textarea' : kind === 'select' ? 'select' : 'input');
  if (el.tagName === 'INPUT') el.type = kind;
  el.id = 'edit-' + id;
  el.name = id;
  el.required = required;
  if (max) el.maxLength = max;
  const wrap = node('label', '', label);
  wrap.append(el);
  fields.append(wrap);
  el.value = value ?? '';
  return el;
}
function pair(a, b) {
  const row = node('div', 'pair');
  row.append(a.parentElement, b.parentElement);
  fields.append(row);
}
function check(id, label, value, wrap = fields) {
  const el = node('input');
  el.type = 'checkbox';
  el.checked = !!value;
  el.id = 'edit-' + id;
  const holder = node('label', 'choice');
  holder.append(el, label);
  wrap.append(holder);
  return el;
}
function hint(text) {
  const p = node('p', 'hint', text);
  fields.append(p);
  return p;
}
function validation(text) {
  byId('validation').hidden = !text;
  byId('validation').textContent = text;
}
function editor(title, saveText, command, removeId) {
  fields.replaceChildren();
  validation('');
  byId('panel-title').textContent = title;
  const actions = byId('panel-actions');
  actions.replaceChildren();
  if (removeId) {
    const remove = btn('danger', t('删除计划', 'Delete'), () => {
      if (!remove.dataset.confirm) {
        remove.dataset.confirm = 'true';
        remove.textContent = t('确认删除', 'Confirm delete');
        validation(
          t(
            '删除后无法撤销。再次点击确认删除。',
            'This cannot be undone. Select Confirm delete to proceed.',
          ),
        );
      } else submit({ op: 'remove_task', id: removeId });
    });
    actions.append(remove);
  }
  if (command) {
    const save = btn('btn solid', saveText, null);
    save.type = 'submit';
    save.id = 'save';
    actions.append(
      btn('btn', t('取消', 'Cancel'), () => panel.close()),
      save,
    );
  }
  form.onsubmit = (e) => {
    e.preventDefault();
    if (!command || pending || !form.reportValidity()) return;
    try {
      submit(command());
    } catch (error) {
      validation(error.message);
    }
  };
}
function show() {
  if (!panel.open) panel.showModal();
  fields.scrollTop = 0;
  fields.querySelector('input:not(:disabled):not([type=checkbox]),textarea')?.focus();
}
function openProject(p) {
  editor(
    p ? t('编辑项目', 'Edit project') : t('新建项目', 'New project'),
    p ? t('保存项目', 'Save project') : t('创建项目', 'Create project'),
    () => {
      const values = {
        name: name.value.trim(),
        repo: repo.value.trim(),
        document: doc.value.trim(),
        summary: summary.value.trim(),
        archived: !!archived?.checked,
      };
      return p
        ? { op: 'update_project', id: p.id, fields: values }
        : { op: 'create_project', fields: values };
    },
  );
  const name = field('name', t('项目名称', 'Project name'), p?.name, 'text', 72, true);
  const repo = field(
    'repo',
    t('GitHub 仓库（选填）', 'GitHub repository (optional)'),
    p?.repo,
    'text',
    301,
  );
  repo.placeholder = 'owner/repository';
  const doc = field(
    'document',
    t('路线图文档（选填）', 'Roadmap link (optional)'),
    p?.document,
    'url',
    500,
  );
  doc.placeholder = 'https://github.com/owner/repo/blob/main/ROADMAP.md';
  if (p?.document) hint('').append(link(t('打开项目文档 ↗', 'Open roadmap ↗'), p.document));
  const summary = field('summary', t('项目说明', 'Summary'), p?.summary, 'textarea', 500);
  const archived = p
    ? check(
        'archived',
        t('归档项目，保留计划并暂停编辑', 'Archive this project and freeze task edits'),
        p.archived,
      )
    : null;
  hint(
    t(
      '项目保存在 Ops。填写仓库后，看板会向 GitHub 查询该仓库的公开 Issue 和 PR。不会更改发布验收规则。',
      'The board requests public issues and PRs from GitHub for the repository you enter. Release checks are configured separately.',
    ),
  );
  show();
}
function parseRefs(raw) {
  if (!raw.trim()) return [];
  const chunks = raw.trim().split(/[,，\s]+/);
  if (chunks.some((s) => !/^#?[1-9]\d{0,8}$/.test(s)))
    throw new Error(
      t(
        '请用逗号分隔仓库编号，例如 #18, #23。',
        'Use repository numbers separated by commas, e.g. #18, #23.',
      ),
    );
  return [...new Set(chunks.map((s) => Number(s.replace('#', ''))))];
}
function openTask(it, projectId, delta = 0, reference = null) {
  const active = board.projects.filter((p) => !p.archived);
  if (!it && !active.length) {
    openProject();
    return;
  }
  const pid = it?.project || projectId || currentProject()?.id || active[0].id;
  const archived = projectById(pid).archived;
  const startDate = it ? day(it.start) + delta : today;
  const endDate = it ? day(it.end) + delta : today + 2;
  const titleText = delta
    ? t('预览改期', 'Review date change')
    : it
      ? t('计划详情', 'Task details') + ' · #' + it.id
      : t('新建计划', 'New task');
  editor(
    titleText,
    it ? t('保存更改', 'Save changes') : t('创建计划', 'Create task'),
    archived
      ? null
      : () => {
          const item = {
            title: title.value.trim(),
            owner: owner.value.trim(),
            start: start.value,
            end: milestone.checked ? start.value : end.value,
            progress: Number(progress.value),
            status: status.value,
            note: note.value.trim(),
            source: source.value.trim(),
            milestone: milestone.checked,
            tentative: tentative.checked,
            github: parseRefs(refs.value),
            depends_on: [...deps.querySelectorAll('input:checked')].map((input) => Number(input.value)),
          };
          return it
            ? { op: 'update_task', id: it.id, item }
            : { op: 'create_task', project: Number(project.value), item };
        },
    archived ? null : it?.id,
  );
  if (delta)
    hint(t('原排期 ', 'Previous dates ') + taskDate(it) + t('。保存后生效。', '. Save to confirm.'));
  const project = field('project', t('所属项目', 'Project'), '', 'select');
  for (const p of it ? [projectById(pid)] : active) option(project, p.id, p.name);
  project.value = pid;
  project.disabled = !!it || !!reference;
  const title = field(
    'title',
    t('计划名称', 'Task name'),
    it?.title || reference?.title?.slice(0, 144),
    'text',
    144,
    true,
  );
  const start = field('start', t('开始日期', 'Start'), iso(startDate), 'date', 0, true);
  const end = field('end', t('结束日期（含当天）', 'End (inclusive)'), iso(endDate), 'date', 0, true);
  start.min = end.min = '2000-01-01';
  start.max = end.max = '2100-12-31';
  pair(start, end);
  const milestone = check('milestone', t('里程碑', 'Milestone'), it?.milestone);
  const tentative = check('tentative', t('建议排期', 'Suggested dates'), it?.tentative ?? !!reference);
  pair(milestone, tentative);
  function alignDates() {
    if (milestone.checked || end.value < start.value) end.value = start.value;
    end.min = start.value;
    end.disabled = milestone.checked;
  }
  milestone.onchange = start.onchange = alignDates;
  alignDates();
  const status = field('status', t('状态', 'Status'), '', 'select');
  for (const state of states) option(status, state, statusText(state));
  status.value = it?.status || 'planned';
  const progress = field(
    'progress',
    t('完成度 (%)', 'Progress (%)'),
    it?.progress || 0,
    'number',
    0,
    true,
  );
  progress.min = 0;
  progress.max = 100;
  pair(status, progress);
  status.onchange = () => {
    if (status.value === 'done') progress.value = 100;
    else if (status.value === 'planned' || Number(progress.value) === 100) progress.value = 0;
  };
  progress.oninput = () => {
    if (Number(progress.value) === 100) status.value = 'done';
    else if (status.value === 'done' || (status.value === 'planned' && Number(progress.value) > 0))
      status.value = 'active';
  };
  const owner = field('owner', t('负责人（选填）', 'Owner (optional)'), it?.owner, 'text', 64);
  const refs = field(
    'github',
    t('关联 Issue / PR 编号', 'Linked Issue / PR numbers'),
    (it?.github || (reference ? [reference.number] : [])).map((n) => '#' + n).join(', '),
    'text',
    460,
  );
  refs.placeholder = '#18, #23';
  const refHint = hint('');
  const deps = node('details', 'dependencies'),
    depLabel = node('summary'),
    depList = node('div');
  deps.append(depLabel, depList);
  fields.append(deps);
  function count() {
    const selected = [...depList.querySelectorAll('input:checked')];
    const conflicts = selected.some((el) => taskIndex.get(Number(el.value)).end >= start.value);
    depLabel.textContent =
      t('前置计划', 'Dependencies') +
      ' · ' +
      selected.length +
      (conflicts ? t('  日期重叠', '  Dates overlap') : '');
    depLabel.classList.toggle('late', conflicts);
  }
  function dependencies() {
    const p = projectById(project.value);
    refs.disabled = !p.repo;
    if (!p.repo) refs.value = '';
    refHint.replaceChildren();
    if (p.repo) {
      refHint.append(p.repo + ' · ');
      refHint.append(
        link(
          t('查看关联看板 ↗', 'Open board ↗'),
          spacePath(it ? '/board#task/' + it.id : '/board#project/' + p.id),
        ),
      );
    } else
      refHint.textContent = t(
        '先在项目中设置 GitHub 仓库。',
        'Set a GitHub repository on this project first.',
      );
    depList.replaceChildren();
    for (const other of board.tasks.filter((a) => a.project === p.id && a.id !== it?.id)) {
      const input = check(
        'dep-' + other.id,
        '#' + other.id + ' ' + other.title,
        it?.depends_on.includes(other.id),
        depList,
      );
      input.value = other.id;
      input.onchange = count;
    }
    deps.hidden = !depList.children.length;
    count();
  }
  project.onchange = () => {
    refs.value = '';
    dependencies();
  };
  start.addEventListener('change', count);
  dependencies();
  const note = field(
    'note',
    t('说明与验收条件', 'Notes and acceptance criteria'),
    it?.note,
    'textarea',
    1400,
  );
  const source = field('source', t('文档出处', 'Source'), it?.source || reference?.url, 'text', 500);
  if (/^https:\/\/github\.com\//.test(source.value))
    hint('').append(link(t('查看原始记录 ↗', 'View source ↗'), source.value));
  if (it)
    hint(
      t('最近修改 ', 'Last edited by ') +
        it.updated_by +
        ' · ' +
        new Date(it.updated_at).toLocaleString(zh ? 'zh-CN' : 'en'),
    );
  if (archived) {
    fields.querySelectorAll('input,textarea,select').forEach((el) => {
      el.disabled = true;
    });
    hint(t('项目已归档。请先在项目设置中恢复。', 'Archived. Restore this project to make changes.'));
  }
  show();
}
function activity() {
  editor(t('变更记录', 'Activity'));
  const labels = {
    project_created: t('新建项目', 'Created project'),
    project_changed: t('编辑项目', 'Updated project'),
    task_created: t('添加计划', 'Added task'),
    task_changed: t('编辑计划', 'Edited task'),
    task_removed: t('删除计划', 'Removed task'),
    tasks_imported: t('批量导入', 'Imported tasks'),
  };
  if (!board.changes.length)
    hint(t('这里会显示最近 100 次修改。', 'Up to 100 recent changes appear here.'));
  for (const item of board.changes) {
    const part = node('div', 'log');
    const stamp = new Date(item.at).toLocaleString(zh ? 'zh-CN' : 'en');
    part.append(
      node('p', 'hint', stamp + ' · ' + item.actor),
      node('b', '', projectById(item.project)?.name + ' / ' + labels[item.action]),
      node('p', '', item.title),
    );
    fields.append(part);
  }
  show();
}
const errors = {
  revision_conflict: [
    '有人已更新工作区。请保留你的修改内容，关闭后刷新再编辑。',
    'A newer revision exists. Copy your edits, close and refresh before editing again.',
  ],
  invalid_title: ['请填写计划名称。', 'Enter a task name.'],
  invalid_project_name: ['请填写项目名称。', 'Enter a project name.'],
  invalid_dependency: ['前置计划无效或超过 32 项。', 'Invalid dependencies. Choose up to 32.'],
  cyclic_dependency: ['前置计划形成循环，请重新选择。', 'Circular dependency. Change the prerequisites.'],
  invalid_dates: [
    '请检查起止日期，单项计划不能超过十年。',
    'Check the dates. Tasks may span up to ten years.',
  ],
  duplicate_project: ['已有同名项目。', 'This name is in use.'],
  duplicate_repo: ['该仓库已关联其他项目。', 'That repository is already linked.'],
  task_has_dependents: ['请先在其他计划中移除此依赖。', 'Remove dependencies on this task first.'],
  invalid_repo: ['仓库格式应为 owner/repository。', 'Use owner/repository for the repository.'],
  invalid_document: [
    '请填写 GitHub 的 Markdown 或文本文档链接，或留空。',
    'Enter a GitHub blob URL for a Markdown or text document, or leave blank.',
  ],
  invalid_github: [
    '请给项目设置仓库，再填写最多 32 个关联编号。',
    'Set a project repository and use up to 32 issue or PR numbers.',
  ],
  repo_has_links: [
    '请先解除已有 Issue / PR 的绑定，再调整项目仓库。',
    'Unlink issues and PRs before switching repositories.',
  ],
  archived: ['请先恢复已归档的项目。', 'Restore the archived project first.'],
};
async function submit(command) {
  if (pending || leaving) return;
  pending = true;
  validation('');
  byId('panel-actions')
    .querySelectorAll('button')
    .forEach((b) => {
      b.disabled = true;
    });
  try {
    const response = await spaceFetch('/api/workspace', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ revision: board.revision, command }),
      signal: AbortSignal.timeout(18000),
    });
    if (response.status === 401) {
      leave('expired');
      return;
    }
    if (!response.ok) {
      const code = (await response.json().catch(() => ({}))).error;
      validation(
        Object.hasOwn(errors, code)
          ? t(...errors[code])
          : t('未保存。请检查字段及服务状态。', 'Could not save. Check the fields and service status.'),
      );
      return;
    }
    const oldNext = board.next_id;
    board = await response.json();
    refreshed = Date.now();
    panel.close();
    warning('');
    render();
    if (command.op === 'create_project') projectFilter.value = oldNext;
    if (command.op === 'create_task' || command.op === 'update_task') {
      const it = taskIndex.get(command.id || oldNext);
      collapsed.delete(it.project);
      search.value = '';
      statusFilter.value = '';
      if (currentProject() && currentProject().id !== it.project) projectFilter.value = it.project;
      if (scale !== 'all' && (day(it.start) >= anchor + Number(scale) || day(it.end) < anchor))
        anchor = monday(day(it.start));
    }
    draw();
    if (['create_task', 'update_task'].includes(command.op))
      document
        .querySelector('[data-task="' + (command.id || oldNext) + '"]')
        ?.scrollIntoView({ block: 'nearest' });
    announce(t('已保存', 'Saved') + ' · r' + board.revision);
  } catch {
    validation(t('连接中断。请刷新确认保存结果。', 'Connection lost. Refresh to verify the result.'));
  } finally {
    pending = false;
    byId('panel-actions')
      .querySelectorAll('button')
      .forEach((b) => {
        b.disabled = false;
      });
  }
}
function deepLink() {
  if (!board || !location.hash || panel.open) return;
  const [key, id, number] = location.hash.slice(1).split('/');
  const item = taskIndex.get(Number(id)),
    project = projectById(id);
  if (key === 'new-project') {
    openProject();
    return;
  }
  if (key === 'task' && item) {
    if (item.project !== currentProject()?.id) projectFilter.value = item.project;
    if (day(item.start) < anchor || day(item.start) >= anchor + Number(scale))
      anchor = monday(day(item.start));
    draw();
    openTask(item);
  }
  if (key === 'project' && project) {
    projectFilter.value = project.id;
    draw();
  }
  if (key === 'new' && project?.repo && !project.archived && /^[1-9]\d{0,8}$/.test(number || '')) {
    openTask(null, project.id, 0, {
      number: Number(number),
      url: 'https://github.com/' + project.repo + '/issues/' + number,
    });
    const titleField = byId('edit-title');
    spaceFetch('/api/board', { cache: 'no-store', signal: AbortSignal.timeout(10000) })
      .then(async (result) => {
        if (!result.ok) return;
        const data = await result.json(),
          source = data.projects.find((p) => p.id === project.id && p.repo === project.repo);
        const ticket = source?.entries[number];
        if (!ticket || !panel.open || titleField !== byId('edit-title') || titleField.value) return;
        titleField.value = ticket.title.slice(0, 144);
        if (ticket.kind === 'pull')
          byId('edit-source').value = 'https://github.com/' + project.repo + '/pull/' + number;
      })
      .catch(() => {
        /* a title is optional until save */
      });
  }
}
async function load() {
  if (reading || pending || panel.open || leaving) return;
  reading = true;
  byId('refresh').disabled = true;
  try {
    const res = await spaceFetch('/api/workspace', { cache: 'no-store', signal: AbortSignal.timeout(15000) });
    if (res.status === 401) {
      leave('expired');
      return;
    }
    if (!res.ok) throw new Error();
    const next = await res.json();
    if (pending || panel.open || leaving) return;
    const initial = !board;
    board = next;
    refreshed = Date.now();
    warning('');
    render();
    if (initial) deepLink();
  } catch {
    if (!leaving) {
      byId('connection').className = 'waiting';
      setText('connection', '未同步', 'Offline');
      warning(
        t('未能刷新工作区，请检查连接后重试。', 'Unable to sync. Check your connection and refresh.'),
      );
    }
  } finally {
    reading = false;
    if (!leaving) byId('refresh').disabled = false;
  }
}
byId('close').onclick = () => {
  if (!pending) panel.close();
};
panel.oncancel = (e) => {
  if (pending) e.preventDefault();
};
panel.onclose = () => {
  if (/^#(task\/|new\/|new-project$)/.test(location.hash))
    history.replaceState(null, '', spacePath('/plans'));
};
byId('history').onclick = activity;
byId('new-project').onclick = () => openProject();
byId('new-task').onclick = () => openTask();
byId('refresh').onclick = load;
for (const b of byId('mode').children)
  b.onclick = () => {
    mode = b.value;
    draw();
  };
for (const b of byId('zoom').children)
  b.onclick = () => {
    scale = b.value;
    draw();
  };
byId('prev').onclick = () => {
  anchor -= Number(scale);
  draw();
};
byId('next').onclick = () => {
  anchor += Number(scale);
  draw();
};
byId('today').onclick = () => selectPeriod(today);
projectFilter.onchange = statusFilter.onchange = () => {
  byId('scroll').scrollTop = 0;
  draw();
};
search.oninput = draw;
window.addEventListener('hashchange', deepLink);
document.addEventListener('visibilitychange', () => {
  if (!document.hidden && Date.now() - refreshed > 30000) load();
});
setInterval(() => {
  if (!document.hidden) load();
}, 90000);
render();
load();
