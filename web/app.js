'use strict';
const $ = id => document.getElementById(id);
const phases = {running:'Running', stopped:'Stopped', stopping:'Stopping', restart_wait:'Restart scheduled', exited:'Exited', failed:'Failed', unknown:'Unknown'};
let token='', panel='process', base=null, editorId=null, selectedLog=null;
let generalDirty=false, editorDirty=false, startupDirty=false, startupAvailable=false;
let busy=false, generation=0, timer, refreshing=false, pickerPending=false, closing=false;
const dirty=()=>generalDirty||editorDirty||startupDirty;
const el=(tag,text,cls)=>{const n=document.createElement(tag);if(text!==undefined)n.textContent=text;if(cls)n.className=cls;return n;};
function notice(text,kind='info'){
  $('message').textContent=text;$('message').dataset.kind=kind;$('message').hidden=!text;
}
function remember(value){
  token=value;try{if(value)sessionStorage.setItem('pm-token',value);else sessionStorage.removeItem('pm-token');}catch{}
}
class HttpError extends Error{constructor(status,text){super(text||'HTTP '+status);this.status=status;}}
async function request(path,method='GET',body,signal=AbortSignal.timeout(8000),credential=token){
  const res=await fetch(path,{method,headers:{Authorization:'Bearer '+credential,...(body===undefined?{}:{'Content-Type':'application/json'})},body:body===undefined?undefined:JSON.stringify(body),cache:'no-store',credentials:'omit',signal});
  if(!res.ok)throw new HttpError(res.status,res.status===401?'Access expired or invalid. Reconnect to retain your draft.':await res.text());
  return res.json();
}
function connected(){
  $('connection').textContent='Connected';$('login').hidden=true;$('dashboard').hidden=false;$('logout').hidden=false;
}
function disconnected(error){
  $('connection').textContent='Disconnected';
  if(error?.status===401){remember('');$('login').hidden=false;}
  $('processes').replaceChildren(el('p','Status unavailable. Reconnect or wait for the monitor.','empty'));
  for(const id of ['running','total','attention'])$(id).textContent='—';
}
function schedule(){
  clearTimeout(timer);
  if(token&&!busy&&!closing)timer=setTimeout(refresh,2000);
}
function reportDraft(){
  $('editor-draft').textContent=editorDirty?'Unsaved application changes':'No unsaved changes';
  $('general-draft').textContent=generalDirty?'Unsaved preferences':'No unsaved changes';
  $('startup-draft').textContent=startupDirty?'Unapplied registration':'No unapplied changes';
}
function mayLeave(){return !dirty()||confirm('Discard unsaved changes?');}
function clearDraft(){
  base=null;editorId=null;generalDirty=editorDirty=startupDirty=false;
  $('edit-processes').replaceChildren();reportDraft();
}
function showPanel(name){
  panel=name;
  history.replaceState(null,'',location.pathname+(['settings','service','diagnostics','about'].includes(name)?'?view='+name:''));
  for(const p of ['process','editor','settings','service','diagnostics','about'])$(p+'-panel').hidden=p!==name;
  for(const [id,p] of [['show-processes','process'],['show-settings','settings'],['show-service','service'],['show-diagnostics','diagnostics'],['show-about','about']]){
    if(p===name||(name==='editor'&&p==='process'))$(id).setAttribute('aria-current','page');else $(id).removeAttribute('aria-current');
  }
}
function canQuit(s){$('quit').hidden=!s.can_quit;}
// One user operation owns the view and all mutable controls at a time.
// Polling is read-only and generation-fenced; old replies cannot restore stale UI.
// Failed navigation or a failed save never clears the existing draft.
async function exclusive(label,work){
  if(busy||closing)return;
  busy=true;generation++;clearTimeout(timer);
  const focus=document.activeElement;
  $('dashboard').inert=true;$('login').inert=true;$('logout').disabled=true;
  $('operation').textContent=label;$('operation').hidden=false;
  try{await work();}
  catch(e){if(e.status===401)disconnected(e);notice(e.message||String(e),'error');}
  finally{
    busy=false;$('dashboard').inert=false;$('login').inert=false;$('logout').disabled=false;
    $('operation').hidden=true;
    reportDraft();
    if(focus?.isConnected&&focus.getClientRects().length)focus.focus({preventScroll:true});
    else if(!closing){const heading=$(panel+'-panel').querySelector('h2');heading.tabIndex=-1;heading.focus({preventScroll:true});}
    if(!closing)refresh();
  }
}
function uptime(s){return s==null?'—':Math.floor(s/3600)+'h '+Math.floor(s%3600/60)+'m '+s%60+'s';}
function render(items){
  $('running').textContent=items.filter(p=>p.phase==='running').length;
  $('total').textContent=items.length;
  $('attention').textContent=items.filter(p=>['failed','unknown','restart_wait'].includes(p.phase)).length;
  const focusKey=document.activeElement?.dataset.controlKey;
  const rows=items.map(p=>{
    const row=el('article',undefined,'process'),info=el('div',undefined,'info'),title=el('div',undefined,'process-title'),controls=el('div',undefined,'controls');
    title.append(el('h3',p.name),el('span',phases[p.phase]||p.phase,'phase '+p.phase));
    info.append(title,el('p','Root PID: '+(p.root_pid??'—')+' · Tree: '+(p.active_processes??'—')+' · Uptime: '+uptime(p.uptime_seconds),'muted'),
      el('p','Last root exit: '+(p.last_exit??'—')+' · Auto-restart: '+(p.autorestart?'On ('+p.retries+'/5)':'Off'),'muted'));
    if(p.error)info.append(el('p',p.error,'error'));
    function button(action,label,handler,disabled=false,cls=''){
      const b=el('button',label,cls);b.dataset.controlKey=p.id+':'+action;b.disabled=disabled;b.onclick=handler;
      if(disabled&&['edit','remove'].includes(action))b.title='Stop this application and cancel queued restarts first';
      controls.append(b);
    }
    button('start','Start',()=>act(p.id,'start'),['running','stopping','unknown'].includes(p.phase),'primary');
    button('stop','Stop',()=>act(p.id,'stop'),['stopped','exited'].includes(p.phase));
    button('restart','Restart',()=>act(p.id,'restart'));
    button('edit','Edit',()=>openEditor(p.id),!p.editable);
    button('remove','Remove',()=>removeApplication(p.id),!p.editable,'danger');
    button('logs','Logs',()=>diagnostics(p.id));
    row.append(info,controls);return row;
  });
  if(!rows.length){const empty=el('div',undefined,'empty');empty.append(el('h3','No applications yet'),el('p','Choose Add application to configure your first background application.','muted'));rows.push(empty);}
  $('processes').replaceChildren(...rows);
  if(focusKey&&!busy)Array.from($('processes').querySelectorAll('[data-control-key]')).find(b=>b.dataset.controlKey===focusKey)?.focus({preventScroll:true});
}
async function refresh(){
  if(!token||busy||closing)return;
  if(refreshing){schedule();return;}
  const epoch=generation;refreshing=true;
  try{
    const rows=await request('/api/processes');
    const logStatus=await request('/api/diagnostics/status');
    if(epoch!==generation||busy||closing)return;
    render(rows);connected();
    $('log-warning').hidden=logStatus.lost_writes===0;
    $('log-warning').textContent=logStatus.lost_writes?('Some monitor diagnostic writes failed ('+logStatus.lost_writes+'). Check disk access and free space. Process supervision can continue.'):'';
  }catch(e){if(epoch===generation&&!busy&&!closing){disconnected(e);notice(e.message,'error');}}
  finally{refreshing=false;schedule();}
}
async function connect(value,initial=null){
  await exclusive('Connecting…',async()=>{
    const s=await request('/api/settings','GET',undefined,undefined,value);
    const rows=await request('/api/processes','GET',undefined,undefined,value);
    remember(value);canQuit(s);render(rows);connected();
    notice('Connected.');
    if(['settings','service','diagnostics','about'].includes(initial))await loadView(initial);
  });
}
$('login-form').onsubmit=e=>{e.preventDefault();const value=$('token').value.trim();$('token').value='';connect(value);};
$('logout').onclick=()=>{
  if(busy||!mayLeave())return;
  generation++;clearTimeout(timer);remember('');clearDraft();showPanel('process');
  $('processes').replaceChildren();$('diagnostic-log').textContent='';$('log-warning').hidden=true;
  $('login').hidden=false;$('dashboard').hidden=true;$('logout').hidden=true;$('connection').textContent='Not connected';notice('');
};
function unquote(s){return s.length>=2&&s.startsWith('"')&&s.endsWith('"')?s.slice(1,-1):s;}
function parentDirectory(s){
  const path=unquote(s.trim()),end=Math.max(path.lastIndexOf('\\'),path.lastIndexOf('/'));
  if(end<2)return '';
  if(/^[A-Za-z]:[\\/]/.test(path)&&end===2)return path.slice(0,3);
  return path.slice(0,end);
}
function field(parent,label,key,value,kind=null){
  const id='edit-'+key,input=el('input');input.id=id;input.dataset.key=key;
  if(kind==='checkbox'){
    input.type='checkbox';input.checked=!!value;
    const wrapper=el('label',undefined,'check');wrapper.htmlFor=id;wrapper.append(input,document.createTextNode(label));parent.append(wrapper);return input;
  }
  input.value=value??'';input.required=true;
  const title=el('label',label);title.htmlFor=id;
  const row=el('div',undefined,'input-row');row.append(input);parent.append(title,row);
  return input;
}
function addEditor(p){
  const item=el('fieldset',undefined,'edit-item');item.dataset.id=p.id;
  const name=field(item,'Display name','name',p.name);
  const program=field(item,'Executable or batch file','program',p.program);
  const cwd=field(item,'Working directory','cwd',p.cwd);
  let suggested=parentDirectory(p.program||'');
  if(cwd.value!==suggested)suggested=null;
  program.oninput=()=>{
    if(!cwd.value||cwd.value===suggested){const next=parentDirectory(program.value);if(next){cwd.value=next;suggested=next;}}
  };
  program.onchange=()=>{program.value=unquote(program.value.trim());};
  cwd.oninput=()=>{suggested=null;};
  if(base.desktop){
    for(const [label,kind,input] of [['Browse application…','file',program],['Browse folder…','folder',cwd]]){
      const b=el('button',label);b.type='button';input.parentElement.append(b);
      b.onclick=()=>exclusive('Waiting for the native Windows selection dialog…',async()=>{
        pickerPending=true;
        try{
          const result=await request('/api/picker/'+kind,'POST',undefined,new AbortController().signal);
          if(result.path!==null){input.value=result.path;input.dispatchEvent(new Event('input',{bubbles:true}));}
        }finally{pickerPending=false;}
      });
    }
  }
  const args=el('div',undefined,'arguments');args.append(el('p','Arguments — one field per argument (EXE only)','muted'));
  const add=el('button','+ Argument');add.type='button';
  function arg(value=''){
    const row=el('div',undefined,'arg-row'),input=el('input'),remove=el('button','Remove');
    input.value=value;input.dataset.arg='1';input.setAttribute('aria-label','Argument');remove.type='button';
    remove.onclick=()=>{row.remove();editorDirty=true;reportDraft();};
    row.append(input,remove);args.insertBefore(row,add);
    return input;
  }
  args.append(add);for(const value of p.args)arg(value);
  add.onclick=()=>{arg().focus();editorDirty=true;reportDraft();};
  item.append(args);
  field(item,'Start when monitor starts','autostart',p.autostart,'checkbox');
  field(item,'Restart automatically after exit','autorestart',p.autorestart,'checkbox');
  const batchNotice=el('p','Batch files cannot receive arguments directly. Remove all arguments or use an EXE.','muted note');item.append(batchNotice);
  const updateBatch=()=>{batchNotice.hidden=!/\.(bat|cmd)$/i.test(unquote(program.value.trim()));};
  program.addEventListener('input',updateBatch);updateBatch();
  $('edit-processes').replaceChildren(item);return name;
}
function renderEditor(s,id){
  const p=id?s.process.find(p=>p.id===id):{id:crypto.randomUUID(),name:'',program:'',cwd:'',args:[],autostart:false,autorestart:false};
  if(!p)throw new Error('Application no longer exists. Your draft was not discarded.');
  clearDraft();base=s;editorId=id;canQuit(s);addEditor(p);
  $('editor-heading').textContent=id?'Edit application':'Add application';showPanel('editor');
}
function readEditor(){
  const item=$('edit-processes').firstElementChild;
  const value={id:item.dataset.id,args:Array.from(item.querySelectorAll('[data-arg]'),x=>x.value)};
  for(const input of item.querySelectorAll('[data-key]'))value[input.dataset.key]=input.type==='checkbox'?input.checked:unquote(input.value.trim());
  if(/\.(bat|cmd)$/i.test(value.program)&&value.args.length)throw new Error('Batch files require an empty argument list.');
  return value;
}
const payload=(s,process=s.process,port=s.port,debug=s.debug)=>({instance:s.instance,revision:s.revision,port,debug,process});
async function openEditor(id=null){
  if(busy||!mayLeave())return;
  await exclusive('Loading application…',async()=>{
    const s=await request('/api/settings');
    renderEditor(s,id);notice('');
  });
}
$('editor-form').oninput=()=>{editorDirty=true;reportDraft();};
$('editor-form').onsubmit=e=>{
  e.preventDefault();
  exclusive('Saving application…',async()=>{
    const edited=readEditor(),process=base.process.slice();
    if(editorId){const i=process.findIndex(p=>p.id===editorId);if(i<0)throw new Error('Application no longer exists.');process[i]=edited;}else process.push(edited);
    await request('/api/settings','PUT',payload(base,process));
    clearDraft();showPanel('process');notice('Application saved. It will remain stopped until started.','success');
  });
};
$('reload-editor').onclick=()=>{
  if(busy||!mayLeave())return;
  exclusive('Reloading application…',async()=>{const s=await request('/api/settings');renderEditor(s,editorId);notice('Application reloaded.');});
};
$('cancel-editor').onclick=()=>navigate('process');
$('add-process').onclick=()=>openEditor();
async function removeApplication(id){
  if(busy)return;
  await exclusive('Checking application…',async()=>{
    const s=await request('/api/settings'),p=s.process.find(p=>p.id===id);
    if(!p)throw new Error('Application no longer exists.');
    if(!confirm('Remove '+p.name+' from Process Monitor? Its files will not be deleted.'))return;
    await request('/api/settings','PUT',payload(s,s.process.filter(p=>p.id!==id)));
    notice('Application removed.','success');
  });
}
async function act(id,action){
  if(busy)return;
  if(action!=='start'&&!confirm((action==='stop'?'Stop':'Restart')+' this application and forcibly terminate its current process tree?'))return;
  await exclusive('Sending '+action+' request…',async()=>{
    await request('/api/processes/'+encodeURIComponent(id)+'/'+action,'POST');notice('Request accepted. See current process status.');
  });
}
function renderStartup(s){
  startupAvailable=true;$('startup-controls').disabled=false;
  $('startup-status').textContent=s.state==='enabled'?'Registered with Windows':s.state==='stale'?'Outdated or unrecognized registration. Apply to repair or remove it.':'Not registered';
  $('startup-enabled').checked=s.state==='enabled';
  $('startup-enabled').disabled=!s.can_enable&&s.state!=='enabled'&&s.state!=='stale';
  $('startup-dashboard').checked=s.open_dashboard;$('startup-dashboard').disabled=!$('startup-enabled').checked;
  startupDirty=false;
}
function renderGeneral(s,startup,error){
  clearDraft();base=s;canQuit(s);
  $('port').value=s.port;$('port').min=s.can_quit?'0':'1';$('debug').checked=s.debug;
  $('config-location').textContent=s.config_path;
  portStatus(s);
  $('startup-settings').hidden=!s.desktop;
  if(s.desktop){
    if(startup)renderStartup(startup);
    else{startupAvailable=false;$('startup-controls').disabled=true;$('startup-status').textContent=error||'Registration unavailable.';}
  }
  showPanel('settings');
}
function portStatus(s){
  $('port-status').textContent='Active endpoint: http://127.0.0.1:'+s.active_port+' · '+(s.port===0?'Automatic port':s.port===s.active_port?'Fixed port':'Preferred port '+s.port+' unavailable at startup or not yet applied.');
}
$('settings-form').oninput=()=>{generalDirty=true;reportDraft();};
$('settings-form').onsubmit=e=>{
  e.preventDefault();
  exclusive('Saving preferences…',async()=>{
    const s=await request('/api/settings','PUT',payload(base,base.process,Number($('port').value),$('debug').checked));
    base=s;generalDirty=false;portStatus(s);notice('Settings saved. Port and diagnostic level apply after restart.','success');
  });
};
$('startup-enabled').onchange=()=>{
  $('startup-dashboard').disabled=!$('startup-enabled').checked;
  if(!$('startup-enabled').checked)$('startup-dashboard').checked=false;
};
$('startup-form').oninput=()=>{startupDirty=true;reportDraft();};
$('startup-form').onsubmit=e=>{
  e.preventDefault();if(!startupAvailable)return;
  exclusive('Updating Windows registration…',async()=>{
    const enabled=$('startup-enabled').checked,open_dashboard=$('startup-dashboard').checked;
    try{renderStartup(await request('/api/startup','PUT',{enabled,open_dashboard}));notice('Windows login registration updated.','success');}
    catch(e){
      // Report observed OS state, but retain the unapplied user choice.
      try{const actual=await request('/api/startup');$('startup-status').textContent='Actual registration: '+actual.state+(actual.open_dashboard?' (open dashboard)':'');}catch{}
      throw e;
    }
  });
};
const serviceStates={not_installed:'Not installed',stopped:'Stopped',running:'Running',start_pending:'Starting',stop_pending:'Stopping',paused:'Paused',other:'Other SCM state',unavailable:'Unavailable'};
function renderService(v,desktop){
  $('service-state').textContent=serviceStates[v.state]||v.state;
  $('service-detail').textContent=v.detail||(!desktop?'Native administration is available only in the interactive desktop monitor.':'Read directly from Windows Service Control Manager.');
  $('service-account').textContent='Account: '+(v.account||'—');
  $('service-start-type').textContent='Startup: '+(v.start_type||'—');
  $('service-image').textContent='Protected image: '+(v.image_path||'Unavailable');
  $('service-config').textContent='Protected configuration: '+(v.config_path||'Unavailable');
  $('service-setup').hidden=!desktop||v.state!=='not_installed';
  $('service-source').textContent=v.source_trusted?'The running EXE is in an administrator-protected location. Setup will create or reuse the verified protected service copy.':'To prevent elevation from a writable download directory, close this monitor and place the trusted EXE in a folder owned and writable only by Administrators/SYSTEM (for example Program Files), then run that copy. No service will be installed from the current location.';
  $('service-controls').hidden=!desktop||!v.owned;
  for(const button of document.querySelectorAll('[data-service]')){
    const action=button.dataset.service;
    button.disabled=action.startsWith('install-')?!v.source_trusted:
      ['start_pending','stop_pending','unavailable','other'].includes(v.state)||
      (action==='start'&&v.state!=='stopped')||(action==='stop'&&v.state!=='running')||
      (action==='automatic'&&v.start_type==='automatic')||(action==='manual'&&v.start_type==='manual');
  }
}
async function loadService(){
  const s=await request('/api/settings'),v=await request('/api/service');
  clearDraft();canQuit(s);renderService(v,s.desktop);showPanel('service');
}
for(const button of document.querySelectorAll('[data-service]')){
  button.onclick=()=>exclusive('Waiting for native Windows service consent…',async()=>{
    try{
      const result=await request('/api/service/'+button.dataset.service,'POST',undefined,new AbortController().signal);
      await loadService();notice(result.completed?'Native operation completed. Actual SCM state refreshed.':'Native operation cancelled. Actual SCM state refreshed.',result.completed?'success':'info');
    }catch(e){try{await loadService();}catch{}throw e;}
  });
}
async function loadView(name,id=null){
  if(name==='process'){clearDraft();showPanel(name);return;}
  if(name==='service'){await loadService();return;}
  const s=await request('/api/settings');
  if(name==='settings'){
    let startup=null,error=null;
    if(s.desktop){try{startup=await request('/api/startup');}catch(e){error=e.message;}}
    renderGeneral(s,startup,error);
  }else if(name==='about'){
    const info=await request('/api/about');
    clearDraft();canQuit(s);
    $('about-version').textContent='Version '+info.version;
    $('about-license').textContent=info.license;
    $('about-dependencies').textContent=info.dependencies;
    showPanel('about');
  }else if(name==='diagnostics'){
    const entry=id?s.process.find(p=>p.id===id):null;
    if(id&&!entry)throw new Error('Application no longer exists.');
    const log=await request(id?'/api/processes/'+encodeURIComponent(id)+'/log':'/api/diagnostics');
    clearDraft();selectedLog=id;canQuit(s);
    $('log-title').textContent=entry?entry.name+' — application log':'Diagnostics';
    $('log-location').textContent=entry?s.log_path.replace(/monitor\.log$/,'logs\\process-'+id+'.log'):s.log_path;
    $('open-data').hidden=!s.desktop;
    $('diagnostic-log').textContent=log;showPanel('diagnostics');
  }
}
async function navigate(name,id=null,force=false){
  if(busy||(!force&&panel===name&&name!=='diagnostics')||!mayLeave())return;
  await exclusive('Loading '+name+'…',async()=>{await loadView(name,id);notice('');});
}
function diagnostics(id=null){return navigate('diagnostics',id,true);}
$('show-processes').onclick=()=>navigate('process');$('show-settings').onclick=()=>navigate('settings');
$('reload-settings').onclick=()=>navigate('settings',null,true);
$('show-service').onclick=()=>navigate('service');$('refresh-service').onclick=()=>navigate('service',null,true);
$('show-about').onclick=()=>navigate('about');
$('show-diagnostics').onclick=()=>diagnostics();$('monitor-log').onclick=()=>diagnostics();$('refresh-log').onclick=()=>diagnostics(selectedLog);
$('open-data').onclick=()=>exclusive('Opening monitor data folder…',async()=>{await request('/api/diagnostics/open-data','POST');notice('Data folder opened.','success');});
$('copy-log').onclick=()=>exclusive('Copying log…',async()=>{await navigator.clipboard.writeText($('diagnostic-log').textContent);notice('Log copied.','success');});
$('quit').onclick=()=>{
  if(busy||!confirm('Exit Process Monitor and stop all managed applications?'+(dirty()?' Unsaved changes will be discarded.':'')))return;
  exclusive('Requesting shutdown…',async()=>{
    await request('/api/quit','POST');closing=true;clearDraft();remember('');$('dashboard').hidden=true;$('logout').hidden=true;$('login').hidden=true;
    $('connection').textContent='Shutdown requested';notice('Shutdown requested. Process Monitor will stop its managed applications and exit. Open the EXE again to reconnect.');
  });
};
window.addEventListener('beforeunload',event=>{if(dirty()||busy||pickerPending){event.preventDefault();event.returnValue='';}});
const initialView=new URLSearchParams(location.search).get('view'),fragment=location.hash.slice(1);
if(location.hash||location.search)history.replaceState(null,'',location.pathname+(['settings','service','diagnostics','about'].includes(initialView)?'?view='+initialView:''));
let credential=/^[0-9a-f]{64}$/i.test(fragment)?fragment:'';
if(!credential){try{credential=sessionStorage.getItem('pm-token')||'';}catch{}}
if(credential)connect(credential,initialView);
