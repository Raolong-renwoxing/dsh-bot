// Native ChaoBot, loopback SSE model and DSH bridge. No real credentials.
// Run with CHAOBOT_TEST_EXE and port 8787 free. --manual allows the two
// initial turns to be typed into the actual GPUI composer instead of HTTP.
import assert from 'node:assert/strict';
import {spawn,execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {mkdirSync,mkdtempSync,readFileSync,writeFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {join,resolve} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {exe} from './native-fixture.mjs';

const manual=process.argv.includes('--manual');
const host='127.0.0.1', api='http://127.0.0.1:8787/api/';
const probe=createServer().listen(8787,host);
await once(probe,'listening');
await new Promise(done=>probe.close(done));
mkdirSync('target/parity',{recursive:true});
const dir=mkdtempSync(resolve('target/parity/resume-'));
const opts={cwd:dir,windowsHide:true,stdio:'ignore',env:{...process.env,DSH_HOME:dir,GIT_CEILING_DIRECTORIES:dir}};
const save=(file,obj)=>writeFileSync(join(dir,file),JSON.stringify(obj));
const state=()=>JSON.parse(readFileSync(join(dir,'state.json'),'utf8'));
const history=()=>state().messages.chaobot;
const list='看下chaobot下的会话';
const body='让他汇报下仓库最近有哪些改动';
const original='把触发远程那个会话续上，'+body;
const spaces=['ChaoBot','other'].map((title,n)=>{
  const path=join(dir,title);
  mkdirSync(path);
  return {title,path,workspaceId:'ws-'+n,sessionIds:[]};
});
const target='native-action';
const calls=[], reads=[], modelCalls=[];
let scenario='normal', ws, resident, stream, afterRead=false;
const rows=()=>{
  const local={cwd:spaces[0].path,sessionId:target,title:'触发远程 GitHub Action'};
  const items=[
    {cwd:spaces[1].path,sessionId:'other-action',title:local.title},
    {cwd:spaces[0].path,sessionId:'native-potato',title:'Potato model command'},
    local,{cwd:spaces[0].path,sessionId:'native-gpui',title:'GPUI设为默认主窗口'}
  ];
  if(scenario==='duplicate'||(scenario==='new-duplicate'&&afterRead))
    items.push({...local,sessionId:'another',title:'触发远程 编译'});
  if(scenario==='busy'&&afterRead)local.running=true;
  if(scenario==='archived'&&afterRead)local.archived=true;
  if(scenario==='renamed'&&afterRead)local.title='别的会话';
  return items;
};
const model=createServer(async(req,res)=>{
  let raw=''; for await(const b of req)raw+=b;
  const r=JSON.parse(raw);
  if(!r.tools){
    res.writeHead(200,{'content-type':'application/json'});
    return res.end(JSON.stringify({choices:[{message:{content:'fixture'}}]}));
  }
  const text=r.messages.filter(m=>m.role==='user').at(-1).content;
  const last=r.messages.at(-1);
  const count=r.messages.filter(m=>m.role==='tool').length;
  modelCalls.push({text,scenario,count});
  res.writeHead(200,{'content-type':'text/event-stream'});
  function emit(delta,finish_reason=null){
    res.write('data: '+JSON.stringify({choices:[{index:0,delta,finish_reason}]})+'\n\n');
  }
  function call(name,args) {
    emit({tool_calls:[{index:0,id:'native-'+modelCalls.length,type:'function',function:{name,arguments:JSON.stringify(args)}}]});
    emit({},'tool_calls');
  }
  if(text===list){
    if(!count)call('dsh_list_sessions',{workspace:'ws-0'});
    else {
      assert.ok(last.content.includes('触发远程 GitHub Action'));
      emit({content:'ChaoBot 的三个会话为触发远程 GitHub Action、Potato model command、GPUI设为默认主窗口。'});
      emit({},'stop');
    }
  } else if(!count){
    call('dsh_read_session',{workspace:'ws-0',session:target});
  } else {
    assert.equal(count,1);
    afterRead=true;
    const args={workspace:'ws-0',session:target,mode:'resume',confidence:0.98,prompt:body};
    if(scenario==='wrong-id')args.session='native-potato';
    if(scenario==='wrong-dir')args.workspace='ws-1';
    if(scenario==='new'){args.mode='new';delete args.session}
    if(scenario==='changed-prompt')args.prompt='改为修改仓库并发布';
    if(scenario==='permission')args.permission='danger-full-access';
    if(scenario==='low-confidence')args.confidence=0.44;
    call('dsh_dispatch_or_resume',args);
  }
  res.end('data: [DONE]\n\n');
}).listen(0,host);
await once(model,'listening');
mkdirSync(join(dir,'dsh-bot'));
save('dsh-bot/app-config.json',{mcp:{port:8787,token:'resume-only'}});
save('state.json',{taskCounter:1,tasks:[],messages:{chaobot:[]},activities:[],routines:[],daemonLogs:[],approvals:{}});
save('config.json',{isConfigured:true,model:{provider:'openai-compatible',modelName:'mock',apiKey:'fixture',baseUrl:'http://127.0.0.1:'+model.address().port},
  wecom:{enabled:false,botId:'',secret:'',allowedUserId:''},
  tools:{defaultRepoRoot:spaces[1].path,defaultWorker:'dsh',dshBridgePort:8787,dshBridgeToken:'resume-only'},
  safety:{requireHighRiskApproval:true,isolateWorktreesByDefault:false,stallTimeoutSecs:180,turnTimeoutSecs:1800,maxConcurrentTasks:3,highRiskActions:['git_push']}});
async function until(check,label,seconds=15){
  const deadline=Date.now()+seconds*1000;
  do {if(await check())return; await delay(75)} while(Date.now()<deadline);
  throw Error('Timeout '+label);
}
async function launch(gui=false){
  resident=spawn(exe,[...(gui?[]:['--background']),'--data-dir',dir],opts);
  await until(()=>fetch(api+'health').then(r=>r.ok,()=>false),'health');
  ws=new WebSocket('ws://127.0.0.1:8787/bridge?token=resume-only');
  await once(ws,'open',{signal:AbortSignal.timeout(6000)});
  const send=msg=>ws.send(JSON.stringify(msg));
  ws.onmessage=({data})=>{
    const {type,id,endpoint,args,streamId}=JSON.parse(data);
    if(type==='ping')return send({type:'pong'});
    const ok=value=>send({type:'rpc-result',id,ok:true,value});
    switch(endpoint){
      case 'session/list':return ok({items:rows()});
      case 'session/events':
        reads.push(args.request.address.sessionId);
        return ok({records:[{type:'event',event:{type:'user/message',seq:1,data:{content:'隔离样本'}}}],hasMore:false});
      case 'session/follow':stream=streamId;return;
      case 'session/prompt':
        calls.push([args.request.sessionId,args.request.content[0].text]);
        console.log('bridge',scenario,JSON.stringify(calls.at(-1)));
        ok({ok:true});
        for(const event of [{type:'assistant/message',message:{content:'模拟完成，仅回环测试。'}},{type:'turn/end'}])
          send({type:'stream-item',streamId:stream,value:{type:'event',event}});
        return;
      default: throw Error('Unexpected RPC '+endpoint);
    }
  };
  send({type:'hello',clientId:'resume-mock'});
  send({type:'stream-item',streamId:'$workspaces',value:{type:'baseline',value:{items:spaces,archivedSessionIds:[]}}});
  await until(async()=> (await (await fetch(api+'dsh/status')).json()).workspaceCount===2,'bridge');
  console.log('READY',dir);
}
async function stop(){
  ws?.close();
  const cli=arg=>execFileSync(exe,['--data-dir',dir,arg],{...opts,timeout:10000});
  if(manual){cli('--close-window');await delay(450)}
  cli('--quit');
  await until(()=>fetch(api+'health').then(()=>false,()=>true),'exit');
}
async function send(text){
  const n=history().length;
  const r=await fetch(api+'sessions/chaobot/messages',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({content:text,stream:true})});
  assert.equal((await r.json()).ok,true);
  await until(()=>history().length>=n+2&&state().tasks.every(t=>!['queued','running'].includes(t.status)),'finish '+text);
  return history().slice(n).find(m=>m.role==='assistant');
}
async function confirmResume(card){
  const plan=state().pendingDispatches?.['master/desktop'];
  assert.equal(plan?.prompt,body,card.content);
  assert.equal(plan.choices.length,1);
  assert.equal(plan.choices[0].session,target);
  assert.ok(card.content.includes(body)&&card.content.includes(target));
  const confirmation=card.content.match(/回复「(确认 [a-f0-9]+)」/)?.[1];
  assert.ok(confirmation);
  const ack=await send(confirmation);
  assert.ok(ack.dispatchTaskId,ack.content);
}
try {
  await launch(manual);
  if(manual){
    console.log('MANUAL',list,original);
    await until(()=>history().filter(m=>m.role==='assistant'&&!m.dispatchTaskId).length>=2 &&
      state().tasks.every(t=>t.status==='completed'),'GPUI composer',160);
  } else {
    await send(list);await send(original);
  }
  const inputs=history().filter(m=>m.role==='user').map(m=>m.content);
  assert.deepEqual(inputs,[list,original]);
  assert.deepEqual(reads,[target]);
  assert.equal(calls.length,0);
  await confirmResume(history().at(-1));
  assert.deepEqual(calls,[[target,body]],history().at(-1).content);
  assert.deepEqual(history().find(m=>m.steps?.length===2).steps.map(s=>s.status),['done','pending']);
  console.log('PASS original',JSON.stringify(inputs));
  if(manual)await delay(14000);
  await stop();await launch();
  for(const [kind,text] of [
    ['wrong-id',original],['wrong-dir',original],['new',original],['changed-prompt',original],
    ['permission',original],['low-confidence',original],['busy',original],['archived',original],
    ['renamed',original],['new-duplicate',original],['negative','不要把触发远程那个会话续上，'+body],
    ['mention','解释把触发远程那个会话续上是什么意思，'+body],
    ['duplicate',original],['missing','把从未出现那个会话续上，'+body]
  ]){
    if(['duplicate','missing'].includes(kind))await send(list);
    scenario=kind;afterRead=false;
    const msg=await send(text);
    assert.equal(calls.length,1,kind);
    assert.equal(state().tasks.length,1,kind);
    if(kind==='changed-prompt' && msg.steps?.at(-1).status==='pending'){
      // An optimized instruction is only a proposal. It must be fully visible
      // and an old or bare confirmation cannot approve the changed prompt.
      assert.ok(msg.content.includes('改为修改仓库并发布'));
      const denied=await send('确认');
      assert.match(denied.content,/未派单/);
      await send('取消');
      assert.equal(calls.length,1);
    }else{
      assert.equal(msg.steps.at(-1).status,'error',kind);
    }
    console.log('BLOCKED',kind,msg.content);
  }
  scenario='retry';afterRead=false;
  await send(list);
  for(const text of ['请帮我把触发远程那个会话续上，'+body,'继续触发远程那个会话，'+body,
    '在 ChaoBot 把触发远程那个会话续上，'+body,original]){
    const before=calls.length;
    const card=await send(text);
    assert.equal(calls.length,before);
    await confirmResume(card);
    assert.equal(calls.length,before+1,history().at(-1).content);
    assert.deepEqual(calls.at(-1),[target,body]);
  }
  assert.deepEqual(state().approvals,{});
  assert.equal(state().tasks.length,5);
  assert.ok(state().tasks.every(t=>t.repoRoot===spaces[0].path&&t.nativeSessionId===target&&t.status==='completed'));
  console.log('PASS restart, 14 blocks, 4 follow-ups, no new session, 5 prompts, no approvals');
}finally{
  try{if(resident)await stop()}finally{model.closeAllConnections();model.close()}
}
