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
  exit:'<path d="M11 4H4v16h7M9 12h12m-5-5 5 5-5 5"/>',
  back:'<path d="m10 5-7 7 7 7M3 12h18"/>',
  check:'<path d="m5 12 4 4L19 6"/>',
  wait:'<circle cx="12" cy="12" r="9"/><path d="M12 6v6l4 2"/>',
  alert:'<circle cx="12" cy="12" r="9"/><path d="M12 7v6M12 16h.1"/>',
  unknown:'<circle cx="12" cy="12" r="9"/><path d="M9 9a3 3 0 1 1 4 3l-1 1v1m0 3h.1"/>',
  exited:'<path d="M5 12h14"/>',
  update:'<path d="M12 15V4M8 8l4-4 4 4M4 14v5a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-5"/>',
  download:'<path d="M12 4v11m-4-4 4 4 4-4M4 14v5a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-5"/>',
  terminal:'<rect x="3" y="4" width="18" height="16" rx="2"/><path d="m7 9 3 3-3 3M12 15h5"/>',
  tool:'<path d="M15 4a5 5 0 0 0-4.6 7L4 17.4 6.6 20l6.4-6.4A5 5 0 0 0 20 9l-3 3-3-1-1-3z"/>',
  clean:'<path d="m15 3-4 9M5 12h12l-1.5 9h-9zM9 16v5m3-5v5"/>',
  open:'<path d="M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5"/>',
  up:'<path d="m6 15 6-6 6 6"/>',
  down:'<path d="m6 9 6 6 6-6"/>'
};
// Mirrors src/config.rs ACTION_ICONS: configured actions name built-in entries only.
const actionIcons={start:'Start',restart:'Restart',update:'Update',download:'Download',terminal:'Terminal',tool:'Tool',clean:'Clean',folder:'Folder',settings:'Settings',logs:'Logs'};
const actionIcon=name=>Object.hasOwn(actionIcons,name)?name:'tool';
const actionActive=a=>!!a&&['starting','running','stopping'].includes(a.state);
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
for(const [id,name] of Object.entries({'show-processes':'apps','show-settings':'settings','show-service':'service','show-diagnostics':'logs','show-about':'info','quit':'exit','add-process':'add','cancel-editor':'back','reload-editor':'restart','reload-settings':'restart','refresh-service':'restart','monitor-log':'logs','refresh-log':'restart','copy-log':'copy','open-data':'folder'}))withIcon($(id),name);
for(const button of document.querySelectorAll('[data-service]')){
  const name={start:'start',stop:'stop',automatic:'settings',manual:'settings',remove:'remove','install-local':'add','install-dedicated':'add'}[button.dataset.service];
  if(name)withIcon(button,name);
}
function connection(text,state){$('connection').textContent=text;$('connection').dataset.state=state;}
const phases = {starting:'Starting',running:'Running', stopped:'Stopped', stopping:'Stopping', restart_wait:'Restart scheduled', exited:'Exited', failed:'Failed', unknown:'Unknown'};
let live=false, panel='process', base=null, lastSettings=null, editorId=null, selectedHistory=null, actionsAllowed=false, desktopMode=false;
const applicationRows=new Map();
let generalDirty=false, editorDirty=false, startupDirty=false, startupAvailable=false;
let busy=false, generation=0, timer, refreshing=false, pickerPending=false, closing=false;
const dirty=()=>generalDirty||editorDirty||startupDirty;
const el=(tag,text,cls)=>{const n=document.createElement(tag);if(text!==undefined)n.textContent=text;if(cls)n.className=cls;return n;};
function notice(text,kind='info'){
  $('message').textContent=text;$('message').dataset.kind=kind;$('message').hidden=!text;
}
class HttpError extends Error{constructor(status,text){super(text||'HTTP '+status);this.status=status;}}
async function request(path,method='GET',body,signal=AbortSignal.timeout(8000)){
  const res=await fetch(path,{method,headers:body===undefined?{}:{'Content-Type':'application/json'},body:body===undefined?undefined:JSON.stringify(body),cache:'no-store',credentials:'omit',signal});
  if(!res.ok)throw new HttpError(res.status,await res.text());
  const data=await res.json();
  if(path==='/api/settings')lastSettings=data;
  return data;
}
function connected(){
  connection('Connected','connected');$('dashboard').hidden=false;resumeConsoles();
}
function disconnected(error){
  // Keep the detached rows (and their expansion intent) across transient
  // failures. No renderer or stream survives disconnection.
  closeAllConsoles();
  connection('Disconnected','warning');
  $('processes').replaceChildren(el('p','Status unavailable. Reconnect or wait for the monitor.','empty'));
  for(const id of ['running','total','attention'])$(id).textContent='—';
}
function schedule(){
  clearTimeout(timer);
  if(live&&!busy&&!closing)timer=setTimeout(refresh,2000);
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
// Configured actions exist only in desktop/foreground mode (never the service).
function canQuit(s){$('quit').hidden=!s.can_quit;actionsAllowed=!!s.can_quit;desktopMode=!!s.desktop;}
function resolveWebUrl(raw){
  const s=(raw??'').trim();
  if(!s||/[\u0000-\u0020\u007f\s]/.test(s))return null;
  if(s.startsWith(':')){
    const m=s.match(/^:(\d{1,5})(\/[^\s]*)?$/);
    if(!m)return null;
    const port=Number(m[1]);
    if(port<1||port>65535)return null;
    const path=m[2]||'';
    if(path.startsWith('//'))return null;
    const h=location.hostname;
    const host=h.includes(':')&&!h.startsWith('[')?'['+h+']':h;
    return 'http://'+host+':'+port+(path||'/');
  }
  if(/^https?:\/\//i.test(s)){
    try{
      const auth=s.slice(s.indexOf('://')+3).split(/[/?#]/,1)[0];
      if(auth.includes('@'))return null;
      const u=new URL(s);
      if((u.protocol==='http:'||u.protocol==='https:')&&!u.username&&!u.password&&u.hostname)return u.href;
    }catch{}
  }
  return null;
}
// One user operation owns the view and all mutable controls at a time.
// Polling is read-only and generation-fenced; old replies cannot restore stale UI.
// Failed navigation or a failed save never clears the existing draft.
async function exclusive(label,work){
  if(busy||closing)return;
  busy=true;generation++;clearTimeout(timer);
  const focus=document.activeElement;
  $('dashboard').inert=true;
  $('operation').textContent=label;$('operation').hidden=false;
  try{await work();}
  catch(e){notice(e.message||String(e),'error');}
  finally{
    busy=false;$('dashboard').inert=false;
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
    if(!row.isConnected||root.hidden||panel!=='process'||!live||closing||document.hidden||$('dashboard').hidden||$('connection').dataset.state!=='connected')return;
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
  const webLink=withIcon(el('a','Open Web UI','control-link'),'open');
  webLink.target='_blank';webLink.rel='noopener noreferrer';webLink.hidden=true;
  controls.append(webLink);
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
  const openFolder=actionButton('folder','Open working folder',()=>exclusive('Opening working folder…',async()=>{
    await request('/api/processes/'+encodeURIComponent(id)+'/open-folder','POST');
    notice('Opened working folder for '+appName+'.','success');
  }),'',true);
  const edit=actionButton('edit','Edit',()=>openEditor(id),'',true);
  const duplicate=actionButton('copy','Duplicate',()=>duplicateApplication(id),'',true);
  const moveUp=actionButton('up','Move up',()=>moveApplication(id,-1,moveUp),'',true);
  const moveDown=actionButton('down','Move down',()=>moveApplication(id,1,moveDown),'',true);
  const remove=actionButton('remove','Remove',()=>removeApplication(id),'danger',true);
  // Configured actions: the first two inline, all of them in the Actions
  // menu (inline duplicates are hidden there on wide screens, and inline
  // buttons on narrow ones). Status stays separate from the process phase.
  const actionBox=el('div',undefined,'action-controls');actionBox.hidden=true;
  const menuWrap=el('div',undefined,'action-menu');
  const menuButton=withIcon(el('button','Actions','action-menu-button'),'chevron');menuButton.type='button';
  const menu=el('div',undefined,'action-menu-list');menu.id='application-actions-'+id;menu.setAttribute('role','menu');menu.hidden=true;
  menuButton.setAttribute('aria-haspopup','menu');menuButton.setAttribute('aria-expanded','false');menuButton.setAttribute('aria-controls',menu.id);
  menuWrap.append(menuButton,menu);
  controls.append(actionBox);
  // The live region stays in the card (empty when idle) so its first text is announced.
  const runBox=el('div',undefined,'action-run');
  const runStatus=el('p',undefined,'action-status');runStatus.setAttribute('aria-live','polite');
  const stopRun=withIcon(el('button','Stop action'),'stop');stopRun.type='button';stopRun.hidden=true;
  const viewRun=withIcon(el('button','View action output'),'logs');viewRun.type='button';viewRun.hidden=true;
  runBox.append(runStatus,stopRun,viewRun);info.append(runBox);
  let actionKey=null,actionList=[],lastRun=null,appName='';
  const items=()=>[...menu.querySelectorAll('[role=menuitem]')].filter(n=>n.getClientRects().length);
  function closeMenu(restore){
    if(menu.hidden)return;
    menu.hidden=true;menuButton.setAttribute('aria-expanded','false');
    if(restore)menuButton.focus();
  }
  function openMenu(last=false){
    menu.hidden=false;menuButton.setAttribute('aria-expanded','true');
    const list=items();(last?list.at(-1):list[0])?.focus();
  }
  menuButton.onclick=()=>{if(menu.hidden)openMenu();else closeMenu(true);};
  menuButton.onkeydown=e=>{
    if(e.key==='ArrowDown'||e.key==='ArrowUp'){e.preventDefault();openMenu(e.key==='ArrowUp');}
  };
  menu.onkeydown=e=>{
    const list=items(),at=list.indexOf(document.activeElement);
    let next=null;
    if(e.key==='ArrowDown')next=list[(at+1)%list.length];
    else if(e.key==='ArrowUp')next=list[(at-1+list.length)%list.length];
    else if(e.key==='Home')next=list[0];
    else if(e.key==='End')next=list.at(-1);
    else if(e.key==='Escape'){e.preventDefault();closeMenu(true);return;}
    else if(e.key==='Tab'){closeMenu(false);return;}
    if(next){e.preventDefault();next.focus();}
  };
  menuWrap.addEventListener('focusout',e=>{if(!menuWrap.contains(e.relatedTarget))closeMenu(false);});
  function runConfigured(a,fromMenu){
    if(fromMenu)closeMenu(true);
    if(busy)return;
    if(a.confirm_before_run&&!confirm('Run action "'+a.name+'" for '+appName+'?'+(a.requires_app_stopped?' It requires the application to be stopped; it does not stop it.':'')))return;
    exclusive('Starting action '+a.name+'…',async()=>{
      await request('/api/processes/'+encodeURIComponent(id)+'/actions/'+encodeURIComponent(a.id)+'/run','POST');
      notice('Action '+a.name+' started. Its status is shown on '+appName+'.');
    });
  }
  function buildActions(list){
    closeMenu(false);
    const inline=list.slice(0,2).map(a=>{
      const button=withIcon(el('button',a.name,'action-inline'),actionIcon(a.icon));button.type='button';
      button.dataset.actionId=a.id;button.setAttribute('aria-label',a.name+' (action)');
      button.onclick=()=>runConfigured(a,false);return button;
    });
    menu.replaceChildren(...list.map((a,i)=>{
      const item=withIcon(el('button',a.name),actionIcon(a.icon));item.type='button';item.tabIndex=-1;
      item.setAttribute('role','menuitem');item.dataset.actionId=a.id;
      if(i<2)item.classList.add('action-duplicate');
      item.onclick=()=>{if(item.getAttribute('aria-disabled')!=='true')runConfigured(a,true);};
      return item;
    }));
    menuWrap.classList.toggle('action-menu-narrow-only',list.length<=2);
    actionBox.replaceChildren(...inline,menuWrap);
    actionBox.hidden=!list.length;
  }
  stopRun.onclick=()=>{
    const a=lastRun;if(busy||!a)return;
    if(!confirm('Stop action "'+a.name+'" and forcibly terminate its process tree? '+appName+' is not affected.'))return;
    exclusive('Stopping action '+a.name+'…',async()=>{
      await request('/api/processes/'+encodeURIComponent(id)+'/actions/'+encodeURIComponent(a.id)+'/stop','POST');
      notice('Stop requested for action '+a.name+'.');
    });
  };
  viewRun.onclick=()=>{if(lastRun?.session)openActionOutput(lastRun.session);};
  function updateActions(p){
    appName=p.name;
    const list=actionsAllowed?(p.actions??[]):[];
    const key=JSON.stringify(list);
    if(key!==actionKey){actionKey=key;actionList=list;buildActions(list);}
    menu.setAttribute('aria-label','Actions for '+p.name);
    const run=actionsAllowed?p.action??null:null,active=actionActive(run);lastRun=run;
    for(const node of actionBox.querySelectorAll('[data-action-id]')){
      const a=actionList.find(a=>a.id===node.dataset.actionId);
      const why=active?'Wait for '+run.name+' to finish or stop it':a?.requires_app_stopped?'Requires '+p.name+' to be stopped (it is not stopped automatically)':'';
      if(node.getAttribute('role')==='menuitem'){if(active)node.setAttribute('aria-disabled','true');else node.removeAttribute('aria-disabled');}
      else node.disabled=active;
      node.title=a?a.name+(why?' — '+why:''):'';
    }
    runBox.classList.toggle('idle',!run);
    if(!run){setText(runStatus,'');delete runStatus.dataset.result;stopRun.hidden=viewRun.hidden=true;return;}
    const code=run.exit_code==null?'':' · exit code '+run.exit_code;
    const text={starting:'starting…',running:'running',stopping:'stopping…',succeeded:'succeeded'+code,
      failed:'failed'+code+(run.error?' · '+run.error:''),stopped:'stopped'+code}[run.state]??run.state;
    setText(runStatus,'Action '+run.name+': '+text);
    runStatus.dataset.result=run.state;
    stopRun.hidden=!active;stopRun.disabled=run.state==='stopping';
    viewRun.hidden=!run.session;
  }
  top.append(info,controls);row.append(top,root);
  let phase=null;
  function setText(node,value){if(node.textContent!==value)node.textContent=value;}
  function update(p,index=0,total=1){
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
    moveUp.disabled=index===0;
    moveDown.disabled=index>=total-1;
    moveUp.setAttribute('aria-label','Move '+p.name+' up');moveUp.title='Move '+p.name+' up';
    moveDown.setAttribute('aria-label','Move '+p.name+' down');moveDown.title='Move '+p.name+' down';
    const href=p.phase==='running'&&p.web_url?resolveWebUrl(p.web_url):null;
    if(href){webLink.href=href;webLink.hidden=false;webLink.title='Open Web UI ('+href+')';}
    else{webLink.hidden=true;webLink.removeAttribute('href');webLink.removeAttribute('title');}
    openFolder.hidden=!desktopMode;
    updateActions(p);
    terminalLabel=p.name+' — read-only application terminal';
    if(viewer)root.querySelector('[data-console=terminal]').setAttribute('aria-label',terminalLabel);
  }
  return {row,root,toggle,open,close,update,moveUp,moveDown};
}
function render(items){
  $('running').textContent=items.filter(p=>p.phase==='running').length;
  $('total').textContent=items.length;
  $('attention').textContent=items.filter(p=>['failed','unknown','restart_wait'].includes(p.phase)).length;
  const ids=new Set(items.map(p=>p.id));
  for(const [id,record] of applicationRows){
    if(!ids.has(id)){record.close();record.row.remove();applicationRows.delete(id);}
  }
  const rows=items.map((p,i)=>{
    let record=applicationRows.get(p.id);
    if(!record){record=createApplicationRow(p.id);applicationRows.set(p.id,record);}
    record.update(p,i,items.length);return record.row;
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
  if(!live||busy||closing)return;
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
async function connect(initial=null){
  live=true;
  await exclusive('Connecting…',async()=>{
    const s=await request('/api/settings');
    const rows=await request('/api/processes');
    canQuit(s);render(rows);connected();
    $('separate-session').hidden=!s.separate_desktop;
    notice('Connected.');
    if(['settings','service','diagnostics','about'].includes(initial))await loadView(initial);
  });
}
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
// Native Windows selection dialog for a path field (desktop only).
function browseButton(label,kind,input){
  const b=withIcon(el('button',label),'folder');b.type='button';input.parentElement.append(b);
  b.onclick=()=>exclusive('Waiting for the native Windows selection dialog…',async()=>{
    pickerPending=true;
    try{
      const result=await request('/api/picker/'+kind,'POST',undefined,new AbortController().signal);
      if(result.path!==null){input.value=result.path;input.dispatchEvent(new Event('input',{bubbles:true}));}
    }finally{pickerPending=false;}
  });
  return b;
}
// Stable action ID from the display name of a new action: [a-z0-9-], 1–48, unique per application.
function actionSlug(name,taken){
  const stem=name.normalize('NFKD').replace(/[\u0300-\u036f]/g,'').toLowerCase().replace(/[^a-z0-9]+/g,'-').replace(/^-+|-+$/g,'').slice(0,48).replace(/-+$/,'')||'action';
  let id=stem;
  for(let n=2;taken.has(id);n++){const suffix='-'+n;id=stem.slice(0,48-suffix.length).replace(/-+$/,'')+suffix;}
  return id;
}
let actionSeq=0;
// Compact per-application action list; definitions are validated again by the server.
function actionsEditor(p){
  const section=el('div',undefined,'arguments actions-editor');
  section.append(el('h3','Actions (optional)','form-section'),
    el('p','Commands you can run for this application from its card, for example an update or cleanup script. Each run has its own status and retained output, separate from the application console. Actions are available only in the desktop monitor, not in the Windows service.','muted'));
  const list=el('ol',undefined,'action-list');list.setAttribute('aria-label','Configured actions');
  const announce=el('p','','muted action-announce');announce.setAttribute('aria-live','polite');
  const add=withIcon(el('button','Add action'),'add');add.type='button';
  const changed=()=>{editorDirty=true;reportDraft();};
  function refreshOrder(){
    const rows=[...list.children];
    rows.forEach((row,i)=>{row.moveUp.disabled=i===0;row.moveDown.disabled=i===rows.length-1;});
    add.disabled=rows.length>=16;
  }
  function move(row,delta,button){
    const rows=[...list.children],at=rows.indexOf(row),to=at+delta;
    if(to<0||to>=rows.length)return;
    if(delta<0)list.insertBefore(row,rows[to]);else list.insertBefore(row,rows[to].nextSibling);
    refreshOrder();changed();
    announce.textContent=row.label()+' moved to position '+(to+1)+' of '+rows.length+'.';
    (button.disabled?(delta<0?row.moveDown:row.moveUp):button).focus();
  }
  function actionRow(a){
    const n=++actionSeq,row=el('li',undefined,'action-item');row.dataset.actionId=a.id??'';
    const fieldId=key=>'action-'+n+'-'+key;
    const input=(parent,label,key,value)=>{
      const title=el('label',label);title.htmlFor=fieldId(key);
      const node=el('input');node.id=title.htmlFor;node.dataset.actionKey=key;node.value=value??'';
      const line=el('div',undefined,'input-row');line.append(node);parent.append(title,line);return node;
    };
    const check=(parent,label,key,value)=>{
      const node=el('input');node.type='checkbox';node.id=fieldId(key);node.dataset.actionKey=key;node.checked=!!value;
      const wrapper=el('label',undefined,'check');wrapper.htmlFor=node.id;wrapper.append(node,document.createTextNode(label));parent.append(wrapper);return node;
    };
    const head=el('div',undefined,'action-head'),preview=el('span',undefined,'action-title'),title=el('span');
    const details=el('details');details.open=!a.id;
    const summary=el('summary','Details');details.append(summary);
    const name=input(details,'Action name','name',a.name);name.maxLength=64;
    row.label=()=>name.value.trim()||'New action';
    const iconLabel=el('label','Icon');iconLabel.htmlFor=fieldId('icon');
    const picker=el('select');picker.id=iconLabel.htmlFor;picker.dataset.actionKey='icon';
    for(const [key,label] of Object.entries(actionIcons)){const option=el('option',label);option.value=key;picker.append(option);}
    picker.value=actionIcon(a.icon??'tool');details.append(iconLabel,picker);
    const program=input(details,'Program (EXE, BAT, CMD, PS1, PY)','program',a.program);
    const runtimeBox=el('div');
    const runtime=input(runtimeBox,'Interpreter executable','runtime',a.runtime);
    const runtimeHint=el('p','Select the exact interpreter executable.','muted');runtimeBox.append(runtimeHint);
    const discover=el('button','Find interpreters for this action');discover.type='button';
    const choices=el('select');choices.setAttribute('aria-label','Available action interpreters');choices.hidden=true;
    const choose=el('button','Use selected action interpreter');choose.type='button';choose.hidden=true;
    if(base.can_quit)runtimeBox.append(discover,choices,choose);
    discover.onclick=()=>exclusive('Looking for installed interpreters…',async()=>{
      const candidates=await request('/api/runtime-candidates','POST',{target:unquote(program.value.trim())});
      choices.replaceChildren(...candidates.map(path=>{const option=el('option',path);option.value=path;return option;}));
      choices.hidden=choose.hidden=!candidates.length;
      runtimeHint.textContent=candidates.length?'Select the intended interpreter. The saved path will not change automatically.':'No interpreter found. Enter its absolute path or browse manually.';
    });
    choose.onclick=()=>{if(choices.value){runtime.value=choices.value;runtime.dispatchEvent(new Event('input',{bubbles:true}));}};
    details.append(runtimeBox);
    const cwd=input(details,'Working directory','cwd',a.cwd);
    if(base.desktop){browseButton('Browse action program…','file',program);browseButton('Browse action interpreter…','runtime',runtime);browseButton('Browse action folder…','folder',cwd);}
    let suggested=parentDirectory(a.program||'');if(cwd.value!==suggested)suggested=null;
    program.addEventListener('input',()=>{
      if(!cwd.value||cwd.value===suggested){const next=parentDirectory(program.value);if(next){cwd.value=next;suggested=next;}}
      update();
    });
    program.onchange=()=>{program.value=unquote(program.value.trim());};
    cwd.addEventListener('input',()=>{suggested=null;});
    const args=el('div',undefined,'action-args');args.append(el('p','Arguments, one field each (EXE, PS1 or PY)','muted'));
    const addArg=withIcon(el('button','Add action argument'),'add');addArg.type='button';
    const arg=(value='')=>{
      const line=el('div',undefined,'arg-row'),node=el('input'),remove=withIcon(el('button','Remove'),'remove');
      node.value=value;node.dataset.actionArg='1';node.setAttribute('aria-label','Action argument');remove.type='button';
      remove.setAttribute('aria-label','Remove action argument');
      remove.onclick=()=>{line.remove();changed();addArg.focus();};
      line.append(node,remove);args.insertBefore(line,addArg);return node;
    };
    args.append(addArg);for(const value of a.args??[])arg(value);
    addArg.onclick=()=>{arg().focus();changed();};
    const batch=el('p','Batch files cannot receive arguments directly. Remove all arguments or use an EXE.','muted note');
    details.append(args,batch);
    check(details,'Require managed app stopped','requires_app_stopped',a.requires_app_stopped);
    details.append(el('p','The action is refused while this application is running, starting or stopping in Process Monitor. It does not stop the application, and it does not detect copies started outside Process Monitor.','muted'));
    check(details,'Ask before running','confirm_before_run',a.confirm_before_run);
    const moveUp=el('button','Move up'),moveDown=el('button','Move down'),remove=withIcon(el('button','Remove action','danger'),'remove');
    for(const b of [moveUp,moveDown,remove])b.type='button';
    row.moveUp=moveUp;row.moveDown=moveDown;
    moveUp.onclick=()=>move(row,-1,moveUp);moveDown.onclick=()=>move(row,1,moveDown);
    remove.onclick=()=>{
      const next=row.nextElementSibling??row.previousElementSibling;
      const label=row.label();row.remove();refreshOrder();changed();
      announce.textContent=label+' removed.';
      (next?.querySelector('summary')??add).focus();
    };
    const tools=el('div',undefined,'controls');tools.append(moveUp,moveDown,remove);
    head.append(preview,tools);row.append(head,details);
    function update(){
      const label=row.label();
      preview.replaceChildren(icon(actionIcon(picker.value)),title);title.textContent=label;
      moveUp.setAttribute('aria-label','Move '+label+' up');moveDown.setAttribute('aria-label','Move '+label+' down');
      remove.setAttribute('aria-label','Remove action '+label);
      summary.setAttribute('aria-label','Details of '+label);
      const target=unquote(program.value.trim()),script=/\.(ps1|py)$/i.test(target);
      runtimeBox.hidden=!script;
      batch.hidden=!/\.(bat|cmd)$/i.test(target);
    }
    name.addEventListener('input',update);picker.addEventListener('input',update);
    update();list.append(row);return name;
  }
  for(const a of p.action??[])actionRow(a);
  add.onclick=()=>{actionRow({}).focus();refreshOrder();changed();};
  section.append(list,add,announce);refreshOrder();
  return section;
}
function readActions(item){
  const rows=[...item.querySelectorAll('.action-item')];
  if(rows.length>16)throw new Error('An application can have at most 16 actions.');
  const taken=new Set(rows.map(row=>row.dataset.actionId).filter(Boolean));
  return rows.map((row,i)=>{
    const get=key=>row.querySelector('[data-action-key='+key+']');
    const name=get('name').value.trim(),label='Action '+(i+1)+(name?' ('+name+')':'');
    const fail=text=>{row.querySelector('details').open=true;return new Error(label+': '+text);};
    if(!name||[...name].length>64)throw fail('enter a name of 1–64 characters.');
    let id=row.dataset.actionId;
    if(!id){id=actionSlug(name,taken);taken.add(id);}
    const value={id,name,icon:actionIcon(get('icon').value),program:unquote(get('program').value.trim()),cwd:unquote(get('cwd').value.trim()),
      args:Array.from(row.querySelectorAll('[data-action-arg]'),x=>x.value),
      requires_app_stopped:get('requires_app_stopped').checked,confirm_before_run:get('confirm_before_run').checked};
    if(!value.program)throw fail('enter the program.');
    if(!value.cwd)throw fail('enter the working directory.');
    if(/\.(ps1|py)$/i.test(value.program)){
      value.runtime=unquote(get('runtime').value.trim());
      if(!value.runtime)throw fail('select the interpreter executable.');
    }
    if(/\.(bat|cmd)$/i.test(value.program)&&value.args.length)throw fail('batch files require an empty argument list.');
    return value;
  });
}
function addEditor(p,running=false){
  const item=el('fieldset',undefined,'edit-item');item.dataset.id=p.id;
  item.append(el('h3','Application identity'));
  const name=field(item,'Display name','name',p.name);
  const webUrl=field(item,'Web UI URL or :port (optional)','web_url',p.web_url);
  webUrl.required=false;webUrl.placeholder='http://127.0.0.1:8188/ or :8188';
  item.append(el('p','Shown as an Open Web UI link while the application is running. A :port/path value uses the current dashboard host.','muted'));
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
    for(const [label,kind,input] of [['Browse application…','file',program],['Browse interpreter…','runtime',runtime],['Browse folder…','folder',cwd]])browseButton(label,kind,input);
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
  // The service neither runs nor configures actions (PRODUCT.md §1/§2).
  if(actionsAllowed)item.append(actionsEditor(p));
  if(running==='action'){
    item.prepend(el('p','An action of this application is running. Wait for it to finish or stop it before editing.','note'));
    for(const control of item.querySelectorAll('input,select,button'))control.disabled=true;
  }else if(running){
    const note=el('p','This application is running. Only its child process can be changed now; stop it to edit other settings and actions.','note');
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
  clearDraft();base=s;editorId=id;editorRunning=running===true;canQuit(s);addEditor(p,running);
  $('editor-heading').textContent=id?'Edit application':'Add application';showPanel('editor');
}
function readEditor(){
  const item=$('edit-processes').firstElementChild;
  const value={id:item.dataset.id,args:Array.from(item.querySelectorAll('[data-arg]'),x=>x.value)};
  for(const input of item.querySelectorAll('[data-key]'))value[input.dataset.key]=input.type==='checkbox'?input.checked:unquote(input.value.trim());
  if(!value.web_url)delete value.web_url;
  else if(!resolveWebUrl(value.web_url))throw new Error('Enter a valid http://, https:// or :port Web UI address without credentials.');
  else if(/^https?:\/\//i.test(value.web_url))value.web_url=value.web_url.replace(/^https?:\/\//i,m=>m.toLowerCase());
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
  // Outside desktop/foreground mode existing actions are kept unchanged.
  const actions=actionsAllowed?readActions(item):base.process.find(p=>p.id===value.id)?.action??[];
  if(actions.length)value.action=actions;
  return value;
}
const payload=(s,process=s.process,port=s.port,debug=s.debug,terminal_retention_mib=s.terminal_retention_mib,open_dashboard_on_launch=s.open_dashboard_on_launch,stop_managed_on_exit=s.desktop?s.stop_managed_on_exit:undefined,network_access=s.network_access)=>({instance:s.instance,revision:s.revision,port,network_access,debug,terminal_retention_mib,open_dashboard_on_launch,stop_managed_on_exit,process});
let editorRunning=false;
// A stable running generation may change only its child profile.
// 'action' locks the whole editor while one of the application's actions runs.
async function isRunning(id){
  if(!id)return false;
  const item=(await request('/api/processes')).find(p=>p.id===id);
  if(item&&actionActive(item.action))return 'action';
  return !!item&&!item.editable&&!!item.profile_editable;
}
async function openEditor(id=null){
  if(busy||!mayLeave())return;
  await exclusive('Loading application…',async()=>{
    const s=await request('/api/settings');
    renderEditor(s,id,await isRunning(id));notice('');
  });
}
async function duplicateApplication(id){
  if(busy||!mayLeave())return;
  await exclusive('Loading application…',async()=>{
    const s=await request('/api/settings'),src=s.process.find(p=>p.id===id);
    if(!src)throw new Error('Application no longer exists. Your draft was not discarded.');
    const copy={...src,id:crypto.randomUUID(),name:src.name+' (Copy)',autostart:false,
      args:[...(src.args??[])],env:{...(src.env??{})},
      child:src.child?{executable:src.child.executable,args:[...(src.child.args??[])]}:undefined,
      action:(src.action??[]).map(a=>({...a,id:crypto.randomUUID(),args:[...(a.args??[])]}))};
    clearDraft();base=s;editorId=null;editorRunning=false;canQuit(s);addEditor(copy,false);
    editorDirty=true;reportDraft();
    $('editor-heading').textContent='Add application';showPanel('editor');notice('');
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
async function moveApplication(id,delta,button){
  if(busy)return;
  let targetFocus=button;
  await exclusive('Reordering applications…',async()=>{
    const s=lastSettings??await request('/api/settings');
    const process=s.process.slice(),at=process.findIndex(p=>p.id===id),to=at+delta;
    if(at<0)throw new Error('Application no longer exists.');
    if(to<0||to>=process.length)return;
    const [moved]=process.splice(at,1);
    process.splice(to,0,moved);
    const saved=await request('/api/settings','PUT',payload(s,process));
    if(base&&!dirty()&&base.instance===saved.instance)base=saved;
    render(await request('/api/processes'));
    const record=applicationRows.get(id);
    if(record){
      const primary=delta<0?record.moveUp:record.moveDown;
      const fallback=delta<0?record.moveDown:record.moveUp;
      targetFocus=primary.disabled?fallback:primary;
    }
    notice(moved.name+' moved to position '+(to+1)+' of '+process.length+'.','success');
  });
  if(targetFocus?.isConnected&&!targetFocus.disabled)targetFocus.focus({preventScroll:true});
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
  $('port').value=s.port;$('port').min=s.can_quit?'0':'1';$('network-access').checked=s.network_access;$('debug').checked=s.debug;$('terminal-retention').value=s.terminal_retention_mib;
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
  $('network-status').hidden=!s.network_active;
  $('network-addresses').replaceChildren(...s.addresses.map(url=>el('li',url)));
  const network=s.network_active?' · Network access on':s.network_access?' · '+(s.separate_desktop?'Network access is not used by separate sessions':'Network access applies after restart'):'';
  $('port-status').textContent='Active endpoint: http://127.0.0.1:'+s.active_port+' · '+(s.separate_desktop?'Separate session · saved preference '+(s.port||'Automatic'):s.port===0?'Automatic port':s.port===s.active_port?'Fixed port':'Preferred port '+s.port+' unavailable at startup or not yet applied.')+network;
}
$('settings-form').oninput=()=>{generalDirty=true;reportDraft();};
// Network access needs a fixed port: suggest the current one.
$('network-access').onchange=()=>{if($('network-access').checked&&Number($('port').value)===0)$('port').value=base.active_port;};
$('settings-form').onsubmit=e=>{
  e.preventDefault();
  exclusive('Saving preferences…',async()=>{
    const s=await request('/api/settings','PUT',payload(base,base.process,Number($('port').value),$('debug').checked,Number($('terminal-retention').value),$('open-dashboard-on-launch').checked,base.desktop?$('stop-managed-on-exit').checked:undefined,$('network-access').checked));
    base=s;generalDirty=false;portStatus(s);notice('Settings saved. Port, network access, diagnostic level, terminal retention and launch preference apply after restart.','success');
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
  const res=await fetch(endpoint,{method:'POST',cache:'no-store',credentials:'omit'});
  if(res.status===429)throw new Error('Another export is in progress. Finish it or retry after its grant expires.');
  if(!res.ok)throw new Error('Transcript unavailable (HTTP '+res.status+')');
  if(res.status===204){notice('No transcript yet.');return;}
  const {url}=await res.json();
  if(!/^\/api\/console\/grant\/[a-f0-9]{64}$/.test(url))throw new Error('Invalid download authorization');
  const a=el('a');a.href=url;a.download=name;a.click();
}

const consoleDependencies={el,notice,exclusive,nativeDownload,isLive:()=>live};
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
    // Action runs are distinct sessions labelled with action and parent application.
    const label=record.action_id?'Action '+record.action_name+' · '+record.app_name:record.app_name;
    const option=el('option',label+' · '+new Date(record.started_ms).toLocaleString()+' · '+record.recording);
    option.value=record.id;select.append(option);
  }
  select.value=selectedHistory||'';
}
$('terminal-history').onchange=()=>selectHistory($('terminal-history').value||null);
// Open a retained action session in the existing history viewer.
async function openActionOutput(session){
  if(busy||!mayLeave())return;
  await exclusive('Loading action output…',async()=>{
    await loadView('diagnostics');notice('');
    const select=$('terminal-history');
    if(![...select.options].some(o=>o.value===session))throw new Error('This action output is no longer retained.');
    select.value=session;selectHistory(session);
  });
}
function selectHistory(value){
  closeConsole();selectedHistory=value;
  $('diagnostic-log').hidden=!!selectedHistory;
  historyRoot.hidden=!selectedHistory;
  $('refresh-log').hidden=$('copy-log').hidden=!!selectedHistory;
  $('log-title').textContent=selectedHistory?'Terminal history':'Diagnostics';
  historyViewer.processState(selectedHistory?'Historical session · independent of current process state':'');
  openConsole();
}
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
    await request('/api/quit?stop_managed_on_exit='+stop,'POST');closing=true;live=false;closeAllConsoles(true);clearDraft();$('dashboard').hidden=true;$('separate-session').hidden=true;
    connection('Exit requested','warning');notice(stop?'Exit requested. Process Monitor will stop its managed applications and exit.':'Exit requested. Active applications remain supervised in the background. Open the EXE again to reconnect.');
  });
};
window.addEventListener('beforeunload',event=>{if(dirty()||busy||pickerPending){event.preventDefault();event.returnValue='';}});
const initialView=new URLSearchParams(location.search).get('view');
if(location.hash||location.search)history.replaceState(null,'',location.pathname+(['settings','service','diagnostics','about'].includes(initialView)?'?view='+initialView:''));
connect(initialView);
