// Run from the repository root after build-native.ps1, with port 8787 free.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { once } from 'node:events';
import { createServer as createModel } from 'node:http';
import { createServer } from 'node:net';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { exe, testWindows } from './native-fixture.mjs';

const port = createServer().listen(8787, '127.0.0.1');
await once(port, 'listening');
await new Promise(resolve => port.close(resolve));
mkdirSync('target/parity', {recursive:true});
const dir = mkdtempSync(resolve('target/parity/workspaces-'));
const options = { windowsHide:true, timeout:15000, env:{...process.env, DSH_HOME:dir} };
const cli = (...args) => execFileSync(exe, ['--data-dir', dir, ...args], {...options, stdio:'ignore'});
const ps = (...args) => execFileSync('powershell.exe', ['-NoProfile','-ExecutionPolicy','Bypass',
  '-File','scripts/win32-window-helper.ps1',...args], {...options,encoding:'utf8'}).trim();
const get = path => fetch('http://127.0.0.1:8787/api/dsh/'+path, {signal:AbortSignal.timeout(3000)}).then(r => r.json());
const save = (file, data) => writeFileSync(join(dir,file),JSON.stringify(data));
const stamp = new Date().toISOString();
const spaces = [
  {workspaceId:'north',title:'Downloads',path:'C:/North/Downloads',sessionIds:['a']},
  {workspaceId:'south',title:'Downloads',path:'D:/South/Downloads',sessionIds:['b']},
  {workspaceId:'docs',title:'资料',path:'D:/South/Downloads/docs',sessionIds:['c']},
];
const sessions = [
  {sessionId:'a',title:'北区清单',cwd:'c:/north/downloads/'},
  {sessionId:'b',title:'南区回归测试'},
  {sessionId:'c',title:'更新说明',cwd:spaces[2].path},
];
const task = {id:'t-1',worker:'dsh',nativeSessionId:'a',title:'北区清单',projectName:'过期路径',
  repoRoot:'E:/stale',workingDir:'E:/stale',createdAt:stamp,updatedAt:stamp,status:'completed',
  lastPrompt:'整理清单',lastOutputPreview:'已整理',diffPatch:'',terminalTail:[],outputFiles:[],
  archived:false,unread:false,needsReview:false};
const message = (id,role,content,extra={}) => ({id,role,content,createdAt:stamp,sessionId:'chaobot',...extra});
const messages = [
  message('u1','user','帮我检查重连后消息重复的问题。'),
  message('a1','assistant','<think>PRIVATE_FIXTURE</think>**已修复重连后的重复消息。**\n\n现在按消息 ID 去重，原有顺序和草稿都会保留。\n\n- 断线期间收到的消息会补齐。\n- 已通过两轮重连测试。',
    {thinking:'PRIVATE_FIXTURE',steps:[{id:'s1',tool:'dsh_list_sessions',summary:'PRIVATE_ARGS',output:'PRIVATE_OUTPUT',durationMs:64,status:'done'}]}),
  message('u2','user','再整理一下北区的交付清单。'),
  message('ack-1','assistant','已派发给 DSH，任务 t-1',{dispatchTaskId:'t-1'}),
  message('result','assistant','清单已整理完成。两项修复均通过回归测试。',{dispatchTaskId:'t-1'}),
];
mkdirSync(join(dir,'dsh-bot'));
save('dsh-bot/app-config.json',{mcp:{port:8787,token:'workspace-fixture'}});
save('state.json',{taskCounter:1,tasks:[task],messages:{chaobot:messages},activities:[],routines:[],daemonLogs:[],approvals:{}});
save('config.json',{isConfigured:true,model:{provider:'openai-compatible',baseUrl:'http://127.0.0.1:1',modelName:'demo',apiKey:''},
  wecom:{enabled:false,corpId:'',agentId:'',botId:'',secret:'',allowedUserId:''},
  tools:{defaultWorker:'dsh',defaultRepoRoot:'C:/North/Downloads',claudeBin:'claude',codexBin:'codex',dshBin:'dsh',dshPort:39180},
  safety:{requireHighRiskApproval:true,isolateWorktreesByDefault:true,stallTimeoutSecs:180,turnTimeoutSecs:1800,maxConcurrentTasks:3,highRiskActions:['git_push']}});
writeFileSync(join(dir,'native-theme.txt'),'warm-light');
let ws, hwnd, opened, model, stream, pulls = 0;
async function until(check, what) {
  for (let i=0;i<45;i++) {
    if (await check()) return;
    await delay(160);
  }
  throw new Error('Timed out waiting for '+what);
}
function follow(value) {ws.send(JSON.stringify({type:'stream-item',streamId:'$workspaces',value}));}
async function connect(archivedSessionIds) {
  ws = new WebSocket('ws://127.0.0.1:8787/bridge?token=workspace-fixture');
  await once(ws,'open',{signal:AbortSignal.timeout(5000)});
  ws.onmessage = ({data}) => {
    const m = JSON.parse(data);
    if (m.endpoint==='session/events') {
      opened=m.args.request.address.sessionId;
      const records=[
        {event:{type:'user/message',seq:1,data:{content:'请核对南区的变更。'}}},
        {event:{type:'assistant/message',seq:2,message:{content:'<think>PRIVATE_FIXTURE</think>已核对南区清单。\n\n两项检查均已通过。'}}}
      ];
      ws.send(JSON.stringify({type:'rpc-result',id:m.id,ok:true,value:{records,hasMore:false}}));
      return;
    }
    if(m.endpoint!=='session/list')return;
    pulls++;
    ws.send(JSON.stringify({type:'rpc-result',id:m.id,ok:true,value:{items:sessions}}));
  };
  ws.send(JSON.stringify({type:'hello',clientId:'workspace-fixture'}));
  follow({type:'baseline',value:{items:spaces,archivedSessionIds,pinnedSessionIds:[]}});
  await until(async()=> (await get('status')).workspaceCount>0,'workspace baseline');
  await until(async()=>JSON.stringify((await get('status')).archivedSessionIds)===JSON.stringify(archivedSessionIds),'archive baseline');
}
// The single-column window requests sessions from chat, on demand.
async function ask(text){
  const history=()=>JSON.parse(readFileSync(join(dir,'state.json'),'utf8')).messages.chaobot;
  const before=history().length;
  const edit=ps('edits',String(testWindows(dir)[0].Id)).split(/\s+/)[0];
  ps('settext',edit,text);
  ps('postkey',edit,'','13');
  await until(()=>history().slice(before).some(m=>m.role==='assistant'),'reply to '+text);
  return history().at(-1).content;
}
async function capture(name) {
  await delay(500);
  ps('capture',hwnd,join(dir,name+'.png'));
}
function click(x,y) {
  const scale=Number(ps('clientsize',hwnd).split(' ')[0])/1120;
  ps('clientclick',hwnd,String(Math.round(x*scale)),String(Math.round(y*scale)));
}
async function launch() {
  cli();
  await until(()=>testWindows(dir).length===1,'GPUI');
  hwnd=ps('mainhwnd',String(testWindows(dir)[0].Id));
  ps('setsize',hwnd,'1120x790');
  await until(()=>get('status').catch(()=>false),'resident');
}
async function close() {
  ws?.close();
  cli('--close-window');
  await until(()=>!testWindows(dir).length,'window exit');
  cli('--quit');
  await until(()=>get('status').then(()=>false,()=>true),'service exit');
}
console.log(dir);
try {
  await launch();
  await connect([]);
  await capture('initial');
  const initial=await ask('/sessions');
  assert.ok(initial.includes('北区清单')&&initial.includes('南区回归测试')&&initial.includes('更新说明'));
  await capture('details');
  const count = pulls;
  follow({type:'archived',archivedSessionIds:['a']});
  await until(async()=> (await get('status')).archivedSessionIds.includes('a'),'archive');
  const visible=await ask('/sessions');
  assert.ok(!visible.includes('北区清单')&&visible.includes('南区回归测试'));
  await capture('archived');
  const refreshed = pulls>count;
  const status = await get('status');
  const rows = await get('sessions');
  console.log({refreshed,workspaces:status.workspaceCount,active:rows.sessions.map(s=>s.id),south:rows.sessions.find(s=>s.id==='b')?.cwd});
  assert.equal(status.workspaceCount,3);
  assert.deepEqual(rows.sessions.map(s=>s.id),['b','c']);
  assert.equal(rows.sessions[0].cwd,spaces[1].path);
  assert.ok(refreshed,'open window did not pick up archive change');
  // This is the only visible Downloads session after the northern one is archived.
  const south=await ask('/read b');
  assert.ok(south.includes('已核对南区清单')&&!south.includes('PRIVATE_FIXTURE'),south);
  assert.equal(opened,'b');
  await capture('south');
  const archivedPulls = pulls;
  follow({type:'archived',archivedSessionIds:[]});
  await until(async()=> !(await get('status')).archivedSessionIds.length,'restore');
  assert.ok((await ask('/sessions')).includes('北区清单') && pulls>archivedPulls);
  await capture('restored');
  assert.deepEqual((await get('sessions')).sessions.map(s=>s.id),['a','b','c']);
  ws.close();
  await until(async()=>!(await get('status')).connected,'disconnect');
  await connect(['b']);
  const reconnected=await ask('/sessions');
  assert.ok(!reconnected.includes('南区回归测试')&&reconnected.includes('更新说明'));
  await capture('reconnected');
  assert.deepEqual((await get('sessions')).sessions.map(s=>s.id),['a','c']);
  await close();
  const state=JSON.parse(readFileSync(join(dir,'state.json'),'utf8'));
  state.messages.chaobot=[message('confirm','assistant','请确认',{approvalId:'ap'})];
  state.approvals={ap:{id:'ap',taskId:'chaobot',worker:'dsh',category:'git_push',actionLabel:'测试审批',
    targetPath:dir,commandPreview:'echo chaobot-smoke',impactSummary:'仅显示隔离测试标记',
    status:'pending',createdAt:stamp}};
  save('state.json',state);
  await launch();
  await connect(['a']);
  await capture('restarted');
  assert.deepEqual((await get('sessions')).sessions.map(s=>s.id),['b','c']);
  const approval=()=>JSON.parse(readFileSync(join(dir,'state.json'),'utf8')).approvals.ap;
  click(400,330);
  await until(()=>approval().status==='rejected','native rejection');
  assert.ok(!approval().execution);
  await capture('rejected');
  await close();
  state.approvals.ap.id='echo-only';
  state.messages.chaobot[0].approvalId='echo-only';
  state.approvals={'echo-only':state.approvals.ap};
  save('state.json',state);
  model=createModel(async(req,res)=>{
    let body='';
    for await(const part of req) body+=part;
    if (!body || !JSON.parse(body).stream) {
      res.writeHead(200,{'Content-Type':'application/json'});
      res.end(JSON.stringify({choices:[{message:{content:'测试模型已连接'}}]}));
      return;
    }
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    stream=content=>res.write('data: '+JSON.stringify({choices:[{index:0,delta:{content}}]})+'\n\n');
    stream.finish=()=>res.end('data: {"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n');
    stream('<thi');
  }).listen(0,'127.0.0.1');
  await once(model,'listening');
  const config=JSON.parse(readFileSync(join(dir,'config.json'),'utf8'));
  config.model.baseUrl='http://127.0.0.1:'+model.address().port;
  config.model.apiKey='fixture-only';
  save('config.json',config);
  await launch();
  await connect([]);
  await capture('pending');
  const echo=()=>JSON.parse(readFileSync(join(dir,'state.json'),'utf8')).approvals['echo-only'];
  assert.equal(echo().commandPreview,'echo chaobot-smoke');
  click(754,330);
  await until(()=>echo().execution==='succeeded','native approval of echo');
  await capture('approved');
  const edit=ps('edits',String(testWindows(dir)[0].Id)).split(/\s+/)[0];
  ps('settext',edit,'请用两句话介绍自己');
  ps('postkey',edit,'','13');
  await until(()=>stream,'streaming from the native composer');
  await delay(100);
  stream('nk>PRIVATE_STREAM');
  await capture('stream-hidden');
  stream('</think>我是 ChaoBot。\n\n');
  await capture('stream-partial');
  stream('我能帮你核对任务进度。');
  stream.finish();
  await until(()=>JSON.parse(readFileSync(join(dir,'state.json'),'utf8')).messages.chaobot
    .some(m=>m.role==='assistant' && m.content.includes('我能帮你核对任务进度。')),'final streamed reply');
  await capture('stream-final');
  console.log('PASS native composer and split streamed reply');
  console.log('PASS archive, restore, same-name and nested directories, select native session, reconnect, restart, reject and approve echo');
} finally {
  model?.closeAllConnections();
  model?.close();
  await close();
}
