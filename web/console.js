// One implementation, independent state and lifecycle for each mounted viewer.
let consoleAssets;
function terminalAssets(){
  if(!consoleAssets){
    const css=document.createElement('link');css.rel='stylesheet';css.href='/xterm.css';
    const ready=new Promise((resolve,reject)=>{css.onload=resolve;css.onerror=()=>reject(new Error('Terminal stylesheet unavailable'));});
    document.head.append(css);
    consoleAssets=Promise.all([import('/xterm.js'),ready]).catch(e=>{css.remove();consoleAssets=null;throw e;});
  }
  return consoleAssets;
}
export function cloneConsole(){return document.getElementById('console-template').content.firstElementChild.cloneNode(true);}
export function createConsole(root,selection,visible,{el,notice,exclusive,nativeDownload,getToken}){
  const node=role=>root.querySelector('[data-console="'+role+'"]');
  const defaultFontSize=root.classList.contains('inline-console')?11:13;
  let consoleSession=null,terminalFontSize=defaultFontSize;
  function closeConsole(){
    const old=consoleSession;consoleSession=null;
    if(old){old.controller?.abort();old.term?.dispose();}
    node('terminal').replaceChildren();
    root.dataset.connection='closed';
    node('status').textContent='Not connected';
    delete node('status').dataset.replayComplete;
    delete node('status').dataset.renderedBytes;
    node('search-status').textContent='';
    node('search').value='';
    node('fullscreen').textContent='Full screen';
  }
  function consoleVisible(){return visible()&&!root.hidden&&!!getToken()&&!document.hidden;}
  async function openConsole(){
    if(!consoleVisible()||consoleSession)return;
    const controller=new AbortController();
    const session={controller,term:null,follow:true,...selection(),sessionId:null};
    consoleSession=session;
    const signal=controller.signal,active=()=>consoleSession===session&&!signal.aborted;
    root.dataset.connection='connecting';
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
      const endpoint=session.history?'/api/console/sessions/'+encodeURIComponent(session.history)+'/stream':'/api/processes/'+encodeURIComponent(session.id)+'/console';
      const res=await fetch(endpoint,{
        headers:{Authorization:'Bearer '+getToken()},cache:'no-store',credentials:'omit',signal});
      if(!active())return;
      if(res.status===429)throw new Error('Three console viewers are already in use. Close another console, then reconnect.');
      if(!res.ok||!res.body)throw new Error('Console unavailable (HTTP '+res.status+')');
      let term=newParser();
      root.dataset.connection='streaming';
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
          if(session.follow){term.scrollToBottom();}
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
      if(active()){
        root.dataset.connection=ended?'ended':'disconnected';
        if(!ended)node('status').textContent='Disconnected · reconnect to resume';
      }
    }catch(e){
      if(active()){
        node('status').textContent='Console unavailable: '+(e.message||String(e));
        root.dataset.connection='error';
        controller.abort();
      }
    }finally{
      // A completed or failed transport no longer owns resources. Keep the
      // parsed output available until explicit reconnect or unmount.
      if(consoleSession===session)session.controller=null;
    }
  }
  function updateTerminalZoom(){
    node('zoom-reset').textContent=Math.round(terminalFontSize/defaultFontSize*100)+'%';
    node('zoom-out').disabled=terminalFontSize<=10;
    node('zoom-in').disabled=terminalFontSize>=24;
    if(consoleSession?.term)consoleSession.term.options.fontSize=terminalFontSize;
  }
  function terminalZoom(delta){terminalFontSize=Math.max(10,Math.min(24,delta===0?defaultFontSize:terminalFontSize+delta));updateTerminalZoom();}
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
      t.select(start,row,last.x+last.width-start);t.scrollToLine(row);
      s.lastSearch={query:q,row};
      node('search-status').textContent='Match in displayed row '+(row+1)+' · follow paused';
      return;
    }
    node('search-status').textContent='No match in displayed terminal rows.';
  };
  node('follow').onclick=()=>{
    const s=consoleSession;if(!s)return;
    s.follow=!s.follow;node('follow').setAttribute('aria-pressed',String(s.follow));
    if(s.follow){s.term?.scrollToBottom();}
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
  node('reconnect').onclick=()=>{closeConsole();openConsole();};
  node('copy').onclick=()=>exclusive('Copying terminal…',async()=>{await navigator.clipboard.writeText(copyConsole());notice('Terminal copied.','success');});
  return {close:closeConsole,open:openConsole,copy:copyConsole,processState:text=>{const state=node('process-state');if(state.textContent!==text)state.textContent=text;}};

}
