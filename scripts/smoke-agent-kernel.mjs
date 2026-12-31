// Node >=22.13. Test the installed resident, the desktop transport, and a
// P0 -> candidate -> P0 cycle on the same disposable SQLite/JSON profile.
import assert from 'node:assert/strict';
import {execFileSync, spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdirSync, mkdtempSync, readFileSync, writeFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {join, resolve} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {setTimeout as delay} from 'node:timers/promises';
import {exe} from './native-fixture.mjs';

const old=resolve(process.env.CHAOBOT_BASELINE_EXE || 'target/ChaoBot.exe');
assert.notEqual(exe,old,'Set CHAOBOT_TEST_EXE to the candidate');
const host='127.0.0.1', base='http://127.0.0.1:8787/api/';
const probe=createServer().listen(8787,host);
await once(probe,'listening');
await new Promise(done=>probe.close(done));
mkdirSync('target/parity',{recursive:true});
const dir=mkdtempSync(resolve('target/parity/kernel-'));
const options={cwd:dir,windowsHide:true,env:{...process.env,DSH_HOME:dir,GIT_CEILING_DIRECTORIES:dir}};
const save=(name,value)=>writeFileSync(join(dir,name),JSON.stringify(value));
const state=()=>JSON.parse(readFileSync(join(dir,'state.json'),'utf8'));
const requests=[], summaries=[], frames=[];
const summary='SUMMARY-8427 工作区代号桔灯，保留上一轮的进度。';
const chain='连续检索六个不同关键词再汇报';
const remember='请记住 orchid8427 的颜色是墨绿';
const duplicate='记录相同偏好两次';
const refusal='演示一次失败的模型请求';
const sample='仅举例说明工具格式，不执行';
const secret='PRIVATE-STREAM-TEST';
let proc, bin, ws;
const model=createServer(async(req,res)=>{
  let raw=''; for await(const b of req) raw+=b;
  const r=JSON.parse(raw);
  const reply=(message,finish_reason='stop')=>{
    res.writeHead(200,{'content-type':'application/json'});
    res.end(JSON.stringify({choices:[{finish_reason,message}]}));
  };
  if(!r.tools) {
    if(r.messages?.[0]?.content?.includes('summarize conversations')){
      summaries.push(r);return reply({content:summary});
    }
    return reply({content:'ping'});
  }
  const user=r.messages.filter(m=>m.role==='user').at(-1).content;
  const results=r.messages.filter(m=>m.role==='tool');
  requests.push(r);
  const call=(id,name,args)=>reply({tool_calls:[{id,type:'function',function:{name,arguments:JSON.stringify(args)}}]},'tool_calls');
  if(user.endsWith(chain) && results.length<6)
    return call('chain-'+results.length,'session_search',{query:'探针'+results.length});
  if(user.endsWith(remember) && !results.length)
    return call('memory-1','memory_store',{key:'orchid8427',content:'orchid8427 墨绿 MEMORY-8427',category:'core'});
  if(user.endsWith(duplicate))
    return call('dup-'+results.length,'memory_store',{key:'dedup',content:'防重复验证'});
  if(user.endsWith(refusal)) {res.writeHead(401);res.end();return}
  if(user.endsWith(sample))
    return reply({content:'示例 <tool_call>{"name":"memory_store","arguments":{"key":"x","content":"never"}}</tool_call>'});
  if(r.stream) {
    res.writeHead(200,{'content-type':'text/event-stream'});
    const send=(delta,finish_reason=null)=>res.write('data: '+JSON.stringify({choices:[{index:0,delta,finish_reason}]})+'\n\n');
    send({reasoning_content:secret});send({content:'<thi'});send({content:'nk>'+secret});
    send({content:'</think>第一段'});await delay(90);send({content:'第二段'});send({},'stop');
    res.end('data: [DONE]\n\n');return;
  }
  return reply({content:user.endsWith(chain)?'六次回执均收到':'确认收到'});
}).listen(0,host);
await once(model,'listening');
mkdirSync(join(dir,'dsh-bot'));
save('dsh-bot/app-config.json',{mcp:{port:8787,token:'kernel-only'}});
save('config.json',{isConfigured:true,model:{provider:'openai-compatible',baseUrl:'http://127.0.0.1:'+model.address().port,modelName:'local',apiKey:'dummy'},
  wecom:{enabled:false,botId:'',secret:'',allowedUserId:''},
  tools:{defaultWorker:'dsh',defaultRepoRoot:dir,dshBridgePort:8787,dshBridgeToken:'kernel-only'},
  safety:{requireHighRiskApproval:true,isolateWorktreesByDefault:false,stallTimeoutSecs:180,turnTimeoutSecs:1800,maxConcurrentTasks:3,highRiskActions:['git_push']}});
const stamp=new Date().toISOString();
const legacy={id:'legacy',sessionId:'chaobot',role:'user',content:'LEGACY-UNSCOPED',createdAt:stamp};
const archived={id:'t-1',title:'归档样本',worker:'dsh',projectName:'archive',repoRoot:dir,workingDir:dir,
  nativeSessionId:'archived-1',archived:true,unread:false,status:'completed',lastPrompt:'old',
  lastOutputPreview:'ok',createdAt:stamp,updatedAt:stamp};
const approval={id:'apr-old',taskId:'chaobot',worker:'dsh',category:'git_push',actionLabel:'待审批样本',
  targetPath:dir,commandPreview:'echo fixture',impactSummary:'test',status:'pending',createdAt:stamp};
const focus={'master/wecom-fixture':{workspace:'archive',path:dir,session:'archived-1',task:'t-1'}};
save('state.json',{taskCounter:2,tasks:[archived],messages:{chaobot:[legacy],'t-1':[
  {...legacy,id:'task-history',sessionId:'t-1',content:'ARCHIVED-HISTORY-8427'}]},activities:[],routines:[],
  daemonLogs:[],approvals:{'apr-old':approval},focus,wecomReceipts:[['fixture-only','seen-8427']]});
function retained() {
  const s=state();
  assert.equal(s.tasks.length,1);
  assert.equal(s.tasks[0].archived,true);
  assert.equal(s.tasks[0].nativeSessionId,'archived-1');
  assert.equal(s.tasks[0].repoRoot,dir);
  assert.equal(s.messages['t-1'][0].content,'ARCHIVED-HISTORY-8427');
  assert.equal(s.messages.chaobot[0].content,legacy.content);
  assert.equal(s.approvals['apr-old'].status,'pending');
  assert.equal(s.approvals['apr-old'].targetPath,dir);
  assert.ok(!s.approvals['apr-old'].execution);
  assert.deepEqual(s.focus['master/wecom-fixture'],focus['master/wecom-fixture']);
  assert.deepEqual(s.wecomReceipts,[['fixture-only','seen-8427']]);
  return [s.tasks,s.approvals,s.messages['t-1']];
}
async function until(check,label){
  for(let i=0;i<200;i++){if(await check())return;await delay(75)}
  throw Error('timeout: '+label);
}
async function launch(path){
  bin=path;
  const start=performance.now();
  proc=spawn(path,['--background','--data-dir',dir],{...options,stdio:'ignore'});
  await until(async()=>{
    assert.equal(proc.exitCode,null,'resident exited');
    return fetch(base+'health').then(r=>r.ok,()=>false);
  },'health');
  console.log('resident health ms',Math.round(performance.now()-start),path);
  ws=new WebSocket('ws://127.0.0.1:8787/ws/events?history=recent&stream=1&sessionId=chaobot');
  ws.onmessage=({data})=>frames.push(JSON.parse(data));
  await once(ws,'open');
}
async function stop(){
  ws?.close();
  if(proc?.exitCode===null){
    const exit=once(proc,'exit',{signal:AbortSignal.timeout(10000)});
    execFileSync(bin,['--quit','--data-dir',dir],{...options,timeout:10000,stdio:'ignore'});
    await exit;
  }
}
async function send(content,stream=false){
  const n=state().messages.chaobot.length;
  const response=await fetch(base+'sessions/chaobot/messages',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({content,stream})});
  assert.equal((await response.json()).ok,true);
  await until(()=>state().messages.chaobot.length>=n+2,content.slice(0,10));
  const msg=state().messages.chaobot[n+1];
  console.log(content.slice(0,18),msg.role,msg.content.slice(0,60),msg.steps?.length || 0);
  return msg;
}
function query(file,sql){
  const db=new DatabaseSync(join(dir,file),{readOnly:true});
  try{return db.prepare(sql).get()}finally{db.close()}
}
const watermark=()=>query('sessions.db',"SELECT summary,compacted_up_to_seq AS seq FROM session_summaries WHERE session_id='master/desktop'");
try {
  console.log(dir);
  await launch(old);
  await send('升级前的代号是桔灯 OLD-8427');
  const baseline=retained();
  await stop();
  await launch(exe);
  assert.equal((await send(chain)).content,'六次回执均收到');
  const last=requests.at(-1);
  assert.ok(JSON.stringify(last).includes('OLD-8427'));
  assert.deepEqual(last.tools.map(t=>t.function.name).sort(),[
    'chaobot_list_tasks','chaobot_stop_task','dsh_configure_session','dsh_dispatch_or_resume',
    'dsh_list_options','dsh_list_sessions','dsh_list_workspaces','dsh_read_session',
    'memory_recall','memory_store','session_search','wecom_send_file'
  ]);
  assert.deepEqual(last.messages.filter(m=>m.role==='tool').map(m=>m.tool_call_id),Array.from({length:6},(_,i)=>'chain-'+i));
  const trace=state().daemonLogs.find(l=>l.includes('zeroclaw_kernel::Agent::turn')&&l.includes('requests=7 tools=6'));
  assert.ok(trace);
  console.log(trace,last.messages.filter(m=>m.role==='tool').map(m=>m.tool_call_id));
  await send('上面检索了什么');
  assert.ok(requests.at(-1).messages.some(m=>m.content==='六次回执均收到'));
  assert.equal((await send(remember)).steps[0].status,'done');
  assert.match((await send(duplicate)).content,/重复/);
  await send(sample);
  assert.equal(query('memory/brain.db','SELECT count(*) AS n FROM memories').n,2);
  assert.ok((await send(refusal)).errorCard);
  assert.equal((await send('分片测试',true)).content,'第一段第二段');
  await until(()=>frames.some(m=>m.type==='message_delta'&&m.done),'last delta');
  assert.equal(frames.filter(m=>m.type==='message_delta').map(m=>m.delta).join(''),'第一段第二段');
  assert.ok(!JSON.stringify([frames,state()]).includes(secret));
  for(let i=0;i<9&&!summaries.length;i++)await send('归档段落'+i+'复核结果。'.repeat(225));
  await until(()=>watermark()?.summary===summary,'rolling summary');
  assert.ok(watermark().seq>1);
  assert.ok(JSON.stringify(summaries[0]).includes('OLD-8427'));
  console.log('summary persisted',watermark());
  await stop();
  await launch(exe);
  await send('orchid8427');
  assert.ok(JSON.stringify(requests.at(-1)).includes('MEMORY-8427'),'scoped auto recall');
  assert.ok(JSON.stringify(requests.at(-1)).includes(summary),'rolling summary after restart');
  assert.ok(!JSON.stringify(requests.at(-1)).includes('OLD-8427'));
  assert.ok(!JSON.stringify([...requests,...summaries]).includes(legacy.content));
  assert.deepEqual(retained(),baseline);
  const before=state().messages.chaobot.map(m=>m.id);
  await stop();
  await launch(old);
  await send('回退后继续');
  assert.deepEqual(state().messages.chaobot.slice(0,before.length).map(m=>m.id),before);
  assert.deepEqual(retained(),baseline);
  assert.ok(JSON.stringify(requests.at(-1)).includes(summary));
  console.log('PASS retained',before.length,'message IDs, archive, task history, native session, directory focus, pending approval and WeCom dedup record');
  console.log('PASS P0 upgrade, kernel seven requests, six tool receipts, follow-up, dedup, no text execution, HTTP 401, filtered WS, SQLite compaction, restart, recall and rollback');
} finally {
  try {await stop()} finally {model.closeAllConnections();model.close()}
}
