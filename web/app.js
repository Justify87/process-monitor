'use strict';
const $ = id => document.getElementById(id);
let token = '';
let generation = 0;
let busy = false;
let timer;
const phases = {running:'Running', stopped:'Stopped', stopping:'Stopping', restart_wait:'Restart scheduled', exited:'Exited', failed:'Failed', unknown:'Unknown'};

function message(text) {
  $('message').textContent = text;
  $('message').hidden = !text;
}
function lock() {
  generation++;
  token = '';
  busy = false;
  clearTimeout(timer);
  $('token').value = '';
  $('processes').replaceChildren();
  $('login').hidden = false;
  $('dashboard').hidden = true;
  $('logout').hidden = true;
  $('connection').textContent = 'Not connected';
}
async function request(path, method = 'GET') {
  const response = await fetch(path, {method, headers:{Authorization:'Bearer ' + token}, cache:'no-store', credentials:'omit', signal:AbortSignal.timeout(8000)});
  if (response.status === 401) throw new Error('Invalid token');
  if (!response.ok) throw new Error((await response.text()) || 'HTTP ' + response.status);
  return response.json();
}
function el(tag, text, cls) {
  const n = document.createElement(tag);
  if (text !== undefined) n.textContent = text;
  if (cls) n.className = cls;
  return n;
}
function uptime(seconds) {
  if (seconds == null) return '—';
  return Math.floor(seconds/3600) + 'h ' + Math.floor(seconds%3600/60) + 'm ' + seconds%60 + 's';
}
function render(items) {
  $('running').textContent = items.filter(p => p.phase === 'running').length;
  $('total').textContent = items.length;
  $('attention').textContent = items.filter(p => ['failed','unknown','restart_wait'].includes(p.phase)).length;
  const rows = items.map(p => {
    const row = el('article', undefined, 'process');
    const info = el('div', undefined, 'info');
    const h = el('h3', p.name);
    const status = el('span', phases[p.phase] || p.phase, 'phase ' + p.phase);
    const title = el('div', undefined, 'process-title');
    title.append(h,status);
    info.append(title, el('p', 'Root PID: ' + (p.root_pid ?? '—') + ' · Tree: ' + (p.active_processes ?? '—') + ' · Uptime: ' + uptime(p.uptime_seconds), 'muted'),
      el('p', 'Last root exit: ' + (p.last_exit ?? '—') + ' · Auto-restart: ' + (p.autorestart ? 'On (' + p.retries + '/5)' : 'Off'), 'muted'));
    if (p.error) info.append(el('p', p.error, 'error'));
    const controls = el('div', undefined, 'controls');
    for (const [action,label] of [['start','Start'],['stop','Stop'],['restart','Restart']]) {
      const b = el('button',label);
      b.disabled = busy || (action === 'start' && ['running','stopping','unknown'].includes(p.phase)) ||
        (action === 'stop' && ['stopped','exited'].includes(p.phase));
      b.addEventListener('click', () => act(p.id, action));
      controls.append(b);
    }
    row.append(info,controls);
    return row;
  });
  $('processes').replaceChildren(...(rows.length ? rows : [el('p','No processes configured. Edit config.toml and restart the monitor.','muted')]));
}
async function refresh(g = generation) {
  if (!token || busy || g !== generation) return;
  try {
    const data = await request('/api/processes');
    if (g !== generation || busy) return;
    render(data);
    $('connection').textContent = 'Connected';
    message('');
    $('login').hidden = true;
    $('dashboard').hidden = false;
    $('logout').hidden = false;
  } catch(e) {
    if (g !== generation) return;
    $('connection').textContent = 'Disconnected';
    if (e.message === 'Invalid token') { lock(); message(e.message); return; }
    $('processes').replaceChildren(el('p','Status unavailable; no stale status shown.','muted'));
    for (const id of ['running','total','attention']) $(id).textContent = '—';
    message(e.message);
  } finally {
    if (g === generation && token && !busy) { clearTimeout(timer); timer = setTimeout(() => refresh(g), 2000); }
  }
}
async function act(id, action) {
  if (busy) return;
  const g = ++generation;
  busy = true;
  clearTimeout(timer);
  document.querySelectorAll('.controls button').forEach(b => b.disabled = true);
  let error;
  try { await request('/api/processes/' + encodeURIComponent(id) + '/' + action, 'POST'); }
  catch(e) { error = e.message; }
  finally {
    if (g === generation) {
      busy = false;
      await refresh(g);
      if (g === generation && error) message(error);
    }
  }
}
$('login-form').addEventListener('submit', e => {
  e.preventDefault();
  clearTimeout(timer);
  token = $('token').value.trim();
  $('token').value = '';
  generation++;
  refresh();
});
$('logout').addEventListener('click', () => { lock(); message(''); });
