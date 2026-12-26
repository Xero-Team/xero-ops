'use strict';
const byId = id => document.getElementById(id);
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
try { zh = localStorage.getItem('xero-language') !== 'en'; } catch { /* optional preference */ }
let selected = location.hash.slice(1);
let data;
const t = (a, b) => zh ? a : b;
const stamp = date => new Date(date).toISOString().slice(0,16).replace('T',' ') + ' UTC';
const state = s => ({BLOCKED:'fail',UNVERIFIED:'unknown',PASS:'pass',INFO:'info'}[s] || s);
const badge = s => node('span', 'pill '+state(s), zh ? {
  BLOCKED:'暂缓',UNVERIFIED:'待核',PASS:'通过',INFO:'参考',pass:'通过',fail:'失败',
  unknown:'待核',stale:'已过期',pending:'运行中'
}[s] : s.toUpperCase());
const label = name => !zh ? name : ({
  'ci.yml':'持续集成', 'main-ci':'主分支 CI', 'fuzz.yml':'夜间模糊测试',
  'extended.yml':'每周扩展测试', 'scope-reviewed':'发布范围核对',
  'two-verdicts':'两份独立复核', 'signed-assets-and-notes':'签名与已知限制',
  'save-acl.yml':'原生保存 ACL', 'queue.public':'公开队列', 'http.health':'健康检查',
  'release':'发布条件', 'runtime':'服务状态', 'recovery':'恢复能力', 'context':'参考信息'
}[name] || name);
const explain = s => !zh ? s : s.replace('No release candidate selected','尚未指定候选提交')
  .replace('No matching evidence','没有匹配的记录').replace('Workflow failed','工作流失败')
  .replace('Workflow passed','工作流通过').replace(' skipped',' 项跳过').replace('Run in progress','执行中')
  .replace('Repository missing from public queue','公开队列未列出该仓库')
  .replace('missing ','缺少记录 ').replace('Required job missing or not successful','必需任务缺失或未通过');
const projectStatus = p => {
  const groups = p.groups.filter(g => g.area!=='context');
  if (!groups.length) return 'INFO';
  return groups.some(g => g.status==='BLOCKED') ? 'BLOCKED' :
    groups.some(g => g.status!=='PASS') ? 'UNVERIFIED' : 'PASS';
};
function render() {
  document.documentElement.lang = t('zh-CN','en');
  byId('title').textContent = t('发布验收','Release checks');
  document.title = byId('title').textContent+' · Xero Ops';
  byId('language').textContent = t('EN','中文');
  byId('logout-label').textContent = t('退出登录','Sign out');
  byId('logout').title = byId('logout-label').textContent;
  byId('download').textContent = t('下载报告 ↓','Report ↓');
  byId('footer').textContent = t('只读 · 每两分钟刷新页面数据','Read only · Refreshes every 2 minutes');
  if (!data) return;
  const {report,github_at,refresh_failed,last_good}=data;
  const projects = report.projects;
  const active = projects.find(p => p.name===selected) || projects[0];
  const opened = new Set(Array.from(document.querySelectorAll('details[open]'), el=>el.dataset.key));
  byId('connection').textContent = report.demo ? t('离线演示','Offline demo') : refresh_failed ? t('采集不完整','Partial data') : t('已连接','Connected');
  byId('connection').className = refresh_failed || report.demo ? 'waiting' : '';
  byId('time').textContent = projects.length+t(' 个项目　·　',' projects  ·  ')+(github_at ? 'GitHub ' : '')+stamp(github_at||report.as_of);
  const warn = byId('warning');
  warn.hidden = !refresh_failed && !report.demo;
  warn.textContent=report.demo ? t('当前为离线示例，服务数据为模拟值。','Offline example with simulated services.') :
    t('本轮采集不完整，请核对证据时间。','Collection incomplete. Check the original observation times. ');
  if (refresh_failed && last_good) warn.append(link(t('上次完整采集 ','Last complete collection ')+stamp(last_good),'/api/last-good','link'));
  const nav=byId('projects');
  nav.replaceChildren();
  for (const p of projects) {
    const b=node('button','project');
    b.setAttribute('aria-current',String(active===p));
    b.onclick=()=>{selected=p.name; history.replaceState(null,'','#'+p.name);render();};
    const top=node('div','project-top'), repo=node('div','repo'), parts=p.name.split('/');
    repo.append(node('span','owner',parts.length>1?parts[0]:t('服务','Service')),node('strong','',parts.at(-1)));
    top.append(repo,badge(projectStatus(p)));
    const sub=node('div','sub'), bar=node('div','segments');
    const checks=p.groups.filter(g=>g.area!=='context').flatMap(g=>g.checks);
    const count=checks.filter(c=>c.state==='pass').length;
    sub.append(node('code','',p.head?'main · '+p.head.slice(0,8):p.candidate?.slice(0,8)||t('本地记录','Local checks')),
      node('span','',count+' / '+checks.length+t(' 项通过',' passed')));
    for(const c of checks) {
      const el=node('i',c.state);
      el.title=label(c.source)+' · '+c.state;
      bar.append(el);
    }
    b.append(top,sub,bar);
    nav.append(b);
  }
  const board=byId('board'), head=node('div','body-head');
  board.replaceChildren();
  const repoURL='https://github.com/'+active.name;
  const title=node('h2');
  if (active.name.includes('/')) title.append(link(active.name+' ↗',repoURL));
  else title.textContent=active.name;
  const candidate=active.candidate?t('候选提交 ','Candidate ')+active.candidate.slice(0,8):
    active.groups.some(g=>g.checks.some(c=>c.detail==='No release candidate selected'))?
    t('候选版本未指定','No release candidate selected'):active.head?t('跟踪主分支','Tracking main'):t('服务检查','Service checks');
  head.append(title,node('span','muted',candidate));
  board.append(head);
  for (const g of active.groups) {
    const bar=node('div','group-head');
    bar.append(node('h3','',label(g.area)),node('span','muted',g.checks.length+t(' 项',' checks')));
    board.append(bar);
    for (const c of g.checks) {
      const d=node('details'), row=node('summary','row'), ev=node('div','evidence');
      d.dataset.key=active.name+':'+c.source;
      d.open=opened.has(d.dataset.key);
      row.append(node('span','rule',label(c.source)),badge(c.state),node('span','detail',explain(c.detail)),
        node('span','expand',t('详情','Details')));
      let help=c.evidence.length?t('查看对应的原始运行或核对记录。','Inspect the linked runs or observations.'):
        t('请核对采集状态和所选提交。','Check collection and the selected commit.');
      if (c.detail==='No release candidate selected') help=t('先指定完整候选提交 SHA，再核对该版本的 CI 和人工记录。','Select the full release SHA before evaluating CI and manual receipts.');
      if (c.source==='fuzz.yml' || c.source==='extended.yml') help=t('按 UTC 日历统计连续成功次数，手动运行不计入。','Consecutive scheduled runs only, grouped by UTC date.');
      ev.append(node('p','',c.source+'  ·  '+help));
      for (const r of c.evidence) {
        const e=r.run?link('',repoURL+'/actions/runs/'+r.run,'run'):node('div','run');
        e.append(node('span','',stamp(r.at)),node('span','',r.outcome.toUpperCase()+'  '+(r.sha?.slice(0,8)||'')),
          node('span','',r.run?'#'+r.run+' ↗':r.note));
        ev.append(e);
      }
      d.append(row,ev); board.append(d);
    }
  }
}
let leaving=false;
let expiryTimer;
function leave(reason) {
  if (leaving) return;
  leaving=true;
  data=undefined;
  document.body.replaceChildren();
  location.replace('/login?'+reason+location.hash);
}
async function session() {
  try {
    const response = await fetch('/api/session',{cache:'no-store',signal:AbortSignal.timeout(11000)});
    if (response.status===401) { leave('expired'); return; }
    if (!response.ok || leaving) return;
    const info = await response.json();
    if (leaving) return;
    byId('user-name').textContent=info.username;
    clearTimeout(expiryTimer);
    expiryTimer=setTimeout(()=>leave('expired'),(info.expires_in+1)*1000);
  } catch { /* The report request shows connection errors. */ }
}
byId('logout').onclick=async()=>{
  const button=byId('logout');
  if (button.disabled) return;
  button.disabled=true;
  try {
    const result=await fetch('/api/logout',{method:'POST',cache:'no-store',signal:AbortSignal.timeout(11000)});
    if (!result.ok) throw new Error();
    try { localStorage.setItem('xero-sign-out',String(Date.now())); } catch { /* optional */ }
    leave('signed_out');
  } catch {
    if (leaving) return;
    byId('warning').hidden=false;
    byId('warning').textContent=t('未能退出登录，请检查连接后重试。','Could not sign out. Check your connection and try again.');
    button.disabled=false;
  }
};
window.addEventListener('storage',event=>{if (event.key==='xero-sign-out') leave('signed_out');});
window.addEventListener('pageshow',event=>{if (event.persisted) location.reload();});
window.addEventListener('pagehide',()=>{document.body.hidden=true;});
document.addEventListener('visibilitychange',()=>{if (!document.hidden && !leaving) session();});
async function load() {
  try {
    const res = await fetch('/api/report',{cache:'no-store',signal:AbortSignal.timeout(20000)});
    if (leaving) return;
    if (res.status===401) {leave('expired');return;}
    if (res.status===503) {
      const pending=await res.json();
      if (leaving) return;
      byId('connection').textContent=pending.refresh_failed?t('采集失败','Collection failed'):t('首次采集中…','Collecting…');
      byId('connection').className='waiting';
      byId('time').textContent=t('等待 GitHub 数据，稍后自动更新。','Waiting for GitHub. Retrying automatically.');
      return;
    }
    if (!res.ok) throw new Error();
    const next=await res.json();
    if (leaving) return;
    data=next;
    render();
  } catch {
    if (leaving) return;
    byId('connection').textContent=t('连接中断','Disconnected');
    byId('connection').className='waiting';
    byId('warning').hidden=false;
    byId('warning').textContent=t('无法刷新，保留上次读取的结果。','Could not refresh. Last results retained.');
  } finally {
    if (!leaving) setTimeout(load,data?120000:7000);
  }
}
byId('language').onclick=()=>{
  zh=!zh;
  try { localStorage.setItem('xero-language',zh?'zh':'en'); } catch { /* optional */ }
  render();
};
session();
render();
load();
