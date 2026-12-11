'use strict';
const $ = id => document.getElementById(id);
let token = '';
let revision = null;
let instance = null;
let nativePicker = false;
let pickerPending = false;
let panel = 'process';
let dirty = false;
let selectedLog = null;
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
  try { sessionStorage.removeItem('pm-token'); } catch {}
  busy = false;
  clearTimeout(timer);
  $('token').value = '';
  $('processes').replaceChildren();
  $('edit-processes').replaceChildren(); $('diagnostic-log').textContent=''; revision=null; dirty=false; selectedLog=null; showPanel('process');
  $('login').hidden = false;
  $('dashboard').hidden = true;
  $('logout').hidden = true;
  $('connection').textContent = 'Not connected';
}
async function request(path, method = 'GET', body, signal = AbortSignal.timeout(8000)) {
  const response = await fetch(path, {method, headers:{Authorization:'Bearer ' + token, ...(body ? {'Content-Type':'application/json'} : {})}, body: body ? JSON.stringify(body) : undefined, cache:'no-store', credentials:'omit', signal});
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
  const focused=document.activeElement?.dataset;
  const focusKey=focused?.controlKey;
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
      b.dataset.controlKey=p.id+':'+action;
      b.addEventListener('click', () => act(p.id, action));
      controls.append(b);
    }
    for (const [action,label,handler] of [['edit','Edit',()=>settings(false,p.id)],['logs','Logs',()=>diagnostics(p.id)]]) {
      const b=el('button',label); b.dataset.controlKey=p.id+':'+action; b.addEventListener('click',handler); controls.append(b);
    }
    row.append(info,controls);
    return row;
  });
  $('processes').replaceChildren(...(rows.length ? rows : [el('p','No applications yet. Click Add application to get started.','muted')]));
  if(focusKey)Array.from($('processes').querySelectorAll('[data-control-key]')).find(b=>b.dataset.controlKey===focusKey)?.focus({preventScroll:true});
}
async function refresh(g = generation) {
  if (!token || busy || g !== generation) return;
  try {
    const data = await request('/api/processes');
    if (g !== generation || busy) return;
    render(data);
    $('connection').textContent = 'Connected';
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
  $('processes').querySelectorAll('button').forEach(b => b.disabled = true);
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
  try { sessionStorage.setItem('pm-token', token); } catch {}
  $('token').value = '';
  generation++;
  refresh(); request('/api/settings').then(s=>{$('quit').hidden=!s.can_quit;}).catch(()=>{});
});
$('logout').addEventListener('click', () => { lock(); message(''); });

function showPanel(name) {
  if(pickerPending)return false;
  if(panel==='settings' && name!=='settings' && dirty && !confirm('Discard unsaved settings?'))return false;
  if(name!=='settings') dirty=false;
  panel = name;
  for (const p of ['process','settings','diagnostics']) {
    $(p+'-panel').hidden = p !== name;
    $('show-'+(p === 'process' ? 'processes' : p)).classList.toggle('selected', p === name);
  }
  return true;
}
function field(parent, label, value, type='text') {
  const wrapper = el('label',label,'field');
  const input = el('input');
  input.type=type;
  if(type==='checkbox') input.checked=!!value; else input.value=value??'';
  wrapper.append(input); parent.append(wrapper); return input;
}
function unquote(s){return s.length>=2 && s.startsWith('"') && s.endsWith('"') ? s.slice(1,-1) : s;}
function addEditor(p={id:crypto.randomUUID(),name:'',program:'',cwd:'',args:[],autostart:false,autorestart:false}) {
  const item=el('fieldset',undefined,'edit-item');
  item.dataset.id=p.id;
  item.append(el('legend',p.name||'New application'));
  const name=field(item,'Display name',p.name); name.dataset.key='name'; name.required=true;
  const program=field(item,'Executable or batch file (absolute path)',p.program); program.dataset.key='program'; program.required=true;
  const cwd=field(item,'Working directory',p.cwd); cwd.dataset.key='cwd'; cwd.required=true;
  // Update suggestions on program input, not on blur into the working-directory
  // field; otherwise focus and typing can race with the automatic value.
  let suggestedCwd=null;
  program.addEventListener('input',()=>{
    const path=unquote(program.value.trim());
    const end=Math.max(path.lastIndexOf('\\'),path.lastIndexOf('/'));
    if(end>1 && (!cwd.value || cwd.value===suggestedCwd)){
      suggestedCwd=/^[A-Za-z]:[\\/]/.test(path)&&end===2?path.slice(0,3):path.slice(0,end);cwd.value=suggestedCwd;
    }
  });
  program.addEventListener('change',()=>{program.value=unquote(program.value.trim());});
  cwd.addEventListener('input',()=>{suggestedCwd=null;});
  if(nativePicker){
    function browse(label, kind, input){
      const button=el('button',label);button.type='button';button.dataset.picker='1';
      input.parentElement.append(button);
      button.onclick=async()=>{
        if(pickerPending)return;
        pickerPending=true;
        const controls=Array.from($('settings-form').querySelectorAll('input,button'));
        const previous=controls.map(n=>n.disabled);
        controls.forEach(n=>n.disabled=true);
        const epoch=generation;
        try{
          const result=await request('/api/picker/'+kind,'POST',undefined,new AbortController().signal);
          if(epoch===generation && item.isConnected && result.path!==null){
            input.value=result.path;input.dispatchEvent(new Event('input',{bubbles:true}));
          }
        }catch(e){if(epoch===generation)message(e.message);}
        finally{
          pickerPending=false;
          controls.forEach((n,i)=>n.disabled=previous[i]);
          if(button.isConnected)button.focus();
        }
      };
    }
    browse('Browse application…','file',program);
    browse('Browse folder…','folder',cwd);
  }
  const args=el('div',undefined,'arguments'); args.append(el('p','Arguments (EXE only; one field per argument)','muted'));
  function arg(value='') {
    const row=el('div',undefined,'arg-row'); const input=el('input'); input.value=value; input.dataset.arg='1'; input.setAttribute('aria-label','Argument');
    const remove=el('button','Remove'); remove.type='button'; remove.addEventListener('click',()=>row.remove());
    row.append(input,remove); args.insertBefore(row,add);
  }
  const add=el('button','+ Argument'); add.type='button'; add.addEventListener('click',()=>arg()); args.append(add);
  for(const a of p.args) arg(a);
  item.append(args);
  field(item,'Start when monitor starts',p.autostart,'checkbox').dataset.key='autostart';
  field(item,'Restart after exit',p.autorestart,'checkbox').dataset.key='autorestart';
  const remove=el('button','Remove application'); remove.type='button'; remove.addEventListener('click',()=>item.remove()); item.append(remove);
  $('edit-processes').append(item); return name;
}
function renderStartup(s) {
  $('startup-status').textContent = s.state === 'enabled' ? 'Registered with Windows' :
    s.state === 'stale' ? 'Outdated or unrecognized registration. Apply to repair or remove it.' : 'Not registered';
  $('startup-enabled').checked = s.state === 'enabled';
  $('startup-enabled').disabled = !s.can_enable && s.state !== 'enabled' && s.state !== 'stale';
  $('startup-dashboard').checked = s.open_dashboard;
  $('startup-dashboard').disabled = !$('startup-enabled').checked;
}
async function loadStartup() {
  $('startup-status').textContent='Reading Windows registration…';
  $('startup-save').disabled=true;
  try { renderStartup(await request('/api/startup')); $('startup-save').disabled=false; }
  catch(e) { $('startup-status').textContent=e.message; }
}
$('startup-enabled').onchange=()=>{
  $('startup-dashboard').disabled=!$('startup-enabled').checked;
  if(!$('startup-enabled').checked)$('startup-dashboard').checked=false;
};
$('startup-save').onclick=async()=>{
  $('startup-save').disabled=true;
  const enabled=$('startup-enabled').checked, open_dashboard=$('startup-dashboard').checked;
  try { renderStartup(await request('/api/startup','PUT',{enabled,open_dashboard})); message('Windows login startup updated.'); }
  catch(e) { message(e.message); await loadStartup(); }
  finally { $('startup-save').disabled=false; }
};
async function loadSettings() {
  const s=await request('/api/settings'); revision=s.revision; instance=s.instance; nativePicker=s.desktop;
  $('startup-settings').hidden=!s.desktop;
  if(s.desktop) await loadStartup();
  $('port').value=s.port; $('debug').checked=s.debug; $('config-location').textContent='Configuration: '+s.config_path;
  $('log-location').textContent=s.log_path; $('quit').hidden=!s.can_quit;
  $('edit-processes').replaceChildren(); for(const p of s.process) addEditor(p);
  $('port').min=s.can_quit?'0':'1';
  $('port-status').textContent='Active endpoint: http://127.0.0.1:'+s.active_port+' · '+(s.port===0?'Automatic port':s.port===s.active_port?'Fixed port':'Preferred port '+s.port+' unavailable at startup; using an automatic port for this session.');
  dirty=false;
}
async function settings(add=false,id=null) {
  if(panel==='settings'){if(add){addEditor().focus();dirty=true;}return;}
  try{await loadSettings(); showPanel('settings'); if(add){addEditor().focus();dirty=true;}else if(id){Array.from($('edit-processes').children).find(x=>x.dataset.id===id)?.querySelector('input')?.focus();}}catch(e){message(e.message);}
}
$('show-processes').onclick=()=>showPanel('process');
$('show-settings').onclick=()=>settings();
$('add-process').onclick=()=>settings(true);
$('append-process').onclick=()=>{addEditor().focus();dirty=true;};
$('settings-form').addEventListener('input',()=>{dirty=true;});
$('settings-form').addEventListener('click',e=>{if(e.target.type==='button' && !e.target.dataset.picker && !['reload-settings'].includes(e.target.id))dirty=true;});
$('reload-settings').onclick=async()=>{if(!confirm('Discard unsaved changes?'))return;try{await loadSettings();message('Settings reloaded.');}catch(e){message(e.message);}};
$('settings-form').onsubmit=async e=>{
  e.preventDefault();
  if(pickerPending)return;
  const process=Array.from($('edit-processes').children,item=>{
    const value={id:item.dataset.id,args:Array.from(item.querySelectorAll('[data-arg]'),x=>x.value)};
    for(const input of item.querySelectorAll('[data-key]')) value[input.dataset.key]=input.type==='checkbox'?input.checked: (['program','cwd'].includes(input.dataset.key)?unquote(input.value.trim()):input.value.trim());
    return value;
  });
  const button=e.submitter; if(button)button.disabled=true;
  try{
    const s=await request('/api/settings','PUT',{instance,revision,port:Number($('port').value),debug:$('debug').checked,process});
    instance=s.instance;revision=s.revision;dirty=false;message('Settings saved. Port, autostart and verbose diagnostics changes apply on the next monitor start.');showPanel('process');await refresh();
  }catch(e){message(e.message);}finally{if(button)button.disabled=false;}
};
async function diagnostics(id=null){
  if(panel==='settings' && dirty && !confirm('Discard unsaved settings?'))return;
  try {
    const s=await request('/api/settings');
    const entry=id?s.process.find(p=>p.id===id):null;
    if(id&&!entry)throw new Error('Application no longer exists.');
    const log=await request(id?'/api/processes/'+encodeURIComponent(id)+'/log':'/api/diagnostics');
    selectedLog=id; dirty=false;
    $('log-title').textContent=entry?entry.name+' — application log':'Diagnostics';
    $('log-location').textContent=entry?s.log_path.replace(/monitor\.log$/,'logs\\process-'+id+'.log'):s.log_path;
    $('diagnostic-log').textContent=log;
    showPanel('diagnostics');
  }catch(e){message(e.message);}
}
$('show-diagnostics').onclick=()=>diagnostics();$('monitor-log').onclick=()=>diagnostics();$('refresh-log').onclick=()=>diagnostics(selectedLog);
$('quit').onclick=async()=>{if(!confirm('Exit Process Monitor and stop all managed applications?'))return;
  try{await request('/api/quit','POST');lock();message('Shutdown requested. Process Monitor will stop its managed applications and exit.');}catch(e){message(e.message);}
};
window.addEventListener('beforeunload',event=>{if(dirty||pickerPending){event.preventDefault();event.returnValue='';}});
const initialView=new URLSearchParams(location.search).get('view');
const fragment=location.hash.slice(1);
if(/^[0-9a-f]{64}$/i.test(fragment)){
  token=fragment;history.replaceState(null,'',location.pathname);try { sessionStorage.setItem('pm-token',token); } catch {}
}else{try { token=sessionStorage.getItem('pm-token')||''; } catch {}}
if(token){refresh();request('/api/settings').then(s=>{$('quit').hidden=!s.can_quit;if(initialView==='settings')return settings();if(initialView==='diagnostics')return diagnostics();}).catch(()=>{});}
