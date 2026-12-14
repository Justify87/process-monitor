'use strict';
const $ = id => document.getElementById(id);
// Presentation only: preference is browser-local, independent of supervisor settings/auth.
const theme=$('theme'),themeKey='pm-theme';
let themeValue='system';
try{const saved=localStorage.getItem(themeKey);if(['light','dark','system'].includes(saved))themeValue=saved;}catch{}
function applyTheme(value){
  if(!['light','dark','system'].includes(value))value='system';
  theme.value=value;
  if(value==='system')delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme=value;
}
applyTheme(themeValue);
theme.addEventListener('change',()=>{applyTheme(theme.value);try{localStorage.setItem(themeKey,theme.value);}catch{}});
// Fixed original SVG geometry; no user-controlled markup enters this map.
const glyphs={
  apps:'<rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/>',
  settings:'<path d="M3 6h4m4 0h10M3 12h10m4 0h4M3 18h3m4 0h11"/><circle cx="9" cy="6" r="2"/><circle cx="15" cy="12" r="2"/><circle cx="8" cy="18" r="2"/>',
  service:'<rect x="3" y="3" width="18" height="8" rx="2"/><rect x="3" y="13" width="18" height="8" rx="2"/><path d="M7 7h.1M7 17h.1M11 7h6M11 17h6"/>',
  chevron:'<path d="m9 6 6 6-6 6"/>',
  logs:'<path d="M6 3h8l4 4v14H6zM14 3v5h4M9 12h6M9 16h6"/>',
  info:'<circle cx="12" cy="12" r="9"/><path d="M12 11v5M12 8h.1"/>',
  start:'<path d="m8 5 12 7-12 7z"/>',
  stop:'<rect x="6" y="6" width="12" height="12" rx="2"/>',
  restart:'<path d="M20 11a8 8 0 1 0-2 6M20 4v7h-7"/>',
  edit:'<path d="m14 5 5 5M4 20l5-1 12-12-5-5L4 14z"/>',
  remove:'<path d="M4 6h16M9 6V3h6v3M6 6l1 15h10l1-15M10 10v7m4-7v7"/>',
  add:'<path d="M12 5v14M5 12h14"/>',
  folder:'<path d="M3 6h7l2 3h9v12H3z"/>',
  copy:'<rect x="8" y="8" width="12" height="12" rx="2"/><path d="M16 5V4H4v12h1"/>',
  lock:'<rect x="5" y="10" width="14" height="11" rx="2"/><path d="M8 10V7a4 4 0 0 1 8 0v3"/>',
  exit:'<path d="M11 4H4v16h7M9 12h12m-5-5 5 5-5 5"/>',
  back:'<path d="m10 5-7 7 7 7M3 12h18"/>',
  check:'<path d="m5 12 4 4L19 6"/>',
  wait:'<circle cx="12" cy="12" r="9"/><path d="M12 6v6l4 2"/>',
  alert:'<circle cx="12" cy="12" r="9"/><path d="M12 7v6M12 16h.1"/>',
  unknown:'<circle cx="12" cy="12" r="9"/><path d="M9 9a3 3 0 1 1 4 3l-1 1v1m0 3h.1"/>',
  exited:'<path d="M5 12h14"/>'
};
function icon(name){
  const node=document.createElementNS('http://www.w3.org/2000/svg','svg');
  node.setAttribute('viewBox','0 0 24 24');node.setAttribute('class','icon');
  node.setAttribute('aria-hidden','true');node.setAttribute('focusable','false');
  node.setAttribute('fill','none');node.setAttribute('stroke','currentColor');
  node.setAttribute('stroke-width','1.8');node.setAttribute('stroke-linecap','round');node.setAttribute('stroke-linejoin','round');
  node.innerHTML=glyphs[name];return node;
}
function withIcon(node,name){node.prepend(icon(name));return node;}
const phaseIcons={starting:'wait',running:'check',stopped:'stop',stopping:'wait',restart_wait:'wait',exited:'exited',failed:'alert',unknown:'unknown'};
for(const [id,name] of Object.entries({'show-processes':'apps','show-settings':'settings','show-service':'service','show-diagnostics':'logs','show-about':'info','quit':'exit','logout':'lock','add-process':'add','cancel-editor':'back','reload-editor':'restart','reload-settings':'restart','refresh-service':'restart','monitor-log':'logs','refresh-log':'restart','copy-log':'copy','open-data':'folder'}))withIcon($(id),name);
for(const button of document.querySelectorAll('[data-service]')){
  const name={start:'start',stop:'stop',automatic:'settings',manual:'settings',remove:'remove','install-local':'add','install-dedicated':'add'}[button.dataset.service];
  if(name)withIcon(button,name);
}
function connection(text,state){$('connection').textContent=text;$('connection').dataset.state=state;}
const phases = {starting:'Starting',running:'Running', stopped:'Stopped', stopping:'Stopping', restart_wait:'Restart scheduled', exited:'Exited', failed:'Failed', unknown:'Unknown'};
let token='', panel='process', base=null, editorId=null, selectedHistory=null;
const applicationRows=new Map();
let generalDirty=false, editorDirty=false, startupDirty=false, startupAvailable=false;
let busy=false, generation=0, timer, refreshing=false, pickerPending=false, closing=false;
const dirty=()=>generalDirty||editorDirty||startupDirty;
const el=(tag,text,cls)=>{const n=document.createElement(tag);if(text!==undefined)n.textContent=text;if(cls)n.className=cls;return n;};
function notice(text,kind='info'){
  $('message').textContent=text;$('message').dataset.kind=kind;$('message').hidden=!text;
}
function remember(value){
  if(token!==value)closeAllConsoles(true);
  token=value;try{if(value)sessionStorage.setItem('pm-token',value);else sessionStorage.removeItem('pm-token');}catch{}
}
class HttpError extends Error{constructor(status,text){super(text||'HTTP '+status);this.status=status;}}
async function request(path,method='GET',body,signal=AbortSignal.timeout(8000),credential=token){
  const res=await fetch(path,{method,headers:{Authorization:'Bearer '+credential,...(body===undefined?{}:{'Content-Type':'application/json'})},body:body===undefined?undefined:JSON.stringify(body),cache:'no-store',credentials:'omit',signal});
  if(!res.ok)throw new HttpError(res.status,res.status===401?'Access expired or invalid. Reconnect to retain your draft.':await res.text());
  return res.json();
}
function connected(){
  connection('Connected','connected');$('login').hidden=true;$('dashboard').hidden=false;$('logout').hidden=false;resumeConsoles();
}
function disconnected(error){
  closeAllConsoles(true);applicationRows.clear();
  connection('Disconnected','warning');
  if(error?.status===401){remember('');$('login').hidden=false;$('separate-session').hidden=true;}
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
  if(name!==panel)closeAllConsoles(true);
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
// Each application owns a stable row, terminal DOM and stream controller.
// Only observed fields change on status refresh, not the controls or terminal.
function createApplicationRow(id){
  const row=el('article',undefined,'process'),top=el('div',undefined,'process-row');
  const info=el('div',undefined,'info'),title=el('div',undefined,'process-title'),controls=el('div',undefined,'controls');
  const name=el('h3'),status=el('span'),metadata=el('p',undefined,'muted'),error=el('p',undefined,'error');
  name.id='application-title-'+id;row.setAttribute('aria-labelledby',name.id);
  title.append(name,status);info.append(title,metadata,error);
  const root=cloneConsole();root.classList.add('inline-console');root.id='application-console-'+id;
  const viewer=createConsole(root,()=>({id,history:null}),()=>panel==='process');
  const toggle=withIcon(el('button','Console','console-toggle'),'chevron');
  toggle.setAttribute('aria-controls',root.id);toggle.setAttribute('aria-expanded','false');
  toggle.onclick=()=>{
    root.hidden=!root.hidden;toggle.setAttribute('aria-expanded',String(!root.hidden));
    if(root.hidden)viewer.close();else viewer.open();
  };
  controls.append(toggle);
  function actionButton(action,label,handler,cls=''){
    const button=withIcon(el('button',label,cls),action);
    button.onclick=handler;button.title=label;controls.append(button);return button;
  }
  const start=actionButton('start','Start',()=>act(id,'start'),'primary');
  const stop=actionButton('stop','Stop',()=>act(id,'stop'));
  actionButton('restart','Restart',()=>act(id,'restart'));
  const edit=actionButton('edit','Edit',()=>openEditor(id));
  const remove=actionButton('remove','Remove',()=>removeApplication(id),'danger');
  top.append(info,controls);row.append(top,root);
  let phase=null;
  function setText(node,value){if(node.textContent!==value)node.textContent=value;}
  function update(p){
    setText(name,p.name);
    if(phase!==p.phase){
      phase=p.phase;status.className='phase '+phase;
      status.replaceChildren(icon(phaseIcons[phase]||'unknown'),document.createTextNode(phases[phase]||phase));
    }
    const pid='Root PID: '+(p.root_pid??'—')+' · Tree: '+(p.active_processes??'—');
    setText(metadata,pid+' · Uptime: '+uptime(p.uptime_seconds)+' · Last exit: '+(p.last_exit??'—')+' · Auto-restart: '+(p.autorestart?'On ('+p.retries+'/5)':'Off'));
    setText(error,p.error||'');error.hidden=!p.error;
    start.disabled=['starting','running','stopping','unknown'].includes(phase);
    stop.disabled=['stopped','exited'].includes(phase);
    edit.disabled=remove.disabled=!p.editable;
    edit.title=p.editable?'Edit':'Stop this application and cancel queued restarts first';
    remove.title=p.editable?'Remove':'Stop this application and cancel queued restarts first';
    root.querySelector('[data-console=terminal]').setAttribute('aria-label',p.name+' — read-only application terminal');
    viewer.processState((phases[phase]||phase)+' · '+pid);
  }
  return {row,root,toggle,viewer,update};
}
function render(items){
  $('running').textContent=items.filter(p=>p.phase==='running').length;
  $('total').textContent=items.length;
  $('attention').textContent=items.filter(p=>['failed','unknown','restart_wait'].includes(p.phase)).length;
  const ids=new Set(items.map(p=>p.id));
  for(const [id,record] of applicationRows){
    if(!ids.has(id)){record.viewer.close();record.row.remove();applicationRows.delete(id);}
  }
  const rows=items.map(p=>{
    let record=applicationRows.get(p.id);
    if(!record){record=createApplicationRow(p.id);applicationRows.set(p.id,record);}
    record.update(p);return record.row;
  });
  if(!rows.length){
    const empty=el('div',undefined,'empty'),art=el('div',undefined,'empty-art');
    art.setAttribute('aria-hidden','true');
    art.innerHTML='<svg viewBox="0 0 160 110" width="144" height="99" focusable="false"><path class="art-brackets" d="M32 44 49 28H111L128 44M32 66 49 82H111L128 66" fill="none" stroke-width="6" stroke-linecap="round" stroke-linejoin="round"/><rect class="art-core" x="68" y="43" width="24" height="24" rx="5" fill="none" stroke-width="2" stroke-dasharray="4 3"/></svg>';
    empty.append(art,el('h3','No applications yet'),el('p','Choose Add application to configure your first background application.','muted'));rows.push(empty);
  }
  const container=$('processes');
  for(const child of [...container.children])if(!rows.includes(child))child.remove();
  for(let i=0;i<rows.length;i++)if(container.children[i]!==rows[i])container.insertBefore(rows[i],container.children[i]||null);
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
    $('separate-session').hidden=!s.separate_desktop;
    notice('Connected.');
    if(['settings','service','diagnostics','about'].includes(initial))await loadView(initial);
  });
}
$('login-form').onsubmit=e=>{e.preventDefault();const value=$('token').value.trim();$('token').value='';connect(value);};
$('logout').onclick=()=>{
  if(busy||!mayLeave())return;
  generation++;clearTimeout(timer);remember('');clearDraft();showPanel('process');
  applicationRows.clear();$('processes').replaceChildren();$('diagnostic-log').textContent='';$('log-warning').hidden=true;
  $('login').hidden=false;$('dashboard').hidden=true;$('logout').hidden=true;$('separate-session').hidden=true;connection('Not connected','neutral');notice('');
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
  item.append(el('h3','Application identity'));
  const name=field(item,'Display name','name',p.name);
  item.append(el('h3','Program and working directory','form-section'));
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
      const b=withIcon(el('button',label),'folder');b.type='button';input.parentElement.append(b);
      b.onclick=()=>exclusive('Waiting for the native Windows selection dialog…',async()=>{
        pickerPending=true;
        try{
          const result=await request('/api/picker/'+kind,'POST',undefined,new AbortController().signal);
          if(result.path!==null){input.value=result.path;input.dispatchEvent(new Event('input',{bubbles:true}));}
        }finally{pickerPending=false;}
      });
    }
  }
  const args=el('div',undefined,'arguments');args.append(el('h3','Arguments','form-section'),el('p','One field per argument (EXE only)','muted'));
  const add=withIcon(el('button','Add argument'),'add');add.type='button';
  function arg(value=''){
    const row=el('div',undefined,'arg-row'),input=el('input'),remove=withIcon(el('button','Remove'),'remove');
    input.value=value;input.dataset.arg='1';input.setAttribute('aria-label','Argument');remove.type='button';
    remove.onclick=()=>{row.remove();editorDirty=true;reportDraft();};
    row.append(input,remove);args.insertBefore(row,add);
    return input;
  }
  args.append(add);for(const value of p.args)arg(value);
  add.onclick=()=>{arg().focus();editorDirty=true;reportDraft();};
  item.append(args);
  const environment=el('div',undefined,'arguments');
  environment.append(el('h3','Environment overrides','form-section'));
  if(base.can_quit){
    environment.append(el('p','Optional variables for this application only. Other variables are inherited. Do not store passwords or tokens here.','muted'));
    const add=withIcon(el('button','Add variable'),'add');add.type='button';
    function variable(key='',value=''){
      const row=el('div',undefined,'env-row'),name=el('input'),input=el('input'),remove=withIcon(el('button','Remove'),'remove');
      name.value=key;name.dataset.envName='1';name.required=true;name.setAttribute('aria-label','Variable name');name.placeholder='NAME';
      input.value=value;input.dataset.envValue='1';input.setAttribute('aria-label','Variable value');input.placeholder='Value';
      remove.type='button';remove.onclick=()=>{row.remove();editorDirty=true;reportDraft();};
      row.append(name,input,remove);environment.insertBefore(row,add);return name;
    }
    environment.append(add);
    for(const [key,value] of Object.entries(p.env||{}))variable(key,value);
    add.onclick=()=>{variable().focus();editorDirty=true;reportDraft();};
  }else{
    environment.append(el('p','Environment overrides are not available in protected Windows service mode.','muted'));
  }
  item.append(environment);
  item.append(el('h3','Startup and recovery','form-section'));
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
  const variables=Array.from(item.querySelectorAll('.env-row'),row=>[row.querySelector('[data-env-name]').value.trim(),row.querySelector('[data-env-value]').value]);
  const names=new Set();
  for(const [name] of variables){
    if(!name||name.includes('=')||names.has(name.toUpperCase()))throw new Error('Environment variable names must be nonempty and unique (case-insensitive).');
    names.add(name.toUpperCase());
  }
  value.env=Object.fromEntries(variables);
  if(/\.(bat|cmd)$/i.test(value.program)&&value.args.length)throw new Error('Batch files require an empty argument list.');
  return value;
}
const payload=(s,process=s.process,port=s.port,debug=s.debug,terminal_retention_mib=s.terminal_retention_mib,open_dashboard_on_launch=s.open_dashboard_on_launch)=>({instance:s.instance,revision:s.revision,port,debug,terminal_retention_mib,open_dashboard_on_launch,process});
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
  $('port').value=s.port;$('port').min=s.can_quit?'0':'1';$('debug').checked=s.debug;$('terminal-retention').value=s.terminal_retention_mib;
  $('manual-launch-setting').hidden=!s.desktop;
  $('open-dashboard-on-launch').checked=!!s.open_dashboard_on_launch;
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
  $('port-status').textContent='Active endpoint: http://127.0.0.1:'+s.active_port+' · '+(s.separate_desktop?'Separate session · saved preference '+(s.port||'Automatic'):s.port===0?'Automatic port':s.port===s.active_port?'Fixed port':'Preferred port '+s.port+' unavailable at startup or not yet applied.');
}
$('settings-form').oninput=()=>{generalDirty=true;reportDraft();};
$('settings-form').onsubmit=e=>{
  e.preventDefault();
  exclusive('Saving preferences…',async()=>{
    const s=await request('/api/settings','PUT',payload(base,base.process,Number($('port').value),$('debug').checked,Number($('terminal-retention').value),$('open-dashboard-on-launch').checked));
    base=s;generalDirty=false;portStatus(s);notice('Settings saved. Port, diagnostic level, terminal retention and launch preference apply after restart.','success');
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
  $('service-state').dataset.state=v.state==='running'?'running':['start_pending','stop_pending','unavailable','other','paused'].includes(v.state)?'warning':'neutral';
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
async function loadView(name){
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
    const log=await request('/api/diagnostics');
    closeConsole();clearDraft();selectedHistory=null;canQuit(s);
    try{await Promise.all([loadHistory(),loadLegacy()]);}catch(e){$('history-status').textContent='History unavailable: '+e.message;}
    $('log-title').textContent='Diagnostics';$('log-location').textContent=s.log_path;
    $('open-data').hidden=!s.desktop;
    $('diagnostic-log').textContent=log;$('diagnostic-log').hidden=false;
    historyRoot.hidden=true;
    $('refresh-log').hidden=$('copy-log').hidden=false;
    showPanel('diagnostics');
  }
}
async function navigate(name,force=false){
  if(busy||(!force&&panel===name&&name!=='diagnostics')||!mayLeave())return;
  await exclusive('Loading '+name+'…',async()=>{await loadView(name);notice('');});
}

// One implementation, independent state and lifecycle for each mounted viewer.
let consoleAssets;
function terminalAssets(){
  if(!consoleAssets){
    const css=el('link');css.rel='stylesheet';css.href='/xterm.css';
    const ready=new Promise((resolve,reject)=>{css.onload=resolve;css.onerror=()=>reject(new Error('Terminal stylesheet unavailable'));});
    document.head.append(css);
    consoleAssets=Promise.all([import('/xterm.js'),ready]).catch(e=>{css.remove();consoleAssets=null;throw e;});
  }
  return consoleAssets;
}
async function nativeDownload(endpoint,name){
  if(!confirm('Download the original raw file? Application output may contain passwords or other sensitive information.'))return;
  const res=await fetch(endpoint,{method:'POST',headers:{Authorization:'Bearer '+token},cache:'no-store',credentials:'omit'});
  if(!res.ok)throw new Error('Transcript unavailable (HTTP '+res.status+')');
  if(res.status===204){notice('No transcript yet.');return;}
  const {url}=await res.json();
  if(!/^\/api\/console\/grant\/[a-f0-9]{64}$/.test(url))throw new Error('Invalid download authorization');
  const a=el('a');a.href=url;a.download=name;a.click();
}

function cloneConsole(){return $('console-template').content.firstElementChild.cloneNode(true);}
function createConsole(root,selection,visible){
  const node=role=>root.querySelector('[data-console="'+role+'"]');
  let consoleSession=null,terminalFontSize=13;
  function closeConsole(){
    const old=consoleSession;consoleSession=null;
    if(old){old.controller.abort();old.term?.dispose();}
    node('terminal').replaceChildren();
    node('status').textContent='Not connected';
    delete node('status').dataset.replayComplete;
    delete node('status').dataset.renderedBytes;
    node('search-status').textContent='';
    node('search').value='';
    node('fullscreen').textContent='Full screen';
  }
  function consoleVisible(){return visible()&&!root.hidden&&!!token&&!closing&&!document.hidden&&!$('dashboard').hidden;}
  async function openConsole(){
    if(!consoleVisible()||consoleSession)return;
    const session={controller:new AbortController(),term:null,follow:true,...selection(),sessionId:null};
    consoleSession=session;
    const signal=session.controller.signal,active=()=>consoleSession===session&&!signal.aborted;
    node('status').textContent='Loading terminal…';
    node('follow').setAttribute('aria-pressed','true');
    try{
      await terminalAssets();
      if(!active())return;
      function newParser(){
        session.term?.dispose();
        node('terminal').replaceChildren();
        const term=new globalThis.Terminal({cols:120,rows:30,scrollback:10000,disableStdin:true,
          cursorBlink:false,fontFamily:'Consolas, ui-monospace, monospace',fontSize:terminalFontSize,
          theme:{background:'#10131c',foreground:'#e4e6f0',cursor:'#a8aec4'},
          linkHandler:{activate:()=>{},allowNonHttpProtocols:false}});
        session.term=term;term.open(node('terminal'));updateTerminalZoom();
        term.parser.registerOscHandler(52,()=>true);
        term.parser.registerOscHandler(8,()=>true);
        term.onScroll(()=>{if(!session.writing&&session.follow&&term.buffer.active.viewportY<term.buffer.active.baseY){session.follow=false;node('follow').setAttribute('aria-pressed','false');}});
        return term;
      }
      let term=newParser();
      const endpoint=session.history?'/api/console/sessions/'+encodeURIComponent(session.history)+'/stream':'/api/processes/'+encodeURIComponent(session.id)+'/console';
      const res=await fetch(endpoint,{
        headers:{Authorization:'Bearer '+token},cache:'no-store',credentials:'omit',signal});
      if(!active())return;
      if(!res.ok||!res.body)throw new Error('Console unavailable (HTTP '+res.status+')');
      // BYOB bounds individual reads even when Chromium has a large amount
      // of locally available response data. The staging buffer, one read and
      // incomplete frame together remain below the 1 MiB receive budget.
      const READ_BYTES=256*1024, BATCH_BYTES=256*1024;
      const reader=res.body.getReader({mode:'byob'});
      let readBuffer=new ArrayBuffer(READ_BYTES);
      let pending=new Uint8Array(0),offset=0n,partial=false,ended=false,statusText='';
      let batch=new Uint8Array(BATCH_BYTES),batchLength=0,renderedOffset=0n;
      let historical=!!session.history;
      const statusNode=node('status');
      function renderTerminalStatus(){
        const restoring=!ended&&(statusText.startsWith('Ended')||statusText.startsWith('Historical snapshot'));
        statusNode.textContent=statusText+(partial?' · partial display':'')+(restoring?' · restoring output':'');
      }
      const decoder=new TextDecoder('utf-8',{fatal:true});
      const write=bytes=>new Promise(resolve=>{
        const finish=()=>{signal.removeEventListener('abort',finish);resolve();};
        signal.addEventListener('abort',finish,{once:true});term.write(bytes,finish);
      });
      async function flush(){
        if(!batchLength||!active())return;
        session.writing=true;
        try{
          await write(batch.subarray(0,batchLength));
          if(!active())return;
          renderedOffset+=BigInt(batchLength);
          statusNode.dataset.renderedBytes=String(renderedOffset);
          batchLength=0;
          if(session.follow){term.scrollToBottom();node('terminal').scrollTop=node('terminal').scrollHeight;}
        }finally{session.writing=false;}
      }
      try{
        while(active()){
          const {value,done}=await reader.read(new Uint8Array(readBuffer));
          if(done||!active())break;
          readBuffer=value.buffer;
          if(pending.length+value.length>1048576)throw new Error('Terminal receive limit exceeded');
          const joined=new Uint8Array(pending.length+value.length);joined.set(pending);joined.set(value,pending.length);pending=joined;
          let pos=0;
          while(active()&&pending.length-pos>=5){
            const view=new DataView(pending.buffer,pending.byteOffset+pos),kind=view.getUint8(0),size=view.getUint32(1);
            if(size>32763)throw new Error('Invalid terminal frame length');
            if(pending.length-pos<5+size)break;
            const payload=pending.subarray(pos+5,pos+5+size);pos+=5+size;
            const data=new DataView(payload.buffer,payload.byteOffset,payload.byteLength);
            // Control frames are ordering barriers: never carry staged output
            // across a session, gap, status change or end.
            if(kind!==2){await flush();if(!active())break;}
            if(kind===1){
              const id=decoder.decode(payload);if(!/^[a-f0-9]{64}$/.test(id))throw new Error('Invalid terminal session');
              if(session.sessionId)term=newParser();
              session.sessionId=id;session.lastSearch=null;node('search-status').textContent='';offset=0n;partial=false;ended=false;
              renderedOffset=0n;statusNode.dataset.renderedBytes='0';
              delete statusNode.dataset.replayComplete;
              historical=!!session.history;
            }else if(kind===2){
              if(!session.sessionId||ended||size<=8||data.getBigUint64(0)!==offset)throw new Error('Terminal byte discontinuity');
              const bytes=payload.subarray(8);
              if(batchLength+bytes.length>BATCH_BYTES){await flush();if(!active())break;}
              batch.set(bytes,batchLength);batchLength+=bytes.length;offset+=BigInt(bytes.length);
            }else if(kind===3){
              if(!session.sessionId||ended||size!==8||data.getBigUint64(0)<=offset)throw new Error('Invalid terminal gap');
              offset=data.getBigUint64(0);renderedOffset=offset;term=newParser();session.lastSearch=null;node('search-status').textContent='';partial=true;
              node('status').textContent='Partial output · missing bytes';
            }else if(kind===4){
              if(!session.sessionId||ended||size!==0)throw new Error('Invalid terminal end');
              ended=true;statusNode.dataset.replayComplete='true';renderTerminalStatus();
            }else if(kind===5){
              statusText=decoder.decode(payload);
              historical=!!session.history||statusText.startsWith('Ended')||statusText.startsWith('Historical snapshot');
              renderTerminalStatus();
            }else throw new Error('Unknown terminal frame');
          }
          pending=pending.slice(pos);
          // Live and draining output is visible immediately. Finite restoration
          // can amortize parser scheduling across consecutive transport reads.
          if(!historical)await flush();
        }
        if(active()&&pending.length)throw new Error('Incomplete terminal frame');
        await flush();
      }finally{
        // Release the server's viewer permit even on a malformed frame.
        try{await reader.cancel();}catch{}
        reader.releaseLock();
      }
      if(active()&&!ended)node('status').textContent='Disconnected · reconnect to resume';
    }catch(e){
      if(active()){
        node('status').textContent='Console unavailable: '+(e.message||String(e));
        session.controller.abort();
      }
    }
  }
  function updateTerminalZoom(){
    node('zoom-reset').textContent=Math.round(terminalFontSize/13*100)+'%';
    node('zoom-out').disabled=terminalFontSize<=10;
    node('zoom-in').disabled=terminalFontSize>=24;
    if(consoleSession?.term)consoleSession.term.options.fontSize=terminalFontSize;
  }
  function terminalZoom(delta){terminalFontSize=Math.max(10,Math.min(24,delta===0?13:terminalFontSize+delta));updateTerminalZoom();}
  node('zoom-out').onclick=()=>terminalZoom(-1);
  node('zoom-reset').onclick=()=>terminalZoom(0);
  node('zoom-in').onclick=()=>terminalZoom(1);
  node('search-form').onsubmit=e=>{
    e.preventDefault();
    const s=consoleSession,t=s?.term,q=node('search').value;
    if(!t||!q){node('search-status').textContent='Enter text to find.';return;}
    const buffer=t.buffer.active,after=s.lastSearch?.query===q?s.lastSearch.row+1:buffer.viewportY;
    // Search only rendered buffer rows, not raw VT bytes. Map UTF-16 indices
    // to terminal cells so wide and combined glyphs select the right columns.
    for(let n=0;n<buffer.length;n++){
      const row=(after+n)%buffer.length,line=buffer.getLine(row);
      let text='',cols=[];
      for(let x=0;x<t.cols;x++){
        const cell=line?.getCell(x);if(!cell||cell.getWidth()===0)continue;
        const chars=cell.getChars()||' ';
        for(let k=0;k<chars.length;k++)cols.push({x,width:cell.getWidth()});
        text+=chars;
      }
      const index=text.indexOf(q);
      if(index<0)continue;
      const start=cols[index].x,last=cols[index+q.length-1];
      s.follow=false;node('follow').setAttribute('aria-pressed','false');
      t.select(start,row,last.x+last.width-start);t.scrollToLine(row);node('terminal').scrollTop=0;
      s.lastSearch={query:q,row};
      node('search-status').textContent='Match in displayed row '+(row+1)+' · follow paused';
      return;
    }
    node('search-status').textContent='No match in displayed terminal rows.';
  };
  node('follow').onclick=()=>{
    const s=consoleSession;if(!s)return;
    s.follow=!s.follow;node('follow').setAttribute('aria-pressed',String(s.follow));
    if(s.follow){s.term?.scrollToBottom();node('terminal').scrollTop=node('terminal').scrollHeight;}
  };
  node('fullscreen').onclick=async()=>{
    try{if(document.fullscreenElement===root)await document.exitFullscreen();else await root.requestFullscreen();}
    catch(e){notice('Full screen unavailable: '+e.message,'error');}
  };
  root.addEventListener('fullscreenchange',()=>{node('fullscreen').textContent=document.fullscreenElement===root?'Exit full screen':'Full screen';});
  node('download').onclick=()=>exclusive('Preparing transcript…',async()=>{
    const id=consoleSession?.sessionId;
    if(!id){notice('No transcript yet.');return;}
    await nativeDownload('/api/console/sessions/'+encodeURIComponent(id)+'/grant','terminal-'+id+'.vt');
  });
  function copyConsole(){
    const t=consoleSession?.term;if(!t)return '';
    if(t.hasSelection())return t.getSelection();
    const b=t.buffer.active,lines=[];
    for(let i=0;i<b.length;i++)lines.push(b.getLine(i)?.translateToString(true)||'');
    return lines.join('\n');
  }
  node('terminal').addEventListener('scroll',()=>{
    const s=consoleSession,viewport=node('terminal');
    if(s?.follow&&!s.writing&&viewport.scrollTop+viewport.clientHeight<viewport.scrollHeight-2){
      s.follow=false;node('follow').setAttribute('aria-pressed','false');
    }
  });
  node('reconnect').onclick=()=>{closeConsole();openConsole();};
  node('copy').onclick=()=>exclusive('Copying terminal…',async()=>{await navigator.clipboard.writeText(copyConsole());notice('Terminal copied.','success');});
  return {close:closeConsole,open:openConsole,copy:copyConsole,processState:text=>{const state=node('process-state');if(state.textContent!==text)state.textContent=text;}};

}
const historyRoot=cloneConsole();
historyRoot.id='console-view';
// Stable diagnostics selectors are retained for accessibility and existing tests.
for(const node of historyRoot.querySelectorAll('[data-console]'))node.id='console-'+node.dataset.console;
$('history-console').append(historyRoot);
const historyViewer=createConsole(historyRoot,()=>({id:null,history:selectedHistory}),()=>panel==='diagnostics'&&!!selectedHistory);
function closeConsole(){historyViewer.close();}
function openConsole(){historyViewer.open();}
function closeAllConsoles(collapse=false){
  closeConsole();
  for(const record of applicationRows.values()){
    record.viewer.close();
    if(collapse){record.root.hidden=true;record.toggle?.setAttribute('aria-expanded','false');}
  }
}
function resumeConsoles(){
  openConsole();
  for(const record of applicationRows.values())record.viewer.open();
}
async function loadLegacy(){
  const select=$('legacy-history');select.replaceChildren();
  $('legacy-section').hidden=true;
  const files=await request('/api/console/legacy');
  for(const file of files){
    const option=el('option',file.name+' · '+Math.ceil(file.bytes/1024)+' KiB');option.value=file.name;select.append(option);
  }
  $('legacy-section').hidden=!files.length;
}
$('legacy-download').onclick=()=>exclusive('Preparing original log…',async()=>{
  const name=$('legacy-history').value;
  if(name)await nativeDownload('/api/console/legacy/'+encodeURIComponent(name)+'/grant',name);
});
async function loadHistory(){
  const [records,status]=await Promise.all([request('/api/console/sessions'),request('/api/console/status')]);
  $('history-status').textContent=(status.charged_bytes/1048576).toFixed(1)+' / '+(status.limit_bytes/1048576)+' MiB reserved or retained · '+status.records+' / '+status.record_limit+' sessions'+(status.over_budget?' · over budget':'')+(status.blocked_records?' · '+status.blocked_records+' blocked records':'')+(status.error?' · '+status.error:'');
  const select=$('terminal-history');select.replaceChildren();
  const first=el('option','Monitor log');first.value='';select.append(first);
  for(const record of records){
    const option=el('option',record.app_name+' · '+new Date(record.started_ms).toLocaleString()+' · '+record.recording);
    option.value=record.id;select.append(option);
  }
  select.value=selectedHistory||'';
}
$('terminal-history').onchange=()=>{
  closeConsole();selectedHistory=$('terminal-history').value||null;
  $('diagnostic-log').hidden=!!selectedHistory;
  historyRoot.hidden=!selectedHistory;
  $('refresh-log').hidden=$('copy-log').hidden=!!selectedHistory;
  $('log-title').textContent=selectedHistory?'Terminal history':'Diagnostics';
  historyViewer.processState(selectedHistory?'Historical session · independent of current process state':'');
  openConsole();
};
document.addEventListener('visibilitychange',()=>{if(document.hidden)closeAllConsoles();else resumeConsoles();});
window.addEventListener('pagehide',()=>closeAllConsoles());

function diagnostics(){return navigate('diagnostics',true);}
$('show-processes').onclick=()=>navigate('process');$('show-settings').onclick=()=>navigate('settings');
$('reload-settings').onclick=()=>navigate('settings',true);
$('show-service').onclick=()=>navigate('service');$('refresh-service').onclick=()=>navigate('service',true);
$('show-about').onclick=()=>navigate('about');
$('show-diagnostics').onclick=()=>diagnostics();$('monitor-log').onclick=()=>diagnostics();$('refresh-log').onclick=()=>diagnostics();
$('open-data').onclick=()=>exclusive('Opening monitor data folder…',async()=>{await request('/api/diagnostics/open-data','POST');notice('Data folder opened.','success');});
$('copy-log').onclick=()=>exclusive('Copying log…',async()=>{await navigator.clipboard.writeText($('diagnostic-log').textContent);notice('Log copied.','success');});
$('quit').onclick=()=>{
  if(busy||!confirm('Exit Process Monitor and stop all managed applications?'+(dirty()?' Unsaved changes will be discarded.':'')))return;
  exclusive('Requesting shutdown…',async()=>{
    await request('/api/quit','POST');closing=true;clearDraft();remember('');$('dashboard').hidden=true;$('logout').hidden=true;$('login').hidden=true;$('separate-session').hidden=true;
    connection('Shutdown requested','warning');notice('Shutdown requested. Process Monitor will stop its managed applications and exit. Open the EXE again to reconnect.');
  });
};
window.addEventListener('beforeunload',event=>{if(dirty()||busy||pickerPending){event.preventDefault();event.returnValue='';}});
const initialView=new URLSearchParams(location.search).get('view'),fragment=location.hash.slice(1);
if(location.hash||location.search)history.replaceState(null,'',location.pathname+(['settings','service','diagnostics','about'].includes(initialView)?'?view='+initialView:''));
let credential=/^[0-9a-f]{64}$/i.test(fragment)?fragment:'';
if(!credential){try{credential=sessionStorage.getItem('pm-token')||'';}catch{}}
if(credential)connect(credential,initialView);
