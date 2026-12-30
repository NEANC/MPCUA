import { createHash } from 'node:crypto';
import { clients } from './review-candidate.mjs';

const botId = 41898282;
const ownerId = 30574631;
const ignore = '忽略本版';
const actions = [ignore, '本版 · 按文件名', ...clients.flatMap(c => ['本版 · ' + c, '跟踪 · ' + c])];
const marker = /^<!-- mpcua-v1 ([\w.-]+\/[\w.-]+) (v[\w.-]+) ([a-f0-9]{64}) -->/;

/** 只在纯文本段显示外部数据，避免提及其他用户或改变 Markdown 结构。 */
function display(value) {
  return String(value).replace(/[^\w\p{L} .+/-]/gu, '_');
}

/** 摘要绑定全部待确认字段。审批时由重新查询的证据重建整份待办。 */
export function ticket(c) {
  const hash = createHash('sha256').update(JSON.stringify(c)).digest('hex');
  const url = 'https://github.com/' + c.repo;
  const lines = [
    '<!-- mpcua-v1 ' + c.repo + ' ' + c.tag + ' ' + hash + ' -->',
    '项目 `' + display(c.project) + '` · RID `' + display(c.rid) + '` · [查看发行版](' + url + '/releases/tag/' + c.tag + ')',
    '', '**Windows x64 整包**', '',
    ...c.assets.map(a => '- `' + display(a.name) + '` · ' + (a.client ?? '待确认') + '  \n  `' + a.digest + '`'),
    '', '上版客户端为 ' + (c.previous ?? '未知') + '。本次' + (c.mirror ? '同步更新镜像和附件规则。' : '仅更新 GitHub 附件规则。'),
    '', '**核对打包证据**', '',
    ...[c.interface, ...Object.keys(c.files)].map(p => '- [' + display(p) + '](' + url + '/blob/' + c.oid + '/' + p + ')'),
    '', '**仓库所有者可在右侧 Labels 选择一个标签**', '',
    '- ' + c.clients.map(v => '`本版 · ' + v + '`').join('、') + '，只确认此版本。',
    ...(c.trackable ? ['- ' + c.clients.map(v => '`跟踪 · ' + v + '`').join('、') + '，发布本版后另建长期策略 PR，合并后生效。'] : []),
    '- `忽略本版`，保留当前规则。暂不处理可直接保留待办。',
  ];
  return { title: '[兼容] ' + c.repo + ' ' + c.tag + ' · 确认客户端', body: lines.join('\n') };
}

/** 只允许固定仓库的个人所有者首次触发，登录名用于 API 查询，数字 ID 用于认定身份。 */
export function requireOwner(api, event, attempt) {
  const { sender, repository } = event;
  if (attempt !== '1' || repository?.id !== 1512075552 || repository.full_name !== 'NEANC/MPCUA'
    || repository.owner.id !== ownerId || sender?.id !== ownerId || sender.type !== 'User'
    || sender.login !== repository.owner.login) throw new Error('仅允许仓库所有者首次执行');
  const access = api('GET', 'collaborators/' + encodeURIComponent(sender.login) + '/permission');
  if (access.user?.id !== ownerId || access.permission !== 'admin') throw new Error('未能核实所有者权限');
}

/** 只信任实际打标签事件，再检查线上待办和这次点击是否仍然一致。 */
export function authorize(api, event, attempt) {
  requireOwner(api, event, attempt);
  const { issue, label } = event;
  const match = marker.exec(issue.body);
  if (event.action !== 'labeled' || issue.user.id !== botId || issue.state !== 'open' || !match
    || !actions.includes(label.name)) throw new Error('无效的兼容待办或处理标签');
  const live = api('GET', 'issues/' + issue.number);
  const decisions = live.labels.filter(l => actions.includes(l.name));
  if (live.id !== issue.id || live.user.id !== botId || live.state !== 'open'
    || live.updated_at !== issue.updated_at || live.body !== issue.body || live.title !== issue.title
    || decisions.length !== 1 || decisions[0].id !== label.id || decisions[0].name !== label.name) {
    throw new Error('待办已变更，请移除处理标签后重新选择一项');
  }
  const history = events(api, issue.number);
  const last = history.filter(e => e.label?.name === label.name && ['labeled', 'unlabeled'].includes(e.event))
    .sort((a, b) => b.id - a.id)[0];
  if (completed(history) || last?.event !== 'labeled' || last.actor?.id !== ownerId || !last.id) {
    throw new Error('待办已处理或最新贴标事件不属于所有者');
  }
  return { repo: match[1], tag: match[2], client: label.name.split(' · ')[1] ?? null,
    track: label.name.startsWith('跟踪'), labelEvent: last.id };
}

/** 不从 Issue 读取规则值。新旧证据或允许的客户端不一致时保持待办打开。 */
export function checkTicket(issue, candidate, client) {
  if (!candidate) throw new Error('已无可确认的候选版本');
  const expected = ticket(candidate);
  if (issue.title !== expected.title || issue.body.replaceAll('\r\n', '\n') !== expected.body
    || (client && !candidate.clients.includes(client))) throw new Error('打包证据已变化或所选客户端冲突，请重新核实');
}

/** 分页读取仓库内的标签和机器人创建的事项，避免只检查最近一页。 */
function* list(api, path) {
  for (let page = 1; ; page++) {
    const items = api('GET', path + 'per_page=100&page=' + page);
    yield* items;
    if (items.length < 100) return;
  }
}

/** 标签本身只有定义 ID，时间线中的事件 ID 才对应具体一次操作。 */
function events(api, number) {
  return Array.from(list(api, 'issues/' + number + '/events?'));
}

/** 机器人办结的版本保持终态，即使之后被手动重开。 */
function completed(history) {
  return history.some(e => e.event === 'closed' && e.actor?.id === botId);
}

/** 已有决定或尚待确认的版本均不允许被下一次自动扫描越过。 */
export function loadTickets(api) {
  const tickets = new Map();
  for (const issue of list(api, 'issues?state=all&creator=github-actions%5Bbot%5D&')) {
    const match = marker.exec(issue.body);
    if (!match || issue.user.id !== botId || issue.pull_request) continue;
    const key = match[1] + '@' + match[2];
    if (!tickets.has(key)) tickets.set(key, issue);
  }
  return tickets;
}

/** 已经存在的标签由维护者管理，只补齐缺少的处理入口。 */
function ensureLabels(api) {
  const known = new Set(Array.from(list(api, 'labels?'), l => l.name));
  for (const name of actions) {
    if (!known.has(name)) api('POST', 'labels', {
      name, color: name === ignore ? '6e7781' : name.startsWith('跟踪') ? '8250df' : '0969da',
    });
  }
}

/** 只更新变化的证据，每轮限制新建数量，避免首次接入时集中发送通知。 */
export function syncTickets(api, tickets, reviews) {
  let created = 0;
  for (const candidate of reviews) {
    const current = tickets.get(candidate.repo + '@' + candidate.tag);
    const next = ticket(candidate);
    if (!current) {
      if (created >= 3) continue;
      if (!created) ensureLabels(api);
      api('POST', 'issues', next);
      created++;
      continue;
    }
    const path = 'issues/' + current.number;
    if (current.state === 'closed' && current.state_reason === 'not_planned') {
      const closer = current.closed_by ?? api('GET', path).closed_by;
      if (closer?.id === botId) continue;
    }
    if (current.state === 'open' && current.title === next.title && current.body.replaceAll('\r\n', '\n') === next.body) continue;
    if (completed(events(api, current.number))) continue;
    for (const label of current.labels.filter(l => actions.includes(l.name))) {
      api('DELETE', path + '/labels/' + encodeURIComponent(label.name));
    }
    api('PATCH', path, { ...next, state: 'open' });
  }
}

/** 先回填结果，避免失败时留下已关闭但无处理说明的待办。 */
export function closeTicket(api, number, body, skipped) {
  api('POST', 'issues/' + number + '/comments', { body });
  api('PATCH', 'issues/' + number, { state: 'closed', state_reason: skipped ? 'not_planned' : 'completed' });
}
