// 使い方: node e2e.mjs <chrome|edge> <notyra の起動コマンド>
import http from 'node:http';import {execFileSync,spawn,spawnSync} from 'node:child_process';import {existsSync,mkdirSync,readFileSync,readdirSync,rmSync,symlinkSync,writeFileSync,statSync} from 'node:fs';import {homedir} from 'node:os'
const sleep=t=>new Promise(r=>setTimeout(r,t)),until=async(f,t=8000)=>{let v;for(const e=Date.now()+t;Date.now()<e;await sleep(80)){try{v=await f()}catch{v=0}if(v)return v}return false}
const [,,browser,...app]=process.argv,H=homedir(),mac=process.platform==='darwin',win=process.platform==='win32',edge=browser==='edge',base=mac?H+'/Library/Application Support':H+'/.config'
const PF=process.env.ProgramFiles,PX=process.env['ProgramFiles(x86)']
const C=win?(edge?{exe:PX+'/Microsoft/Edge/Application/msedge.exe',key:'Microsoft\\Edge'}:{exe:PF+'/Google/Chrome/Application/chrome.exe',key:'Google\\Chrome'}):mac?(edge?{exe:'/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',dir:'Microsoft Edge'}:{exe:'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',dir:'Google/Chrome'}):edge?{exe:'microsoft-edge',dir:'microsoft-edge'}:{exe:'google-chrome',dir:'google-chrome'}
setTimeout(()=>{console.log('TIMEOUT');process.exit(2)},70000).unref();let ok=0,bad=0;const check=(n,v,x)=>{v?ok++:bad++;console.log(v?' ok ':'FAIL',n,x===undefined?'':JSON.stringify(x))}
const sock=mac?execFileSync('getconf',['DARWIN_USER_DIR']).toString().trim()+'net.y-shin.notyra/annotator/notyra.sock':H+'/.local/share/net.y-shin.notyra/annotator/notyra.sock'
const notes=H+'/notes',cfg=(win?process.env.APPDATA:mac?base:H+'/.local/share')+'/net.y-shin.notyra/annotator',man=win?cfg+'/net.y_shin.notyra.annotator.json':`${base}/${C.dir}/NativeMessagingHosts/net.y_shin.notyra.annotator.json`
rmSync(man,{force:true});rmSync(sock,{force:true});rmSync(notes,{recursive:true,force:true});mkdirSync(notes);mkdirSync(cfg,{recursive:true});writeFileSync(cfg+'/settings.json',JSON.stringify({enabled:true,folder:notes}))
const start=()=>{const p=spawn(app[0],app.slice(1),{stdio:['ignore','inherit','inherit'],detached:true});return p}
const stop=async p=>{try{win?execFileSync('taskkill',['/PID',String(p.pid),'/T','/F']):process.kill(-p.pid)}catch{}await sleep(1200)}
let n=start();check('起動時に登録',await until(()=>existsSync(man),20000));check('manifest の path',true,JSON.parse(readFileSync(man)).path)
if(win){const q=execFileSync('reg',['query',`HKCU\\Software\\${C.key}\\NativeMessagingHosts\\net.y_shin.notyra.annotator`,'/ve']).toString();check('レジストリに登録',q.includes('net.y_shin.notyra.annotator.json'),q.trim().split('REG_SZ')[1]?.trim());await sleep(2000)}else{await until(()=>existsSync(sock));check('権限',true,[sock.replace(/\/[^/]*$/,''),sock,man].map(f=>(statSync(f).mode&0o777).toString(8)))}
const prof=H+'/prof-'+browser;rmSync(prof,{recursive:true,force:true});mkdirSync(prof);if(!win)symlinkSync(`${base}/${C.dir}/NativeMessagingHosts`,prof+'/NativeMessagingHosts')
const srv=http.createServer((q,r)=>{r.setHeader('content-type','text/html; charset=utf-8');r.end('<title>記事</title><link rel=icon href="data:,"><p id=a>最初の段落には大切な説明があります。</p>')});await new Promise(r=>srv.listen(0,'127.0.0.1',r));const url=`http://127.0.0.1:${srv.address().port}/1`
// 既定の設定フォルダーではデバッグ接続できないので、登録先だけを既定のフォルダーにつなぐ
const p=spawn(C.exe,['--headless=new','--remote-debugging-pipe','--enable-unsafe-extension-debugging','--no-first-run','--no-default-browser-check','--disable-background-networking','--no-sandbox','--lang=ja','--user-data-dir='+prof,'about:blank'],{stdio:['ignore','ignore','ignore','pipe','pipe']})
let k=0,buf='';const w=new Map();p.stdio[4].on('data',d=>{buf+=d;let i;while((i=buf.indexOf('\0'))>=0){const m=JSON.parse(buf.slice(0,i));buf=buf.slice(i+1);w.get(m.id)?.(m)}})
const send=(method,params={},sessionId)=>new Promise(r=>{const id=++k;w.set(id,r);p.stdio[3].write(JSON.stringify({id,method,params,sessionId})+'\0')})
const attach=async targetId=>{const s=(await send('Target.attachToTarget',{targetId,flatten:true})).result.sessionId;await send('Runtime.enable',{},s);return{s,ev:async e=>{const r=await send('Runtime.evaluate',{expression:e,returnByValue:true,awaitPromise:true,userGesture:true},s);if(r.error||r.result.exceptionDetails)throw Error(JSON.stringify(r.error??r.result.exceptionDetails.exception?.description));return r.result.result.value}}}
const L=await send('Extensions.loadUnpacked',{path:process.env.EXT});const id=L.result?.id;check('拡張機能の ID',id==='giefmemidngfoliglekdfaimacebdjii',id??L)
await sleep(1000);const target=async f=>until(async()=>(await send('Target.getTargets',{filter:[{}]})).result.targetInfos.find(f))
const sw=await attach((await target(t=>t.type==='service_worker'&&t.url.includes(id))).targetId)
await until(()=>sw.ev('!!chrome.runtime.sendNativeMessage'));const msg=(op,params,i=1)=>sw.ev(`chrome.runtime.sendNativeMessage('net.y_shin.notyra.annotator',${JSON.stringify({v:1,id:i,op,params})}).catch(e=>String(e))`)
const first=Date.now();const st=await msg('status');check('status',st?.ok&&st.result.ready,st);const t=[Date.now()-first];for(let i=0;i<5;i++){const b=Date.now();await msg('status');t.push(Date.now()-b)}console.log('     往復 ms',t.join(' '))
const many=await sw.ev(`Promise.all(Array.from({length:30},(_,i)=>chrome.runtime.sendNativeMessage('net.y_shin.notyra.annotator',{v:1,id:i,op:'status'}).then(r=>r.ok,e=>String(e))))`);check('30 件の同時接続',many.every(x=>x===true),many.filter(x=>x!==true))
await sw.ev('chrome.storage.local.set({consent:1})');await sleep(500)
const page=await attach((await send('Target.createTarget',{url})).result.targetId);const SR="[...document.documentElement.children].find(e=>e.shadowRoot)?.shadowRoot"
await until(()=>page.ev('document.readyState==="complete"'));await sleep(500)
await sw.ev(`chrome.tabs.query({}).then(l=>Promise.allSettled(l.filter(t=>t.url?.startsWith('http')).map(t=>chrome.scripting.executeScript({target:{tabId:t.id},files:['content.js']}))))`)
const mouse=(type,x,y)=>send('Input.dispatchMouseEvent',{type,x,y,button:'left',buttons:type==='mouseReleased'?0:1,clickCount:1},page.s)
const r=await page.ev(`(()=>{const g=document.createRange();g.selectNodeContents(document.querySelector('#a'));const r=g.getBoundingClientRect();return{x:r.x,y:r.y+r.height/2,w:r.width}})()`)
await until(async()=>{await mouse('mousePressed',r.x+1,r.y);await mouse('mouseMoved',r.x+r.w/2,r.y);await mouse('mouseMoved',r.x+r.w-1,r.y);await mouse('mouseReleased',r.x+r.w-1,r.y);await sleep(300);return page.ev(`!!${SR}?.getElementById('adder')&&!${SR}.getElementById('adder').hidden`)})
const b=await page.ev(`(()=>{const r=${SR}.querySelector('.command:nth-child(2)').getBoundingClientRect();return{x:r.x+r.width/2,y:r.y+r.height/2}})()`);await mouse('mousePressed',b.x,b.y);await mouse('mouseReleased',b.x,b.y)
const md=()=>readdirSync(notes).filter(f=>f.endsWith('.md'));check('ページの操作でハイライトを保存',await until(()=>md().length===1),md());if(md()[0]){const s=readFileSync(notes+'/'+md()[0],'utf8');check('内容',s.includes('> 最初の段落には大切な説明があります。')&&s.includes('annotationTarget: "'+url))}
await stop(n);const d=await msg('status');check('終了後は未起動と分かる',d?.error==='notRunning',d)
n=start();check('開き直すと、そのまま使える',await until(async()=>(await msg('status'))?.ok,20000))
// 中継を直接動かし、拒否すべき接続を確かめる
const relay=(cmd,who='giefmemidngfoliglekdfaimacebdjii')=>{const m=Buffer.from(JSON.stringify({v:1,id:1,op:'status'})),h=Buffer.alloc(4);h.writeUInt32LE(m.length);const x=spawnSync(cmd[0],[...cmd.slice(1),`chrome-extension://${who}/`],{input:Buffer.concat([h,m])});return{status:x.status,...JSON.parse(x.stdout.subarray(4).toString()||'{}')}}
const own=relay(app);check('同じ Notyra',own.ok,own);const ext=relay(app,'a'.repeat(32));check('他の拡張機能を拒否',ext.status===1&&!('ok' in ext),ext)
if(process.env.SUDO){if(mac){/* 場所はユーザーごとに違うので、相手の確認まで進むようにリンクする */const d=execFileSync('sudo',['-n','getconf','DARWIN_USER_DIR']).toString().trim()+'net.y-shin.notyra/annotator';execFileSync('sudo',['-n','mkdir','-p',d]);execFileSync('sudo',['-n','ln','-sfn',sock,d+'/notyra.sock']);console.log('     別のユーザーの場所',d)}const x=relay(['sudo','-n','env','HOME='+H,...app]);check('別のユーザーを拒否',x.error==='untrustedPeer',x)}
if(process.env.OTHER){const x=relay([process.env.OTHER]);check('別の Notyra を拒否',x.error==='untrustedPeer',x)}
await Promise.race([send('Browser.close'),sleep(3000)]);p.kill();await stop(n);console.log(browser,app.join(' '),ok,'ok',bad,'failed');process.exit(bad?1:0)
