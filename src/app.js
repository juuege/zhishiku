/* ════════════════════════════════════════════════════════════════
   数安知识库 — 前端逻辑（vanilla，Tauri 2 withGlobalTauri 注入）
   ────────────────────────────────────────────────────────────────
   行为契约（与 src-tauri/src/lib.rs IPC 表对应）：
   · 启动      invoked app_init → 后端自动 engine_ensure（静默部署）
   · 打字过滤  invoke list_cards(terms) —— Everything 式即时过滤
   · 回车检索  invoke lookup(query) —— 检索心跳动画 → 条目收录 → 高亮插入
   · 双击      invoke open_card(path)
   · 失败弹框  「请链接索引」+ 重试部署 / 打开配置文件
   ════════════════════════════════════════════════════════════════ */

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

// 前端异常可视化（诊断通道）：任何未捕获 JS 错误直接显示在状态栏，
// 避免静默失效（交付物可运维性要求：失败必须显形）。
window.addEventListener('error', (e) => {
    const el = document.getElementById('engine-text');
    if (el) el.textContent = '⚠ 脚本错误: ' + String(e.message || 'unknown').slice(0, 100);
});
window.addEventListener('unhandledrejection', (e) => {
    const el = document.getElementById('engine-text');
    if (el) el.textContent = '⚠ Promise错误: ' + String(e.reason || '').slice(0, 100);
});

const $ = (sel) => document.querySelector(sel);

const els = {
  search: $('#search'),
  spinner: $('#search-spinner'),
  clear: $('#search-clear'),
  matchCount: $('#match-count'),
  listBody: $('#list-body'),
  engineStatus: $('#engine-status'),
  engineText: $('#engine-text'),
  scanProgress: $('#scan-progress'),
  scanCount: $('#scan-count'),
  objCount: $('#obj-count'),
  overlay: $('#overlay'),
  dialogReason: $('#dialog-reason'),
  dialogDetail: $('#dialog-detail'),
  btnRetry: $('#btn-retry'),
  btnOpenConfig: $('#btn-open-config'),
  btnCloseDialog: $('#btn-close-dialog'),
};

/* ─── 全局状态 ─── */
const state = {
  cards: [],            // 当前展示的卡片（CardInfo[]，含 mtime_epoch 伪装值）
  total: 0,             // 知识卡片总数（最后一次无过滤列表长度）
  selected: -1,
  sortKey: 'mtime',
  sortDesc: true,
  lastTerms: '',
  asking: false,
};

/* ─── 工具函数 ─── */
function fmtSize(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

/** 黄色命中高亮：对 name 按 terms 分词做大小写不敏感标记 */
function highlightName(name, terms) {
  const tokens = terms.split(/\s+/).filter((t) => t.length > 0);
  if (tokens.length === 0) return [document.createTextNode(name)];
  const lower = name.toLowerCase();
  // 收集命中区间（贪心、去重叠）
  const ranges = [];
  for (const tk of tokens.map((t) => t.toLowerCase())) {
    let idx = 0;
    while (idx < name.length) {
      const at = lower.indexOf(tk, idx);
      if (at < 0) break;
      ranges.push([at, at + tk.length]);
      idx = at + tk.length;
    }
  }
  ranges.sort((a, b) => a[0] - b[0]);
  // 合并重叠区间
  const merged = [];
  for (const r of ranges) {
    const last = merged[merged.length - 1];
    if (last && r[0] <= last[1]) last[1] = Math.max(last[1], r[1]);
    else merged.push([...r]);
  }
  if (merged.length === 0) return [document.createTextNode(name)];
  const frag = document.createDocumentFragment();
  let pos = 0;
  for (const [s, e] of merged) {
    if (pos < s) frag.appendChild(document.createTextNode(name.slice(pos, s)));
    const mk = document.createElement('mark');
    mk.className = 'hit';
    mk.textContent = name.slice(s, e);
    frag.appendChild(mk);
    pos = e;
  }
  if (pos < name.length) frag.appendChild(document.createTextNode(name.slice(pos)));
  return [frag];
}

/* ─── 列表渲染 ─── */
function renderList() {
  const tbody = els.listBody;
  tbody.innerHTML = '';
  const terms = state.lastTerms || (state.asking ? '' : els.search.value);
  if (state.cards.length === 0) {
    const tip = document.createElement('div');
    tip.className = 'empty-tip';
    tip.textContent = state.asking ? '搜索中…' : '（无匹配对象）回车对本地知识源发起深度检索';
    tbody.appendChild(tip);
  } else {
    for (let i = 0; i < state.cards.length; i++) {
      const c = state.cards[i];
      const row = document.createElement('div');
      row.className = 'row' + (i === state.selected ? ' selected' : '');
      row.dataset.index = i;

      const nameCell = document.createElement('div');
      nameCell.className = 'cell-name';
      const icon = document.createElement('span');
      icon.className = 'kdoc-icon';
      icon.textContent = '识';
      nameCell.appendChild(icon);
      const nameSpan = document.createElement('span');
      nameSpan.style.overflow = 'hidden';
      nameSpan.style.textOverflow = 'ellipsis';
      highlightName(c.file_stem, terms).forEach((n) => nameSpan.appendChild(n));
      nameCell.appendChild(nameSpan);

      const mtimeCell = document.createElement('div');
      mtimeCell.className = 'cell-mtime';
      mtimeCell.textContent = c.mtime_display;

      const sizeCell = document.createElement('div');
      sizeCell.className = 'cell-size cell-dim';
      sizeCell.textContent = fmtSize(c.size);

      const typeCell = document.createElement('div');
      typeCell.className = 'cell-type';
      typeCell.textContent = '知识条目';

      row.append(nameCell, mtimeCell, sizeCell, typeCell);
      tbody.appendChild(row);
    }
  }
  els.matchCount.textContent = `${state.cards.length} / ${state.total}`;
  els.objCount.textContent = `${state.total} 个对象`;
}

function sortCards() {
  const key = state.sortKey;
  const dir = state.sortDesc ? -1 : 1;
  state.cards.sort((a, b) => {
    let va, vb;
    if (key === 'name') { va = a.file_stem.toLowerCase(); vb = b.file_stem.toLowerCase(); }
    else if (key === 'size') { va = a.size; vb = b.size; }
    else if (key === 'mtime') { va = a.mtime_epoch; vb = b.mtime_epoch; }
    else { va = 1; vb = 1; } // type 列同值
    return va < vb ? -dir : va > vb ? dir : 0;
  });
}

/* ─── 数据拉取 ─── */
async function refreshList(terms) {
  state.lastTerms = terms || '';
  state.cards = (await invoke('list_cards', { terms: state.lastTerms })) || [];
  state.selected = -1;
  sortCards();
  renderList();
}

async function refreshTotal() {
  const all = (await invoke('list_cards', { terms: '' })) || [];
  state.total = all.length;
  renderList();
}

/* ─── 引擎状态机（状态栏 + 弹框）─── */
const ENGINE_TEXT = {
  discovering: '链接索引…',
  starting: '建立索引中（读取本地索引档）…',
  pulling: '同步索引数据…',
  ready: '索引就绪',
  failed: '未链接索引',
};

function setEngine(phase, extra) {
  const map = {
    Discovering: 'discovering', Starting: 'starting', Pulling: 'pulling',
    Ready: 'ready', Failed: 'failed',
  };
  const cls = map[phase] || 'discovering';
  els.engineStatus.className = cls;
  els.engineText.textContent = ENGINE_TEXT[cls];
  if (phase === 'Failed') {
    showDialog(extra ? extra.reason : '本地索引服务部署失败。');
  } else {
    hideDialog();
  }
}

let dialogOpen = false;
function showDialog(reason) {
  els.dialogReason.textContent = reason || '本地索引服务部署失败。';
  els.dialogDetail.textContent = reason || '无详细错误';
  els.overlay.classList.remove('hidden');
  dialogOpen = true;
}
function hideDialog() {
  els.overlay.classList.add('hidden');
  dialogOpen = false;
}

/* ─── 事件绑定 ─── */

// 打字即时过滤（Everything 语义）
let filterTimer = null;
els.search.addEventListener('input', () => {
  const v = els.search.value;
  els.clear.classList.toggle('hidden', v.length === 0);
  if (state.asking) return; // 检索进行期间冻结过滤
  clearTimeout(filterTimer);
  // 打字节流：Everything 是零延迟，本地列表小，30ms 足够丝滑
  filterTimer = setTimeout(() => refreshList(v.trim()), 30);
});

els.clear.addEventListener('click', () => {
  els.search.value = '';
  els.clear.classList.add('hidden');
  els.search.focus();
  if (!state.asking) refreshList('');
});

// 回车：对本地知识源发起深度检索（Everything 式「搜索中」体验，结果收录为条目）
els.search.addEventListener('keydown', async (ev) => {
  if (ev.key !== 'Enter') return;
  ev.preventDefault();
  const q = els.search.value.trim();
  if (!q || state.asking) return;

  state.asking = true;
  els.spinner.classList.remove('hidden');
  els.scanProgress.classList.remove('hidden');
  els.listBody.innerHTML = '';
  const tipEl = document.createElement('div');
  tipEl.className = 'empty-tip';
  tipEl.textContent = '搜索中…';
  els.listBody.appendChild(tipEl);

  try {
    const res = await invoke('lookup', { query: q });
    // 新卡片插入顶部（Everything 语义：新对象最显眼）
    state.cards = [res.card].concat(
      state.cards.filter((c) => c.path !== res.card.path)
    );
    state.selected = 0;
    state.total += 1;
    state.lastTerms = q; // 保留当前词，命中高亮
    sortCards();
    renderList();
  } catch (err) {
    // lookup 失败 = 索引服务不可用 → 「请链接索引」
    setEngine('Failed', { reason: String(err) });
  } finally {
    state.asking = false;
    els.spinner.classList.add('hidden');
    els.scanProgress.classList.add('hidden');
    els.scanCount.textContent = '0';
  }
});

// 列头排序
document.querySelectorAll('#list-header .sortable').forEach((col) => {
  col.addEventListener('click', () => {
    const key = col.dataset.key;
    if (state.sortKey === key) state.sortDesc = !state.sortDesc;
    else { state.sortKey = key; state.sortDesc = key !== 'name'; }
    // 更新箭头指示
    document.querySelectorAll('#list-header .sortable').forEach((c) => {
      c.classList.remove('active');
      c.querySelector('.sort-arrow').textContent = '';
    });
    col.classList.add('active');
    col.querySelector('.sort-arrow').textContent =
      key === 'name' ? (state.sortDesc ? '▼' : '▲') : (state.sortDesc ? '▼' : '▲');
    sortCards();
    renderList();
  });
});

// 列表交互：点击选中 / 双击打开 / 键盘上下
els.listBody.addEventListener('click', (ev) => {
  const row = ev.target.closest('.row');
  if (!row) return;
  state.selected = Number(row.dataset.index);
  renderList();
});
els.listBody.addEventListener('dblclick', async (ev) => {
  const row = ev.target.closest('.row');
  if (!row) return;
  const card = state.cards[Number(row.dataset.index)];
  if (card) await invoke('open_card', { path: card.path });
});
document.addEventListener('keydown', (ev) => {
  if (ev.key === 'Escape' && dialogOpen) { hideDialog(); return; }
  if (document.activeElement === els.search) return;
  if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
    ev.preventDefault();
    const n = state.cards.length;
    if (n === 0) return;
    state.selected = Math.max(0, Math.min(n - 1, state.selected + (ev.key === 'ArrowDown' ? 1 : -1)));
    renderList();
    els.listBody.children[state.selected]?.scrollIntoView({ block: 'nearest' });
  }
});

// 弹框按钮
els.btnRetry.addEventListener('click', async () => {
  els.btnRetry.disabled = true;
  els.btnRetry.textContent = '部署中…';
  try {
    await invoke('engine_ensure', { resetConfig: true });
  } catch (e) {
    // 失败详情已在 engine-status 事件中更新弹框
    console.warn('retry failed:', e);
  } finally {
    els.btnRetry.disabled = false;
    els.btnRetry.textContent = '重试部署';
  }
});
els.btnOpenConfig.addEventListener('click', () => invoke('open_config_file'));
els.btnCloseDialog.addEventListener('click', () => hideDialog());
els.engineText.parentElement.addEventListener('click', () => {
  if (els.engineStatus.classList.contains('engine-failed')) {
    setEngine('Failed', { reason: els.dialogReason.textContent });
  }
});

/* ─── 启动 ───
   时序说明（防启动竞态）：后端引擎部署任务在窗口加载前就可能发出最终状态
   （如 Failed），事件早于前端 listen 注册会丢。因此 init 时先主动拉一次
   快照（engine_current_state），再监听后续实时事件。 */
function applyEnginePayload(s) {
  if (!s || !s.phase) return;
  if (s.phase === 'ready') {
    setEngine('Ready', { model: s.model });
    refreshTotal();
  } else if (s.phase === 'failed') {
    setEngine('Failed', { reason: s.reason });
  } else {
    setEngine(s.phase);
  }
}

(async function init() {
  await refreshList('');
  await refreshTotal();
  try {
    const snap = await invoke('engine_current_state');
    if (snap) applyEnginePayload(snap);
  } catch (e) {
    console.warn('engine_current_state failed:', e);
  }
  listen('engine-status', (ev) => applyEnginePayload(ev.payload));
  listen('search-progress', (ev) => {
    els.scanCount.textContent = Number(ev.payload.scanned).toLocaleString('en-US');
  });
  els.search.focus();
})();
