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
  base=null;editorId=null;generalDirty=editorDirty=startupDirty=false;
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
  const name=el('h3'),status=el('span'),metadata=el('p',undefined,'muted'),error=el('p',undefined,'error');
  name.id='application-title-'+id;row.setAttribute('aria-labelledby',name.id);
  const identity=el('p',undefined,'muted');
  title.append(name,status);info.append(title,metadata,identity,error);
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
  actionButton('restart','Restart',()=>act(id,'restart'),'',true);
  const check=actionButton('restart','Check other instances',()=>exclusive('Checking other instances…',async()=>{
    await request('/api/processes/'+encodeURIComponent(id)+'/refresh','POST');notice('');
  }),'',true);
  const edit=actionButton('edit','Edit',()=>openEditor(id),'',true);
  const remove=actionButton('remove','Remove',()=>removeApplication(id),'danger',true);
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
    const recovery={never:'Never',on_failure:'On failure',always:'Always'}[p.restart_policy]??'Unknown';
    setText(metadata,pid+' · Uptime: '+uptime(p.uptime_seconds)+' · Last exit: '+(p.last_exit??'—')+' · Restart: '+recovery+(p.restart_policy==='never'?'':' ('+p.retries+'/5)'));
    const evidence=p.identity;
    const evidenceLabels={clear:'No matching instance found',running_elsewhere:'Matching external application is running',running_managed:'Matching application in another managed job',
      possible_duplicate:'Possible duplicate',discovery_unavailable:'Discovery unavailable',
      unconfigured:'Launcher child process not configured',disabled:'Instance protection disabled'};
    setText(identity,p.allow_multiple_instances?'Instance protection disabled':evidence?
      (evidenceLabels[evidence.state]??'Unknown evidence')+(evidence.pids.length?' · PID '+evidence.pids.join(', '):'')+
      (evidence.reason?' · '+evidence.reason:'')+
      ' · Last checked '+new Date(evidence.checked_at*1000).toLocaleTimeString():'Other instances not checked');
    check.disabled=!p.editable||p.allow_multiple_instances;
    setText(error,p.error||'');error.hidden=!p.error;
    const canStart=!['starting','running','stopping','unknown'].includes(phase);
    const canStop=!['stopped','exited'].includes(phase);
    primaryAction=canStop&&(!canStart||phase==='restart_wait')?'stop':'start';
    secondaryAction=primaryAction==='start'?'stop':'start';
    setPower(power,primaryAction,false);setPower(alternative,secondaryAction,true);
    alternative.hidden=!(canStart&&canStop);
    edit.disabled=!p.editable&&!p.profile_editable;remove.disabled=!p.editable;
    edit.title=p.editable?'Edit':p.profile_editable?'Edit child process (running)':'Wait until the application is running or stopped';
    remove.title=p.editable?'Remove':'Stop this application and cancel queued restarts first';
    terminalLabel=p.name+' — read-only application terminal';
    if(viewer)root.querySelector('[data-console=terminal]').setAttribute('aria-label',terminalLabel);
  }
  return {row,root,toggle,open,close,update};
}
function render(items){
  $('running').textContent=items.filter(p=>p.phase==='running').length;
  $('total').textContent=items.length;
  $('attention').textContent=items.filter(p=>['failed','unknown','restart_wait'].includes(p.phase)).length;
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
function addEditor(p,running=false){
  const item=el('fieldset',undefined,'edit-item');item.dataset.id=p.id;
  item.append(el('h3','Application identity'));
  const name=field(item,'Display name','name',p.name);
  item.append(el('h3','Program and working directory','form-section'));
  const program=field(item,'Application file (EXE, BAT, CMD, PS1, PY)','program',p.program);
  const runtimeSection=el('div',undefined,'arguments');
  runtimeSection.append(el('h3','Script runtime','form-section'));
  const runtime=field(runtimeSection,'Interpreter executable','runtime',p.runtime);
  const hint=el('p','','muted');runtimeSection.append(hint);
  const discover=el('button','Find installed interpreters');discover.type='button';
  const choices=el('select');choices.setAttribute('aria-label','Available interpreters');choices.hidden=true;
  const choose=el('button','Use selected interpreter');choose.type='button';choose.hidden=true;
  if(base.can_quit){runtimeSection.append(discover,choices,choose);}
  discover.onclick=()=>exclusive('Looking for installed interpreters…',async()=>{
    const target=unquote(program.value.trim());
    const candidates=await request('/api/runtime-candidates','POST',{target});
    choices.replaceChildren();
    for(const path of candidates){const option=el('option',path);option.value=path;choices.append(option);}
    choices.hidden=!candidates.length;choose.hidden=!candidates.length;
    hint.textContent=candidates.length?'Select the intended interpreter. The saved path will not change automatically.':'No interpreter found. Enter its absolute path or browse manually.';
  });
  choose.onclick=()=>{if(choices.value){runtime.value=choices.value;runtime.dispatchEvent(new Event('input',{bubbles:true}));}};
  item.append(runtimeSection);
  const cwd=field(item,'Working directory','cwd',p.cwd);
  let suggested=parentDirectory(p.program||'');
  if(cwd.value!==suggested)suggested=null;
  program.oninput=()=>{
    if(!cwd.value||cwd.value===suggested){const next=parentDirectory(program.value);if(next){cwd.value=next;suggested=next;}}
  };
  program.onchange=()=>{program.value=unquote(program.value.trim());};
  cwd.oninput=()=>{suggested=null;};
  if(base.desktop){
    for(const [label,kind,input] of [['Browse application…','file',program],['Browse interpreter…','runtime',runtime],['Browse folder…','folder',cwd]]){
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
  const args=el('div',undefined,'arguments');args.append(el('h3','Arguments','form-section'),el('p','One field per argument (EXE, PS1 or PY)','muted'));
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
  const restartLabel=el('label','Restart policy');restartLabel.htmlFor='edit-restart_policy';
  const restart=el('select');restart.id=restartLabel.htmlFor;restart.dataset.key='restart_policy';
  for(const [key,label] of [['never','Never'],['on_failure','On failure'],['always','Always']]){
    const option=el('option',label);option.value=key;restart.append(option);
  }
  restart.value=p.restart_policy??'never';
  item.append(restartLabel,restart,el('p','On failure restarts after a nonzero exit or a transient start error. Always also restarts after a normal exit. Explicit stops and rejected launches never retry.','muted'));
  field(item,'Allow multiple instances','allow_multiple_instances',p.allow_multiple_instances??false,'checkbox');
  item.append(el('p','By default, the monitor blocks another managed instance of the same script or launcher, or the same EXE with identical arguments. Enable only for intentional concurrent instances.','muted'));
  const child=el('div',undefined,'arguments child-profile');
  child.append(el('h3','Child process (optional)','form-section'),
    el('p','Identify a long-running program started by this application, for example the EXE a batch file launches. Instance protection then also recognizes that program when it runs elsewhere. It never changes how the application is started.','muted'));
  const childLabel=el('label','Child program (EXE)');childLabel.htmlFor='edit-child-executable';
  const childExe=el('input');childExe.id=childLabel.htmlFor;childExe.dataset.child='executable';childExe.value=p.child?.executable??'';
  const childRow=el('div',undefined,'input-row');childRow.append(childExe);child.append(childLabel,childRow);
  child.append(el('p','Required arguments: each listed argument must appear in the program\'s arguments, in this order. Leave empty to match every instance of the program.','muted'));
  const addChildArg=withIcon(el('button','Add required argument'),'add');addChildArg.type='button';
  function childArg(value=''){
    const row=el('div',undefined,'arg-row'),input=el('input'),remove=withIcon(el('button','Remove'),'remove');
    input.value=value;input.dataset.childArg='1';input.setAttribute('aria-label','Required child argument');remove.type='button';
    remove.onclick=()=>{row.remove();editorDirty=true;reportDraft();};
    row.append(input,remove);child.insertBefore(row,addChildArg);return input;
  }
  child.append(addChildArg);for(const value of p.child?.args??[])childArg(value);
  addChildArg.onclick=()=>{childArg().focus();editorDirty=true;reportDraft();};
  const detect=el('button','Detect from running application');detect.type='button';detect.disabled=!running;
  const detected=el('select');detected.setAttribute('aria-label','Detected processes');detected.hidden=true;
  const useDetected=el('button','Use selected process');useDetected.type='button';useDetected.hidden=true;
  const detectHint=el('p',running?'Lists processes in this application\'s own job. Remove arguments that change between runs, such as ports or temporary paths.':'Start the application to detect its processes, or enter the program manually.','muted');
  let candidates=[];
  detect.onclick=()=>exclusive('Detecting processes of this application…',async()=>{
    candidates=await request('/api/processes/'+encodeURIComponent(p.id)+'/child-candidates','POST');
    detected.replaceChildren();
    candidates.forEach((c,i)=>{const option=el('option','PID '+c.pid+' · '+c.executable+(c.args.length?' '+c.args.join(' '):''));option.value=String(i);detected.append(option);});
    detected.hidden=useDetected.hidden=!candidates.length;
    detectHint.textContent=candidates.length?'Select the long-running program. The suggestion is saved only when you save.':'No other process is running in this application\'s job.';
  });
  useDetected.onclick=()=>{
    const c=candidates[Number(detected.value)];if(!c)return;
    childExe.value=c.executable;for(const row of child.querySelectorAll('.arg-row'))row.remove();
    for(const value of c.args)childArg(value);editorDirty=true;reportDraft();
  };
  child.append(detect,detected,useDetected,detectHint);
  item.append(child);
  if(running){
    const note=el('p','This application is running. Only its child process can be changed now; stop it to edit other settings.','note');
    item.prepend(note);
    for(const control of item.querySelectorAll('input,select,button'))if(!child.contains(control))control.disabled=true;
  }
  const batchNotice=el('p','Batch files cannot receive arguments directly. Remove all arguments or use an EXE.','muted note');item.append(batchNotice);
  const updateBatch=()=>{batchNotice.hidden=!/\.(bat|cmd)$/i.test(unquote(program.value.trim()));};
  const updateRuntime=()=>{
    const script=/\.(ps1|py)$/i.test(unquote(program.value.trim()));
    runtimeSection.hidden=!script;runtime.disabled=!script;runtime.required=script;
    choices.hidden=true;choose.hidden=true;
    hint.textContent=base.can_quit?'Select the exact interpreter executable. Original launch scripts are never changed.':(program.value.trim().toLowerCase().endsWith('.py')?'Protected service Python uses isolated mode and trusted paths. User site, script-directory imports and executable .pth hooks are not supported.':'Protected PowerShell requires trusted interpreter/module paths. Standard startup configuration is supported; custom module search overrides and unsupported startup settings are rejected. Execution policy remains in effect.');
  };
  // The supervisor's resolver builds the preview; configured arguments are
  // only counted, never echoed, because they may contain secrets.
  const preview=el('p','','muted path');preview.setAttribute('aria-live','polite');
  cwd.parentElement.after(preview);
  let previewTimer,previewEpoch=0;
  const updatePreview=()=>{
    clearTimeout(previewTimer);
    previewTimer=setTimeout(async()=>{
      const epoch=++previewEpoch,target=unquote(program.value.trim());
      if(!target){preview.textContent='';return;}
      const script=/\.(ps1|py)$/i.test(target),count=item.querySelectorAll('[data-arg]').length;
      try{
        const result=await request('/api/launch-preview','POST',{program:target,runtime:script?unquote(runtime.value.trim())||null:null});
        if(epoch===previewEpoch)preview.textContent='Runs: '+result.command_line+(count?' + '+count+(count===1?' argument':' arguments'):'');
      }catch(e){if(epoch===previewEpoch)preview.textContent='Launch preview: '+e.message;}
    },300);
  };
  for(const input of [program,runtime])input.addEventListener('input',updatePreview);
  args.addEventListener('click',updatePreview);
  program.addEventListener('input',()=>{updateBatch();updateRuntime();});
  updateBatch();updateRuntime();updatePreview();
  $('edit-processes').replaceChildren(item);return name;
}
function renderEditor(s,id,running=false){
  const p=id?s.process.find(p=>p.id===id):{id:crypto.randomUUID(),name:'',program:'',cwd:'',args:[],autostart:false,restart_policy:'never',allow_multiple_instances:false};
  if(!p)throw new Error('Application no longer exists. Your draft was not discarded.');
  clearDraft();base=s;editorId=id;editorRunning=running;canQuit(s);addEditor(p,running);
  $('editor-heading').textContent=id?'Edit application':'Add application';showPanel('editor');
}
function readEditor(){
  const item=$('edit-processes').firstElementChild;
  const value={id:item.dataset.id,args:Array.from(item.querySelectorAll('[data-arg]'),x=>x.value)};
  for(const input of item.querySelectorAll('[data-key]'))value[input.dataset.key]=input.type==='checkbox'?input.checked:unquote(input.value.trim());
  const childExe=unquote(item.querySelector('[data-child=executable]').value.trim());
  const childArgs=Array.from(item.querySelectorAll('[data-child-arg]'),x=>x.value).filter(x=>x!=='');
  if(childExe)value.child={executable:childExe,args:childArgs};
  else if(childArgs.length)throw new Error('Enter the child program or remove its required arguments.');
  const variables=Array.from(item.querySelectorAll('.env-row'),row=>[row.querySelector('[data-env-name]').value.trim(),row.querySelector('[data-env-value]').value]);
  const names=new Set();
  for(const [name] of variables){
    if(!name||name.includes('=')||names.has(name.toUpperCase()))throw new Error('Environment variable names must be nonempty and unique (case-insensitive).');
    names.add(name.toUpperCase());
  }
  value.env=Object.fromEntries(variables);
  if(!/\.(ps1|py)$/i.test(value.program))delete value.runtime;
  if(/\.(bat|cmd)$/i.test(value.program)&&value.args.length)throw new Error('Batch files require an empty argument list.');
  return value;
}
const payload=(s,process=s.process,port=s.port,debug=s.debug,terminal_retention_mib=s.terminal_retention_mib,open_dashboard_on_launch=s.open_dashboard_on_launch,stop_managed_on_exit=s.desktop?s.stop_managed_on_exit:undefined)=>({instance:s.instance,revision:s.revision,port,debug,terminal_retention_mib,open_dashboard_on_launch,stop_managed_on_exit,process});
let editorRunning=false;
// A stable running generation may change only its child profile.
async function isRunning(id){
  if(!id)return false;
  const item=(await request('/api/processes')).find(p=>p.id===id);
  return !!item&&!item.editable&&!!item.profile_editable;
}
async function openEditor(id=null){
  if(busy||!mayLeave())return;
  await exclusive('Loading application…',async()=>{
    const s=await request('/api/settings');
    renderEditor(s,id,await isRunning(id));notice('');
  });
}
$('editor-form').oninput=()=>{editorDirty=true;reportDraft();};
$('editor-form').onsubmit=e=>{
  e.preventDefault();
  exclusive('Saving application…',async()=>{
    const edited=readEditor(),process=base.process.slice();
    if(editorId){const i=process.findIndex(p=>p.id===editorId);if(i<0)throw new Error('Application no longer exists.');process[i]=edited;}else process.push(edited);
    const saved=await request('/api/settings','PUT',payload(base,process));
    const running=editorRunning;clearDraft();showPanel('process');
    const warnings=(saved.warnings??[]).join(' ');
    notice((running?'Child process saved. The running application was not interrupted.':'Application saved. It will remain stopped until started.')+(warnings?' '+warnings:''),warnings?'info':'success');
  });
};
$('reload-editor').onclick=()=>{
  if(busy||!mayLeave())return;
  exclusive('Reloading application…',async()=>{const s=await request('/api/settings');renderEditor(s,editorId,await isRunning(editorId));notice('Application reloaded.');});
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
