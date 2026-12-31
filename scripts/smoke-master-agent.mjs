// Test the installed-style Windows launcher, native input, real provider transport
// and reverse bridge. Nothing leaves loopback or the temporary profile.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {mkdirSync,mkdtempSync,writeFileSync,readFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {join,resolve} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {exe,testWindows} from './native-fixture.mjs';

const probe=createServer().listen(8787,'127.0.0.1');
await once(probe,'listening');
await new Promise(done=>probe.close(done));
mkdirSync('target/parity',{recursive:true});
const dir=mkdtempSync(resolve('target/parity/agent-'));
const options={windowsHide:true,timeout:15000,env:{...process.env,DSH_HOME:dir,GIT_CEILING_DIRECTORIES:dir}};
const cli=(...args)=>execFileSync(exe,['--data-dir',dir,...args],{...options,stdio:'ignore'});
const ps=(...args)=>execFileSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File','scripts/win32-window-helper.ps1',...args],{...options,encoding:'utf8'}).trim();
async function until(check,what){
  for(let i=0;i<100;i++){if(await check())return;await delay(100)}
  throw Error('timeout: '+what);
}
const first='你在这个目录 新建一个会话任务，去看看最近代码有没有更新';
const second='目录 rods-etl 新建一个会话任务，去看看最近代码有没有更新';
const asks=['请介绍一下 rods-etl 的目录结构',first,second,'继续原会话，检查测试结果','解释“新建会话”是什么意思，不要执行','在 rods-etl 新建会话，检查错误'];
const calls=[],requests=[],sessions=[],spaces=['other','rods-etl'].map((name,i)=>{
  const path=join(dir,name);mkdirSync(path);
  return {workspaceId:'ws-'+i,title:name,path,sessionIds:[]};
});
asks.push('在 missing 新建会话，检查代码','介绍 other 目录','在这个目录新建一个会话，核对另一项',
  '取消','在这个目录新建会话，取消后测试','在 rods-etl 新建会话，同名测试',
  '在 '+spaces[1].path+' 新建会话，完整路径测试','继续原会话，归档后测试',
  '在 '+spaces[1].path+' 新建会话，断线测试','在 '+spaces[1].path+' 新建会话，截断测试',
  '在 '+spaces[1].path+' 新建会话，重连测试','换一个会话，重新检查',
  '在 other 和 rods-etl 新建会话，冲突测试',
  '在 '+spaces[1].path+' 新建会话，错误续接',
  '在 '+spaces[1].path+' 新建会话，越权测试',
  '在 '+spaces[1].path+' 新建会话，git push origin fixture-only');
let stream,edit,ws,sync,archived=[];
const model=createServer(async(req,res)=>{
  let raw='';for await(const b of req)raw+=b;
  const r=JSON.parse(raw||'{}');
  if(!r.stream){res.writeHead(200,{'Content-Type':'application/json'});res.end(JSON.stringify({choices:[{message:{content:'ok'}}]}));return}
  const text=r.messages.filter(m=>m.role==='user').at(-1).content;
  const n=asks.indexOf(text);
  requests.push({n,history:r.messages.filter(m=>m.role==='user').map(m=>m.content)});
  res.writeHead(200,{'Content-Type':'text/event-stream'});
  const part=(delta,finish_reason=null)=>res.write('data: '+JSON.stringify({choices:[{index:0,delta,finish_reason}]})+'\n\n');
  if(!n||n===7||r.messages.at(-1).role==='tool'){
    part({content:n?'本轮处理结束':'已经讨论 rods-etl。'});part({},'stop');
  }else{
    const args={mode:[3,13].includes(n)?'resume':'new',workspace:n===8?'ws-0':'ws-1',confidence:n===5?0.2:0.99,prompt:text.split('，').at(-1)};
    if(n===3)args.session='created-2';
    if(n===13)args.session='created-4';
    if(n===19){args.mode='resume';args.session='created-6'}
    if(n===20)args.permission='danger-full-access';
    if(n===14){ws.close();await once(ws,'close');await delay(200)}
    part({tool_calls:[{index:0,id:'call-'+n,type:'function',function:{name:'dsh_dispatch_or_resume',arguments:JSON.stringify(args)}}]});
    part({},n===15?'length':'tool_calls');
  }
  res.end('data: [DONE]\n\n');
}).listen(0,'127.0.0.1');
await once(model,'listening');
function save(f,v){writeFileSync(join(dir,f),JSON.stringify(v))}
mkdirSync(join(dir,'dsh-bot'));
save('dsh-bot/app-config.json',{mcp:{port:8787,token:'master-smoke'}});
save('state.json',{taskCounter:1,tasks:[],messages:{chaobot:[]},activities:[],routines:[],daemonLogs:[],approvals:{}});
save('config.json',{isConfigured:true,model:{provider:'openai-compatible',baseUrl:'http://127.0.0.1:'+model.address().port,modelName:'local',apiKey:'test-only'},
  wecom:{enabled:false,corpId:'',agentId:'',botId:'',secret:'',allowedUserId:''},
  tools:{defaultWorker:'dsh',defaultRepoRoot:spaces[0].path,claudeBin:'claude',codexBin:'codex',dshBin:'dsh',dshPort:39180},
  safety:{requireHighRiskApproval:true,isolateWorktreesByDefault:false,stallTimeoutSecs:180,turnTimeoutSecs:1800,maxConcurrentTasks:3,highRiskActions:['git_push']}});
const state=()=>JSON.parse(readFileSync(join(dir,'state.json'),'utf8'));
async function launch(){
  cli();
  await until(()=>testWindows(dir).length===1,'GPUI');
  edit=ps('edits',String(testWindows(dir)[0].Id)).split(/\s+/)[0];
  ws=new WebSocket('ws://127.0.0.1:8787/bridge?token=master-smoke');
  await once(ws,'open');
  const send=v=>ws.send(JSON.stringify(v));
  sync=()=>send({type:'stream-item',streamId:'$workspaces',value:{type:'baseline',value:{items:spaces,archivedSessionIds:archived}}});
  ws.onmessage=({data})=>{
    const {id,endpoint,args,streamId}=JSON.parse(data);
    const ok=value=>send({type:'rpc-result',id,ok:true,value});
    if(endpoint==='session/list')ok({items:sessions});
    if(endpoint==='session/create'){
      const w=spaces.find(w=>w.workspaceId===args.request.workspaceId);
      const sessionId='created-'+(sessions.length+1);
      calls.push(['create',args.request.workspaceId,args.request.cwd]);
      sessions.push({sessionId,title:sessionId,cwd:w?.path});w?.sessionIds.push(sessionId);
      sync();ok({sessionId});
    }
    if(endpoint==='session/follow')stream=streamId;
    if(endpoint==='session/prompt'){
      calls.push(['prompt',args.request.sessionId]);ok({ok:true});
      for(const event of [{type:'assistant/message',message:{content:'验证完成'}},{type:'turn/end'}])
        send({type:'stream-item',streamId:stream,value:{type:'event',event}});
    }
  };
  send({type:'hello',clientId:'master-smoke'});sync();
  await until(async()=> (await (await fetch('http://127.0.0.1:8787/api/dsh/status')).json()).workspaceCount===spaces.length,'bridge');
}
async function stop(){
  ws?.close();cli('--close-window');
  await until(()=>!testWindows(dir).length,'GPUI exit');cli('--quit');
  await until(()=>fetch('http://127.0.0.1:8787/api/dsh/status').then(()=>false,()=>true),'resident exit');
}
async function sendText(text,label){
  const before=state().messages.chaobot.length;
  ps('settext',edit,text);ps('postkey',edit,'','13');
  await until(()=>state().messages.chaobot.slice(before).some(m=>m.role!=='user'),label);
  return state().messages.chaobot.slice(before).find(m=>m.role!=='user');
}
const expectedPlans=new Set([1,2,3,8,12,16,17]);
let lastConfirmation;
console.log(dir);
try{
  await launch();
  for(const [i,text] of asks.entries()){
    if(i===1){await stop();await launch()}
    if(i===11){
      const path=join(dir,'duplicate','rods-etl');mkdirSync(path,{recursive:true});
      spaces.push({workspaceId:'ws-2',title:'rods-etl',path,sessionIds:[]});sync();
      await until(async()=> (await (await fetch('http://127.0.0.1:8787/api/dsh/status')).json()).workspaceCount===3,'duplicate');
    }
    if(i===13){archived=['created-4'];sync();await delay(250)}
    if(i===15){await stop();await launch()}
    const count=state().tasks.length;
    const reply=await sendText(text,'answer '+i);
    const confirm=reply.content.match(/回复「(确认 [a-f0-9]+)」/)?.[1];
    assert.equal(Boolean(confirm),expectedPlans.has(i),'turn '+i+' '+reply.content.slice(0,150));
    if(confirm){
      assert.equal(state().tasks.length,count);
      assert.ok(Buffer.byteLength(reply.content)<=3600);
      const plan=state().pendingDispatches['master/desktop'];
      assert.ok(reply.content.includes(plan.prompt));
      if(i===2){
        for(const stale of ['确认','1',lastConfirmation]){
          const refusal=await sendText(stale,'late confirmation');
          assert.match(refusal.content,/未派单/);
          assert.equal(state().tasks.length,count);
        }
      }
      await sendText(confirm,'confirm '+i);
      await until(()=>state().tasks.length===count+1 && state().tasks[0].status==='completed','tasks '+i);
      assert.equal(state().tasks[0].lastPrompt,plan.prompt);
      if(i===3){
        const replay=await sendText(confirm,'replay');
        assert.match(replay.content,/未派单/);
        assert.equal(state().tasks.length,count+1);
      }
      lastConfirmation=confirm;
    }
    console.log(i,state().messages.chaobot.at(-1).content.slice(0,76),JSON.stringify(calls));
  }
  assert.deepEqual(calls,[['create','ws-1',undefined],['prompt','created-1'],['create','ws-1',undefined],['prompt','created-2'],['prompt','created-2'],
    ['create','ws-0',undefined],['prompt','created-3'],['create','ws-1',undefined],['prompt','created-4'],
    ['create','ws-1',undefined],['prompt','created-5'],['create','ws-1',undefined],['prompt','created-6']]);
  assert.ok(requests.find(r=>r.n===1).history.includes(asks[0]));
  console.log('model requests', requests.map(r=>r.n), requests.filter(r=>r.n<0).map(r=>r.history.at(-1)));
  assert.deepEqual(requests.map(r=>r.n),asks.map((_,i)=>i).filter(i=>![9,21].includes(i)));
  const approvals=Object.values(state().approvals);
  assert.equal(approvals.length,1);
  assert.equal(approvals[0].status,'pending');
  assert.equal(approvals[0].targetPath,spaces[1].path);
  assert.ok(!approvals[0].execution);
  const trace=state().daemonLogs.filter(l=>l.includes('zeroclaw_kernel::Agent::turn'));
  assert.ok(trace.some(l=>l.includes('tools=1')));
  console.log('PASS conflicts, incorrect resume, unauthorized permission, pending approval only',trace.slice(-4));
  assert.equal(state().tasks.length,7);
  for(const task of state().tasks)assert.equal(task.repoRoot,spaces[task.nativeSessionId==='created-3'?0:1].path);
  console.log('PASS native master, restart, exact workspace, new vs resume, no default, negative, low confidence, switch, cancel, duplicate, archive, disconnect, truncated stream, reconnect and replacement');
}finally{model.closeAllConnections();model.close();await stop()}
