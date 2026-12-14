import {cloneConsole,createConsole} from '/console.js';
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
  exited:'<path d="M5 12h14"/>',
  scan:'<circle cx="10" cy="10" r="6"/><path d="m14.5 14.5 5 5M10 7v6M7 10h6"/>'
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
let token='', panel='process', base=null, editorId=null, editorDetectionOnly=false, selectedHistory=null;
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
  // Keep the detached rows (and their expansion intent) across transient
  // failures. No renderer or stream survives disconnection.
  closeAllConsoles();
  connection('Disconnected','warning');
  if(error?.status===401){remember('');applicationRows.clear();$('login').hidden=false;$('dashboard').hidden=true;$('separate-session').hidden=true;}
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
  base=null;editorId=null;editorDetectionOnly=false;generalDirty=editorDirty=startupDirty=false;
  $('edit-processes').replaceChildren();reportDraft();
}
function showPanel(name){
  if(name!==panel)closeAllConsoles();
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
  const name=el('h3'),status=el('span'),metadata=el('p',undefined,'muted'),error=el('p',undefined,'error'),detection=el('p',undefined,'detection-state');
  name.id='application-title-'+id;row.setAttribute('aria-labelledby',name.id);
  title.append(name,status);info.append(title,metadata,error,detection);
  const root=el('div');root.hidden=true;root.id='application-console-'+id;
  let viewer=null,terminalLabel='';
  function close(){if(viewer){viewer.close();viewer=null;root.replaceChildren();}}
  function open(){
    if(!row.isConnected||root.hidden||panel!=='process'||!token||closing||document.hidden||$('dashboard').hidden||$('connection').dataset.state!=='connected')return;
    if(!viewer){
      const view=cloneConsole();view.hidden=false;view.classList.add('inline-console');
      root.append(view);
      viewer=createConsole(view,()=>({id,history:null}),()=>panel==='process'&&!closing&&!$('dashboard').hidden,consoleDependencies);
      view.querySelector('[data-console=terminal]').setAttribute('aria-label',terminalLabel);
    }
    viewer.open();
  }
  const toggle=withIcon(el('button','Console','console-toggle'),'chevron');
  toggle.setAttribute('aria-controls',root.id);toggle.setAttribute('aria-expanded','false');
  toggle.onclick=()=>{
    root.hidden=!root.hidden;toggle.setAttribute('aria-expanded',String(!root.hidden));
    if(root.hidden)close();else open();
  };
  controls.append(toggle);
  function actionButton(action,label,handler,cls='',iconOnly=false){
    const button=withIcon(el('button',iconOnly?'':label,cls+(iconOnly?' icon-action':'')),action);
    if(iconOnly)button.setAttribute('aria-label',label);
    button.onclick=handler;button.title=label;controls.append(button);return button;
  }
  let primaryAction='start',secondaryAction='stop';
  const power=actionButton('start','Start',()=>act(id,primaryAction),'primary');
  const alternative=actionButton('stop','Stop',()=>act(id,secondaryAction),'',true);
  function setPower(button,action,iconOnly){
    if(button.dataset.action===action)return;
    const label=action==='start'?'Start':'Stop';
    button.dataset.action=action;
    button.title=label;
    button.replaceChildren(icon(action));
    if(iconOnly)button.setAttribute('aria-label',label);
    else button.append(document.createTextNode(label));
  }
  const restart=actionButton('restart','Restart',()=>act(id,'restart'),'',true);
  actionButton('scan','Check instances',()=>checkInstances(id),'',true);
  actionButton('settings','Instance protection',()=>openEditor(id,true),'',true);
  const edit=actionButton('edit','Edit',()=>openEditor(id),'',true);
  const remove=actionButton('remove','Remove',()=>removeApplication(id),'danger',true);
  top.append(info,controls);row.append(top,root);
  let phase=null;
  function setText(node,value){if(node.textContent!==value)node.textContent=value;}
  function update(p){
    setText(name,p.name);
    const report=p.detection, outcome=report?.outcome;
    const externalState=p.editable&&['external','ambiguous','unavailable'].includes(outcome)?outcome:null;
    const visual=externalState||p.phase;
    if(phase!==visual){
      phase=visual;status.className='phase '+visual;
      const label={external:'Running externally',ambiguous:'Possible duplicate',unavailable:'Detection unavailable'}[visual]||phases[visual]||visual;
      status.replaceChildren(icon(phaseIcons[visual]||'alert'),document.createTextNode(label));
    }
    const labels={clear:'No matching external instance at last check',external:'Matching external instance',ambiguous:'Possible duplicate — verify identity',unavailable:'Could not inspect processes',unconfigured:'Batch launcher: set up detection profile',disabled:'Duplicate protection off'};
    let description=report?labels[outcome]||'':!p.protection_enabled?'Duplicate protection off':p.batch_launcher&&!p.profile_configured?'Batch launcher: set up detection profile':'External instances not checked yet';
    if(report?.pids?.length)description+=' · PID '+report.pids.join(', ');
    if(report?.checked_at)description+=' · '+new Date(report.checked_at*1000).toLocaleTimeString();
    if(p.duplicate_config)description+=' · Similar application configuration';
    setText(detection,description);detection.dataset.warning=String(p.duplicate_config||['external','ambiguous','unavailable','unconfigured'].includes(outcome)||p.batch_launcher&&!p.profile_configured);
    detection.hidden=!description;
    const pid='Root PID: '+(p.root_pid??'—')+' · Tree: '+(p.active_processes??'—');
    setText(metadata,pid+' · Uptime: '+uptime(p.uptime_seconds)+' · Last exit: '+(p.last_exit??'—')+' · Auto-restart: '+(p.autorestart?'On ('+p.retries+'/5)':'Off'));
    setText(error,p.error||'');error.hidden=!p.error;
    const canStart=!['starting','running','stopping','unknown'].includes(p.phase);
    const canStop=!['stopped','exited'].includes(p.phase);
    primaryAction=canStop&&(!canStart||p.phase==='restart_wait')?'stop':'start';
    restart.disabled=!!externalState;
    secondaryAction=primaryAction==='start'?'stop':'start';
    setPower(power,primaryAction,false);setPower(alternative,secondaryAction,true);
    alternative.hidden=!(canStart&&canStop);
    edit.disabled=remove.disabled=!p.editable;
    edit.title=p.editable?'Edit':'Stop this application and cancel queued restarts first';
    remove.title=p.editable?'Remove':'Stop this application and cancel queued restarts first';
    terminalLabel=p.name+' — read-only application terminal';
    if(viewer)root.querySelector('[data-console=terminal]').setAttribute('aria-label',terminalLabel);
  }
  return {row,root,toggle,open,close,update};
}
function render(items){
  $('running').textContent=items.filter(p=>p.phase==='running').length;
  $('total').textContent=items.length;
  $('attention').textContent=items.filter(p=>['failed','unknown','restart_wait'].includes(p.phase)||['external','ambiguous','unavailable'].includes(p.detection?.outcome)||p.duplicate_config).length;
  const ids=new Set(items.map(p=>p.id));
  for(const [id,record] of applicationRows){
    if(!ids.has(id)){record.close();record.row.remove();applicationRows.delete(id);}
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
function addEditor(p,onlyDetection){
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
  if(onlyDetection){
    for(const input of item.querySelectorAll('input,button,select'))input.disabled=true;
  }
  const protection=el('section',undefined,'instance-settings');
  protection.append(el('h3','Instance protection','form-section'));
  const prevent=el('input');prevent.type='checkbox';prevent.id='detect-prevent';prevent.checked=p.detection?.prevent_duplicates!==false;
  const preventLabel=el('label',undefined,'check');preventLabel.htmlFor=prevent.id;preventLabel.append(prevent,document.createTextNode('Prevent duplicate instances'));protection.append(preventLabel);
  const modes=el('select');modes.id='detect-mode';
  for(const [key,text] of [['auto','Automatic / launcher'],['profile','Confirmed detection profile']]){
    const option=el('option',text);option.value=key;modes.append(option);
  }
  modes.value=p.detection?.profile?'profile':'auto';
  const modeLabel=el('label','Detection method');modeLabel.htmlFor=modes.id;protection.append(modeLabel,modes);
  const hint=el('p','EXE launches use the executable and full arguments. Batch launchers need a confirmed profile to detect the actual child application after the launcher exits. The original start file is never changed.','muted note');
  protection.append(hint);
  if(base.duplicate_config_ids?.includes(p.id))protection.append(el('p','Another configured application has a matching launch or detection identity. Allow duplicates explicitly only if intended.','detection-state'));
  const profile=el('div',undefined,'detection-profile');
  const exe=el('input');exe.id='detect-exe';exe.value=p.detection?.profile?.executable||'';exe.placeholder='C:\\Application\\python.exe';
  const exeLabel=el('label','Running executable (full path)');exeLabel.htmlFor=exe.id;profile.append(exeLabel,exe);
  profile.append(el('p','Required consecutive argument tokens, e.g. a script path or -m and its module name. Avoid secrets. Relative scripts and modules can remain ambiguous.','muted note'));
  const selector=el('div',undefined,'arguments'),plus=withIcon(el('button','Add detection argument'),'add');plus.type='button';
  function addSelector(value=''){
    const line=el('div',undefined,'arg-row'),input=el('input'),remove=withIcon(el('button','Remove detection argument'),'remove');
    input.value=value;input.dataset.detectArg='1';input.setAttribute('aria-label','Detection argument');remove.type='button';
    remove.onclick=()=>{line.remove();editorDirty=true;reportDraft();};line.append(input,remove);selector.insertBefore(line,plus);return input;
  }
  selector.append(plus);for(const arg of p.detection?.profile?.arguments||[])addSelector(arg);
  plus.onclick=()=>{addSelector().focus();editorDirty=true;reportDraft();};profile.append(selector);
  protection.append(profile);
  const learn=withIcon(el('button','Learn from running application'),'scan');learn.type='button';learn.disabled=!editorId;
  const choices=el('div');choices.hidden=true;choices.className='detection-choices';
  const select=el('select');select.id='detect-candidate';
  const label=el('label','Choose the actual application process');label.htmlFor=select.id;
  const use=el('button','Use selected process');use.type='button';
  const text=el('p','Managed processes are listed first. Review the proposed executable and arguments, then save to confirm. Only processes visible to this Windows account and session are offered.','muted note');
  choices.append(label,select,use,text);protection.append(learn,choices);
  let candidates=[];
  learn.onclick=()=>exclusive('Inspecting running processes…',async()=>{
    candidates=await request('/api/processes/'+encodeURIComponent(editorId)+'/detection-candidates');
    if(!candidates.length){choices.hidden=true;notice('No identifiable running processes found. Start the application or enter its detection profile manually.');return;}
    select.replaceChildren();
    for(const [owned,title] of [[true,'Managed by this application'],[false,'Other running processes']]){
      const group=el('optgroup');group.label=title;
      candidates.forEach((c,i)=>{if(c.managed===owned){const option=el('option','PID '+c.pid+' · '+c.profile.executable+' '+c.profile.arguments.join(' '));option.value=String(i);group.append(option);}});
      if(group.children.length)select.append(group);
    }
    choices.hidden=false;notice('Select the actual application, not an updater, shell or temporary worker.');
  });
  use.onclick=()=>{
    const candidate=candidates[Number(select.value)];if(!candidate)return;
    modes.value='profile';exe.value=candidate.profile.executable;
    for(const row of selector.querySelectorAll('.arg-row'))row.remove();
    for(const arg of candidate.profile.arguments)addSelector(arg);
    choices.hidden=true;syncDetection();editorDirty=true;reportDraft();
  };
  function syncDetection(){
    profile.hidden=modes.value!=='profile';exe.required=!profile.hidden;
    if(!prevent.checked)hint.textContent='Multiple instances are allowed. A saved profile is retained for later use.';
    else hint.textContent='EXE launches use the executable and full arguments. Batch launchers need a confirmed profile to detect the actual child application after the launcher exits. The original start file is never changed.';
  }
  modes.onchange=syncDetection;prevent.onchange=syncDetection;syncDetection();
  item.append(protection);
  $('edit-processes').replaceChildren(item);return name;
}
function renderEditor(s,id,onlyDetection=false){
  const p=id?s.process.find(p=>p.id===id):{id:crypto.randomUUID(),name:'',program:'',cwd:'',args:[],autostart:false,autorestart:false};
  if(!p)throw new Error('Application no longer exists. Your draft was not discarded.');
  clearDraft();base=s;editorId=id;editorDetectionOnly=onlyDetection;canQuit(s);addEditor(p,onlyDetection);
  $('editor-heading').textContent=onlyDetection?'Instance protection':id?'Edit application':'Add application';showPanel('editor');
}
function readEditor(){
  const item=$('edit-processes').firstElementChild;
  const detection={prevent_duplicates:$('detect-prevent').checked};
  if($('detect-mode').value==='profile')detection.profile={executable:unquote($('detect-exe').value.trim()),arguments:Array.from(item.querySelectorAll('[data-detect-arg]'),x=>x.value)};
  if(editorDetectionOnly)return {...base.process.find(p=>p.id===editorId),detection};
  const value={id:item.dataset.id,detection,args:Array.from(item.querySelectorAll('[data-arg]'),x=>x.value)};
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
const payload=(s,process=s.process,port=s.port,debug=s.debug,terminal_retention_mib=s.terminal_retention_mib,open_dashboard_on_launch=s.open_dashboard_on_launch,stop_managed_on_exit=s.desktop?s.stop_managed_on_exit:undefined)=>({instance:s.instance,revision:s.revision,port,debug,terminal_retention_mib,open_dashboard_on_launch,stop_managed_on_exit,process});
async function openEditor(id=null,onlyDetection=false){
  if(busy||!mayLeave())return;
  await exclusive('Loading application…',async()=>{
    const s=await request('/api/settings');
    renderEditor(s,id,onlyDetection);notice('');
  });
}
$('editor-form').oninput=()=>{editorDirty=true;reportDraft();};
$('editor-form').onsubmit=e=>{
  e.preventDefault();
  exclusive('Saving application…',async()=>{
    const edited=readEditor(),process=base.process.slice();
    if(editorId){const i=process.findIndex(p=>p.id===editorId);if(i<0)throw new Error('Application no longer exists.');process[i]=edited;}else process.push(edited);
    const saved=await request('/api/settings','PUT',payload(base,process));
    const only=editorDetectionOnly,duplicate=saved.duplicate_config_ids?.includes(edited.id);
    clearDraft();showPanel('process');notice((only?'Instance protection saved. Running applications were not restarted.':'Application saved. It will remain stopped until started.')+(duplicate?' A similar application configuration exists.':''),'success');
  });
};
$('reload-editor').onclick=()=>{
  if(busy||!mayLeave())return;
  exclusive('Reloading application…',async()=>{const s=await request('/api/settings');renderEditor(s,editorId,editorDetectionOnly);notice('Application reloaded.');});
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
async function checkInstances(id){
  await exclusive('Checking for external instances…',async()=>{
    const result=await request('/api/processes/'+encodeURIComponent(id)+'/check-instances','POST');
    notice({clear:'No matching external instance at this check.',external:'Matching external application found. It will not be stopped or adopted.',ambiguous:'Possible duplicate. Review the detection profile.',unavailable:'Windows process discovery unavailable.',unconfigured:'No confirmed child-process identity. Learn a detection profile.',disabled:'Duplicate protection disabled.'}[result.outcome]||'Check completed.');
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
  $('exit-policy-setting').hidden=!s.desktop;
  $('exit-policy-help').hidden=!s.desktop;
  $('stop-managed-on-exit').checked=!!s.stop_managed_on_exit;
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
    const s=await request('/api/settings','PUT',payload(base,base.process,Number($('port').value),$('debug').checked,Number($('terminal-retention').value),$('open-dashboard-on-launch').checked,base.desktop?$('stop-managed-on-exit').checked:undefined));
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

async function nativeDownload(endpoint,name){
  if(!confirm('Download the original raw file? Application output may contain passwords or other sensitive information.'))return;
  const res=await fetch(endpoint,{method:'POST',headers:{Authorization:'Bearer '+token},cache:'no-store',credentials:'omit'});
  if(res.status===429)throw new Error('Another export is in progress. Finish it or retry after its grant expires.');
  if(!res.ok)throw new Error('Transcript unavailable (HTTP '+res.status+')');
  if(res.status===204){notice('No transcript yet.');return;}
  const {url}=await res.json();
  if(!/^\/api\/console\/grant\/[a-f0-9]{64}$/.test(url))throw new Error('Invalid download authorization');
  const a=el('a');a.href=url;a.download=name;a.click();
}

const consoleDependencies={el,notice,exclusive,nativeDownload,getToken:()=>token};
const historyRoot=cloneConsole();
historyRoot.id='console-view';
// Stable diagnostics selectors are retained for accessibility and existing tests.
for(const node of historyRoot.querySelectorAll('[data-console]'))node.id='console-'+node.dataset.console;
$('history-console').append(historyRoot);
const historyViewer=createConsole(historyRoot,()=>({id:null,history:selectedHistory}),()=>panel==='diagnostics'&&!!selectedHistory&&!closing&&!$('dashboard').hidden&&$('connection').dataset.state==='connected',consoleDependencies);
function closeConsole(){historyViewer.close();}
function openConsole(){historyViewer.open();}
function closeAllConsoles(collapse=false){
  closeConsole();
  for(const record of applicationRows.values()){
    record.close();
    if(collapse){record.root.hidden=true;record.toggle?.setAttribute('aria-expanded','false');}
  }
}
function resumeConsoles(){
  if($('connection').dataset.state!=='connected')return;
  openConsole();
  for(const record of applicationRows.values())record.open();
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
  if(busy)return;
  exclusive('Checking exit preference…',async()=>{
    const s=await request('/api/settings');
    const stop=s.stop_managed_on_exit;
    if(!confirm((stop?'Exit Process Monitor and stop all managed applications?':'Exit Process Monitor? Managed applications will keep running in the background.')+(dirty()?' Unsaved changes will be discarded.':'')))return;
    await request('/api/quit?stop_managed_on_exit='+stop,'POST');closing=true;clearDraft();remember('');$('dashboard').hidden=true;$('logout').hidden=true;$('login').hidden=true;$('separate-session').hidden=true;
    connection('Exit requested','warning');notice(stop?'Exit requested. Process Monitor will stop its managed applications and exit.':'Exit requested. Active applications remain supervised in the background. Open the EXE again to reconnect.');
  });
};
window.addEventListener('beforeunload',event=>{if(dirty()||busy||pickerPending){event.preventDefault();event.returnValue='';}});
const initialView=new URLSearchParams(location.search).get('view'),fragment=location.hash.slice(1);
if(location.hash||location.search)history.replaceState(null,'',location.pathname+(['settings','service','diagnostics','about'].includes(initialView)?'?view='+initialView:''));
let credential=/^[0-9a-f]{64}$/i.test(fragment)?fragment:'';
if(!credential){try{credential=sessionStorage.getItem('pm-token')||'';}catch{}}
if(credential)connect(credential,initialView);
