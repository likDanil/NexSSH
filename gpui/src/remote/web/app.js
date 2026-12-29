'use strict'
const $ = id => document.getElementById(id)
const page = $('page'), sheet = $('sheet'), nav = $('nav')
const esc = v => String(v ?? '').replace(/[&<>"']/g, c => '&#' + c.charCodeAt(0) + ';')
const icons = {
  settings:'M3 6h4m4 0h10M3 18h10m4 0h4M9 4a2 2 0 1 0 0 4 2 2 0 0 0 0-4M15 16a2 2 0 1 0 0 4 2 2 0 0 0 0-4M3 12h10m4 0h4M15 10a2 2 0 1 0 0 4 2 2 0 0 0 0-4',
  home:'M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z',
  server:'M4 3h16a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1z M4 14h16v7H4z M7 6.5h1 M7 17.5h1',
  terminal:'M5 5l7 7-7 7 M13 19h7',
  folder:'M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z',
  ai:'M10 3C9 10 8 11 2 12c6 1 7 2 8 9 1-7 2-8 8-9-6-1-7-2-8-9z M19 2v6 M16 5h6 M19 16v5 M16.5 18.5h5',
  transfer:'M3 7h17l-4-4 M21 17H4l4 4',
  shield:'M12 2l8 3v6q0 7-8 11-8-4-8-11V5z M9 12l2 2 4-4',
  bell:'M5 10a7 7 0 0 1 14 0c0 6 2 5 2 7H3c0-2 2-1 2-7 M10 20q2 2 4 0',
  file:'M6 3h8l5 5v13H6z M14 3v6h5',
  time:'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0 M12 7v5l3 2',
  right:'M9 6l6 6-6 6', up:'M5 11l7-7 7 7 M12 4v16',
  upload:'M8 8l4-4 4 4 M12 4v11 M4 15v5h16v-5',
  download:'M8 11l4 4 4-4 M12 3v12 M4 16v5h16v-5',
  refresh:'M20 10a8 8 0 0 0-14-4L3 9m0-5v5h5 M4 14a8 8 0 0 0 14 4l3-3m0 5v-5h-5',
  close:'M6 6l12 12M18 6L6 18', ok:'M4 12l5 5L20 6',
  cloud:'M6 19H5a4 4 0 1 1 0-8 7 7 0 0 1 14-1 4.5 4.5 0 1 1 0 9z',
  phone:'M6 2h12v20H6z M11 18h2',
  link:'M5 9l4-4a6 6 0 0 1 8 0 M8 12l2-2a4 4 0 0 1 5 0 M12 15h.1 M3 19h18'
}
const icon = (key,n=21) => '<svg aria-hidden="true" width="'+n+'" height="'+n+'" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="'+icons[key]+'"/></svg>'
const tile = (key,cls='') => '<div class="tile '+cls+'">'+icon(key)+'</div>'
const btn = (a, label, cls='secondary', data='') => '<button type="button" data-a="'+a+'" class="'+cls+'" '+data+'>'+label+'</button>'
const ib = (a,key,title,mark=false) => btn(a,icon(key),'ico'+(mark?' marked':''),'aria-label="'+esc(title)+'"')
const title = (s,extra='') => '<div class="title"><h1>'+s+'</h1>'+extra+'</div>'
const empty = (ic,s,p='') => '<div class="empty">'+tile(ic,'gray')+'<h3>'+s+'</h3><p>'+p+'</p></div>'
const section = (s,v='') => '<div class="between section"><h2>'+s+'</h2><small>'+v+'</small></div>'
const fmt = n => n<1024?n+' B':n<1048576?(n/1024).toFixed(1)+' KB':(n/1048576).toFixed(1)+' MB'
const pct = x => Math.max(0,Math.min(100,Math.round(Number(x)||0)))
const bar = n => '<progress value="'+pct(n)+'" max="100"></progress>'
const clock = at => new Date(at).toLocaleTimeString([], {hour:'2-digit', minute:'2-digit'})
const t = (ru,en) => english?en:ru
let english = !navigator.language.startsWith('ru')
let key = sessionStorage.getItem('nexssh') || ''
let state, view='home', timer, epoch=0, busy=false, retry=0, toastTimer, seen=false
let terminal='', storage='', dir='', list=null, listEpoch=0, listed=false, fileError='', pendingFile
let category='all', lastOffline=false, alerts=[], localTransfers=[]
const tab = id => state?.tabs.find(t=>t.id===id)
const available = type => state.tabs.filter(t=>t.online && (!type || t.type===type))
const accessName = a => ({terminal:t('Терминал','Terminal'),files:t('Файлы','Files'),approvals:t('Запросы ИИ','AI requests'),connect:t('Запуск SSH и S3','Open SSH and S3'),tunnels:t('Туннели','Tunnels')})[a]
const names = () => ({home:t('Обзор','Overview'),terminal:t('Терминал','Terminal'),folder:t('Файлы','Files'),ai:t('Агенты','Agents'),transfer:t('Передачи','Transfers')})
const status = a => ({done:t('Готово','Done'),running:t('В работе','Running'),failed:t('Ошибка','Failed'),denied:t('Отклонено','Denied'),waiting:t('Ожидает','Waiting')})[a] || '—'
const textStatus = a => '<span class="'+({failed:'bad',denied:'bad',waiting:'warn',done:'good'}[a]||'muted')+'">'+status(a)+'</span>'
const set = (el,s) => { if(el && el._html!==s){el.innerHTML=s; el._html=s} }
function toast(s) {
  $('toast').textContent=s
  $('toast').hidden=false
  clearTimeout(toastTimer)
  toastTimer=setTimeout(()=>$('toast').hidden=true,3800)
}
function errorMessage(e) {
  return ({423:t('Завершите действие в открытом окне на ПК','Finish the open dialog on the PC'),
    401:t('Сеанс завершён','Session ended'),403:t('Доступ закрыт','Access denied'),
    404:t('Вкладка закрыта','Tab closed'),409:t('Запрос устарел или имя уже занято','Request expired or name taken'),
    413:t('Максимальный размер файла — 8 МиБ','File limit is 8 MiB'),429:t('Подождите несколько секунд','Wait a few seconds'),
    400:t('Проверьте путь, имя и права доступа','Check path, filename and permissions')})[e.status] || t('Нет ответа от NexSSH','NexSSH is unavailable')
}
async function api(op, fields={}, file=null) {
  const token=key
  const headers={'x-nexssh':'1','Authorization':'Bearer '+token}
  const meta=JSON.stringify({op,...fields})
  if(file) headers['x-file']=btoa(Array.from(new TextEncoder().encode(meta),b=>String.fromCharCode(b)).join(''))
  else headers['Content-Type']='application/json'
  const path=op==='resume'?'/nexssh/resume':file?'/upload':'/api'
  const r=await fetch(path,{method:'POST',headers,body:file||meta,redirect:'error',credentials:'same-origin',signal:AbortSignal.timeout(file||op==='download'?76000:14000)})
  if(token!==key) throw new Error('session changed')
  if(!r.ok){
    if(r.status===401&&token){
      const stale=op==='state'&&(!state||state.remembered&&lastOffline)
      reset(stale)
      if(stale)void resume()
    }
    throw r
  }
  return op==='download'?r.blob():r.json()
}
function reset(restoring=false){
  epoch++; listEpoch++; clearTimeout(timer); sheet.close(); sheet.innerHTML=''
  document.body.classList.remove('offline')
  key=''; sessionStorage.removeItem('nexssh'); state=null; view='home'; seen=false
  terminal=storage=dir=fileError=''; list=pendingFile=null; listed=false; category='all'
  localTransfers=[]; alerts=[]; retry=0; lastOffline=false; $('upload').value=''
  if(restoring){nav.hidden=true; set($('tools'),'');set(page,'')}
  else showPair()
}
async function resume(){
  const start=epoch
  try{
    const login=await api('resume')
    if(start!==epoch)return
    key=login.token;sessionStorage.setItem('nexssh',key);epoch++
    schedule(0)
  }catch(e){
    if(start!==epoch)return
    showPair()
    if(e.status===409)toast(t('На ПК уже активен другой сеанс.','Another session is active on the PC.'))
    else if(e.status!==401)toast(errorMessage(e))
  }
}
function showPair(code=''){
  nav.hidden=true; set($('tools'),'')
  set(page,'<section class="welcome card">'+tile(code?'shield':'phone')+'<h1>'+
    (code?t('Сверьте код','Check your code'):t('Подключение к ПК','Connect to your PC'))+'</h1>'+
    (code?'<div class="code">'+esc(code)+'</div><p>'+t('Сверьте цифры и подтвердите устройство в настройках NexSSH Remote на ПК. Код действует 90 секунд.','Match these digits and allow the device in NexSSH Remote settings on your PC within 90 seconds.')+'</p>'+btn('logout',t('Отменить','Cancel'),'secondary wide'):
      '<p>'+t('Подтвердите подключение на ПК в настройках NexSSH Remote. Данные передаются по HTTP без шифрования.','Confirm the device in NexSSH Remote settings on your PC. HTTP traffic is unencrypted.')+'</p>'+btn('pair',t('Подключить устройство','Pair device'),'primary wide'))+'</section>')
}
function badge(label){return '<span class="badge"><i class="dot"></i>'+label+'</span>'}
function graph(lines){
  if(!lines?.length) return ''
  return '<svg class="graph" aria-hidden="true" viewBox="0 0 60 16" preserveAspectRatio="none">'+lines.map(line=>'<polyline stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" vector-effect="non-scaling-stroke" fill="none" points="'+line.map(([x,y])=>Number(x)+','+Number(y)).join(' ')+'"/>').join('')+'</svg>'
}
function metric(label,n){
  return '<div class="metric"><small>'+label+'</small><div><strong>'+(Number.isFinite(n)?pct(n)+'%':'—')+'</strong></div>'+bar(n)+'</div>'
}
function stats(m){
  if(!m)return ''
  return '<div class="stats">'+metric('CPU',parseFloat(m.cpu.replace(',','.')))+metric('RAM',m.memory?.[1]*100)+metric(t('Диск','Disk'),m.disk?.[1]*100)+'</div>'
}
function server(s){
  const m=s.metrics
  const subtitle=s.connecting?t('Подключение…','Connecting…'):s.buckets?.length?t('Выбрать бакет','Select bucket'):s.saved?t('Подключить','Connect'):s.online?(s.type==='S3'?(s.writable?t('Чтение и запись','Read and write'):t('Только чтение','Read only')):t('Подключён','Connected')):t('Отключён','Offline')
  return btn('server','<div class="row">'+tile(s.type==='S3'?'cloud':'server',s.online?s.type==='S3'?'blue':'':'gray')+'<div class="flex"><h3 class="trim">'+esc(s.name)+'</h3><small><i class="dot '+(s.online?'good':'muted')+'"></i>'+s.type+' · '+subtitle+'</small></div>'+graph(m?.graph)+icon('right',16)+'</div>'+stats(m)+
    (m&&(m.uptime||m.network)?'<div class="foot between"><span class="row">'+icon('time',15)+esc(m.uptime)+'</span><span>'+esc(m.network)+'</span></div>':''),'card server','data-tab="'+esc(s.id)+'"')
}
function home(){
  const live=available().length
  const req=state.requests[0]
  const prompt=req?btn('go','<div class="row">'+tile('ai')+'<div class="flex"><h3>'+t('Ждут решения','Awaiting approval')+' · '+state.requests.length+'</h3><small class="trim">'+esc(req.agent)+' · '+esc(req.server)+'</small></div>'+icon('right',17)+'</div>','prompt','data-view="ai"'):''
  const total=state.tabs.length
  const filters=[['all',t('Все','All'),total],['online',t('В сети','Online'),live],['offline',t('Не в сети','Offline'),total-live]]
  const rows=state.tabs.filter(s=>category==='all'||s.online===(category==='online'))
  return title(t('Обзор','Overview'),lastOffline?'<span class="warn">'+t('Нет связи','Reconnecting')+'</span>':badge(t('ПК на связи','PC online')))+prompt+
    section(t('Подключения','Connections'),live+' / '+total)+
    (total?'<div class="tabs">'+filters.map(([id,n,count])=>btn('filter',n+' '+count,id===category?'active':'','data-filter="'+id+'"')).join('')+'</div>':'')+
    (rows.length?'<div class="grid">'+rows.map(server).join('')+'</div>':empty('server',t('Нет подключений','No connections'),total?t('Попробуйте другой фильтр','Try another filter'):t('Сохраните профиль на ПК и разрешите запуск SSH и S3 при привязке телефона.','Save a profile on the PC and allow opening SSH and S3 when pairing.')))
}
function settings(){
  const x=state.tunnel
  const top=title(t('Настройки','Settings'),ib('go-home','close',t('Закрыть','Close')))+
    btn('device',icon('shield')+t('Права устройства и выход','Device access and sign out'),'secondary wide')
  if(!x)return top+section(t('Туннели','Tunnels'))+denied('tunnels')
  const labels={'tunnel.ready':t('Подключён','Connected'),'tunnel.waiting':t('Ожидание сети','Waiting for network'),
    'tunnel.firstPoll':t('Ожидание запроса','Awaiting first request'),'tunnel.starting':t('Запуск…','Starting…'),'tunnel.working':t('Выполняется…','Working…')}
  const label=labels[x.phase]||(x.failed?t('Ошибка подключения','Connection failed'):t('Остановлен','Stopped'))
  const control=(op,label,cls='secondary')=>btn('tunnel',label,cls,'data-op="'+op+'"')
  const agent='<article class="card"><div class="row">'+tile('link',x.phase==='tunnel.ready'?'':'gray')+
    '<div class="flex"><h3>OpenAI</h3><small>'+label+'</small></div></div>'+
    (!x.configured?'<p>'+t('Сначала настройте туннель на ПК в разделе «ИИ-агенты».','Configure the tunnel in AI agents on the PC first.')+'</p>':
      '<div class="between section">'+t('Автозапуск туннеля','Start tunnel automatically')+
      control(x.auto?'autoOff':'autoOn',x.auto?t('Вкл','On'):t('Выкл','Off'),x.auto?'primary':'secondary')+'</div>'+
      (!x.running?'<p>'+t('Включите ИИ-агенты на ПК.','Enable AI agents on the PC.')+'</p>':
       x.phase==='tunnel.working'?'':'<div class="end">'+(x.phase?control('stop',t('Остановить','Stop'),'danger')+control('restart',t('Перезапустить','Restart')):control('start',t('Подключить','Connect'),'primary'))+'</div>'))+'</article>'
  const sessions=x.sessions.map(s=>{
    const rule=(f,i,active)=>{
      const action=(op,name)=>btn('forward',name,'secondary','data-tab="'+esc(s.tab)+'" data-op="'+op+'" data-i="'+i+'"')
      return '<div class="rule"><small>'+esc(f.description)+'</small><div class="end">'+
        (active?action('stop',t('Остановить','Stop'))+action('restart',t('Перезапустить','Restart'))+
          (['127.0.0.1','::1','localhost'].includes(f.spec.bindHost)?action('port',t('Изменить порт','Change port')):''):action('start',t('Запустить','Start')))+'</div></div>'
    }
    return '<article class="card"><h3>'+esc(s.name)+'</h3>'+
      (s.active.map((f,i)=>rule(f,i,true)).join('')+s.inactive.map((f,i)=>rule(f,i,false)).join('')||
      '<small>'+t('Нет правил проброса','No forwarding rules')+'</small>')+'</article>'
  }).join('')
  return top+section(t('Туннель ИИ-агентов','AI agent tunnel'))+agent+section(t('Проброс портов SSH','SSH port forwarding'))+
    (sessions?'<div class="stack">'+sessions+'</div>':btn('go-home',t('К подключениям','Go to connections'),'secondary wide'))
}
function offlineProfiles(type){
  const items=state.tabs.filter(s=>s.profile&&!s.online&&(!type||s.type===type))
  return items.length?'<div class="grid">'+items.map(server).join('')+'</div>':state.access.connect?empty('server',t('Нет сохранённых профилей','No saved profiles')):denied('connect')
}
function denied(scope){
  return empty('shield',accessName(scope)+' · '+t('нет доступа','access restricted'),t('При подключении устройства разрешите этот раздел на ПК.','Enable this permission on the PC when pairing your device.'))
}
function picker(items,id){
  return '<select id="picker" aria-label="'+t('Подключение','Connection')+'">'+items.map(s=>'<option value="'+esc(s.id)+'" '+(s.id===id?'selected':'')+'>'+esc(s.name)+' · '+s.type+'</option>').join('')+'</select>'
}
function term(){
  const top=title(t('Терминал','Terminal'),'<span class="tag">SSH</span>')
  if(!state.access.terminal)return top+denied('terminal')
  const targets=available('SSH')
  if(!targets.length)return top+offlineProfiles('SSH')
  if(!terminal)terminal=targets[0].id
  if(!targets.some(x=>x.id===terminal))return top+empty('terminal',t('Вкладка закрыта','Tab closed'))+btn('select-term',t('Выбрать вкладку','Choose another tab'),'secondary wide')
  return top+picker(targets,terminal)+'<pre id="screen" tabindex="0" dir="ltr"></pre><form class="row" id="send">'+
    '<input id="cmd" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" maxlength="4096" placeholder="'+t('Команда','Command')+'" aria-label="'+t('Команда','Command')+'"><button class="primary" aria-label="'+t('Отправить','Send')+'">'+icon('up')+'</button></form>'+
    '<div class="between"><small>'+t('Ввод в открытую вкладку ПК','Typing into the live PC tab')+'</small>'+btn('interrupt','Ctrl + C','muted')+'</div>'
}
async function screen(){
  const el=$('screen'), id=terminal
  if(!el||document.hidden)return
  const data=await api('terminal',{tab:id})
  if(id!==terminal||!el.isConnected||el.textContent===data.text)return
  const follow=el.scrollTop+el.clientHeight>=el.scrollHeight-18
  el.textContent=data.text
  if(follow)el.scrollTop=el.scrollHeight
}
async function send(text){
  const id=terminal, input=$('cmd')
  if(!input||input.disabled)return
  if(lastOffline)return toast(t('Дождитесь восстановления связи','Wait for reconnection'))
  input.disabled=true
  try { await api('write',{tab:id,text}); if(text!=='\x03')input.value=''; await screen() }
  finally{input.disabled=false;if(input.isConnected)input.focus()}
}
function files(){
  const top=title(t('Файлы','Files'),ib('reload','refresh',t('Обновить','Refresh')))
  if(!state.access.files)return top+denied('files')
  const sources=available()
  if(!sources.length)return top+offlineProfiles()
  if(!sources.some(s=>s.id===storage)) chooseStorage(sources[0].id)
  const s=tab(storage)
  const root=s.type==='S3'?s.root.replace(/\/+$/,''):'/'
  const items=list?.items||[]
  const rows=items.map((f,i)=>btn('item',icon(f.folder?'folder':'file')+'<div class="flex"><div class="trim">'+esc(f.name)+'</div>'+
    '<small>'+(f.folder?t('Папка','Folder'):fmt(f.size))+'</small></div>'+icon(f.folder?'right':'download',17),'item','data-i="'+i+'" '+(!f.folder&&!f.file?'disabled':''))).join('')
  return top+picker(sources,storage)+'<div class="row path">'+(dir!==root&&dir?ib('parent','up',t('Выше','Up')):'')+
    '<div class="mono flex">'+esc(dir||'/')+'</div>'+(s.writable?ib('upload','upload',t('Загрузить','Upload')):'')+'</div>'+
    (fileError?empty('folder',fileError)+btn('reload',t('Обновить','Refresh'),'secondary wide'):
    !list?empty('folder',t('Загрузка…','Loading…')):!items.length?empty('folder',t('Пустая папка','Empty folder')):
    '<div class="list card">'+rows+'</div>'+(items.length<list.total?btn('more',t('Показать ещё','Show more'),'secondary wide'):''))
    +'<p class="small section">'+(s.writable?t('До 8 МиБ на файл · Без перезаписи','Up to 8 MiB per file · No overwrites'):t('Только чтение','Read only'))+'</p>'
}
function chooseStorage(id){storage=id;dir=tab(storage)?.root||'';listEpoch++;list=null;listed=false;fileError=''}
async function browse(path,more=false){
  const active=++listEpoch
  listed=true;fileError=''
  if(!more)list=null
  dir=path
  render()
  try{
    const result=await api('list',{tab:storage,path,offset:more?list.items.length:0})
    if(active!==listEpoch)return
    if(more) result.items=list.items.concat(result.items)
    list=result; dir=list.path
  }catch(e){if(active===listEpoch)fileError=errorMessage(e)}
  finally{if(active===listEpoch&&view==='folder'&&state)render()}
}
function confirmFile(file,upload){
  if(file.size>8388608)return toast(errorMessage({status:413}))
  pendingFile={file,upload,id:storage,path:dir}
  const label=upload?t('Загрузить','Upload'):t('Скачать','Download')
  dialog(label,'<h3>'+esc(file.name)+'</h3><p>'+esc(tab(storage).name)+' · '+esc(dir||'/')+' · '+fmt(file.size)+'</p>'+
    btn('transfer',label,'primary wide'))
}
async function transfer(){
  if(!pendingFile)return
  const {file,upload,id,path}=pendingFile
  pendingFile=null
  sheet.close()
  if(!tab(id)?.online)return
  const op=upload?'upload':'download', pc=t('Браузер','Browser')
  const record={name:file.name,from:upload?pc:tab(id).name,to:upload?tab(id).name:pc,size:file.size,status:'running',sent:0}
  localTransfers.unshift(record); localTransfers.length=Math.min(localTransfers.length,16)
  toast(t('Идёт передача…','Transferring…'))
  const session=key
  try {
    const result=await api(op,{tab:id,path,name:file.name},upload?file:null)
    if(key!==session)return
    if(!upload){
      const a=document.createElement('a')
      a.href=URL.createObjectURL(result);a.download=file.name;a.click()
      setTimeout(()=>URL.revokeObjectURL(a.href),30000)
    }
    record.status='done';record.sent=file.size
    toast(t('Передача завершена','Transfer complete'))
    if(upload&&id===storage&&path===dir&&view==='folder')await browse(path)
  }catch(e){ record.status='failed';throw e }
  finally{if(state)render()}
}
function agents(){
  const requests=state.requests.map(r=>'<article class="card"><div class="row">'+tile('ai','amber')+
    '<div class="flex"><h3>'+esc(r.agent)+'</h3><small>'+esc(r.server)+esc(r.tab)+'</small></div><span class="tag">'+r.seconds+' '+t('сек','sec')+'</span></div>'+
    '<div class="foot">'+esc(r.tool)+'</div><pre>'+esc(r.detail)+'</pre>'+(r.preview?'<p>'+t('Предпросмотр','Preview')+'</p><pre>'+esc(r.preview)+'</pre>':'')+
    '<div class="end">'+btn('deny',t('Отклонить','Deny'),'secondary','data-id="'+r.id+'"')+btn('review',t('Разрешить','Allow'),'primary','data-id="'+r.id+'"')+'</div></article>').join('')
  const log=state.activity.map(a=>'<div class="item"><div class="flex"><b>'+esc(a.agent)+'</b> · '+esc(a.tool)+'<p class="small">'+esc(a.server)+' · '+clock(a.at)+'</p></div>'+textStatus(a.status)+'</div>').join('')
  return title(t('ИИ-агенты','AI agents'),'<span class="tag">'+state.requests.length+' '+t('в очереди','pending')+'</span>')+
    '<div class="stack">'+(state.access.approvals?requests||empty('ok',t('Запросов нет','All caught up')):denied('approvals'))+'</div>'+
    section(t('Журнал действий','Activity'))+(log?'<div class="card list">'+log+'</div>':empty('time',t('Здесь появятся действия ИИ','No agent activity yet')))
}
function transfers(){
  const top=title(t('Передачи','Transfers'))
  if(!state.access.files)return top+denied('files')
  const rows=localTransfers.concat(state.transfers)
  return top+(rows.length?'<div class="stack">'+rows.map(r=>'<article class="card"><div class="row">'+tile('transfer','blue')+
    '<div class="flex"><h3 class="trim">'+esc(r.name)+'</h3><small>'+esc(r.from)+' → '+esc(r.to)+'</small></div>'+textStatus(r.status)+'</div>'+
    '<div class="foot between"><span>'+fmt(r.size)+'</span><span>'+(r.status==='running'?fmt(r.sent):'')+'</span></div>'+
    (r.status==='running'&&!r.sent?'<progress></progress>':bar(r.status==='done'?100:100*r.sent/r.size))+'</article>').join('')+'</div>':
    empty('transfer',t('Нет передач','No transfers'),t('Здесь появятся передачи из браузера и между окнами NexSSH.','Transfers from the browser and between NexSSH file windows will appear here.')))
}
function dialog(label,body){
  sheet.innerHTML='<div class="between"><h2>'+label+'</h2>'+ib('close','close',t('Закрыть','Close'))+'</div>'+body
  if(!sheet.open)sheet.showModal()
}
function device(){
  dialog(t('Доступ устройства','Device access'),'<p>'+esc(location.origin)+'</p>'+
    Object.keys(state.access).map(a=>'<div class="item"><div class="flex">'+accessName(a)+'</div>'+(state.access[a]?badge(t('Разрешено','Allowed')):'—')+'</div>').join('')+
    (state.remembered?
      '<p>'+t('Автовход разрешён на этом устройстве. Выход удалит браузер из доверенных устройств на ПК.','Automatic sign-in is enabled. Signing out removes this browser from trusted devices on the PC.')+'</p>'+btn('logout',t('Выйти и забыть устройство','Sign out and forget device'),'danger wide'):
      '<p>'+t('Разовый сеанс. Для автовхода включите «Запомнить устройство» при следующем подключении на ПК.','One-time session. Enable Remember device on the PC next time to sign in automatically.')+'</p>'+btn('logout',t('Завершить сеанс','Sign out'),'danger wide')))
}
function events(){
  dialog(t('Уведомления','Notifications'),'<p>'+t('Новые события приходят, пока панель открыта на экране.','New events arrive while this page is visible.')+'</p>'+
    (window.isSecureContext&&'serviceWorker' in navigator&&'Notification' in window&&Notification.permission==='default'?btn('notify',t('Разрешить уведомления','Enable notifications'),'secondary wide'):'')+
    (alerts.map(a=>'<div class="item"><span class="flex">'+esc(a.message)+'</span><small>'+clock(a.at)+'</small></div>').join('')||empty('bell',t('Новых событий нет','No new events'))))
  seen=true;render()
}
function alertUser(message){
  alerts.unshift({message,at:Date.now()});alerts=alerts.slice(0,30);seen=false
  toast(message)
  if('Notification' in window&&Notification.permission==='granted'&&navigator.serviceWorker){
    navigator.serviceWorker.ready.then(r=>r.showNotification('NexSSH Remote',{body:t('Новое событие в панели','New event in the dashboard'),tag:'nexssh',icon:'/logo.png'})).catch(()=>{})
  }
}
function compare(prev,next){
  for(const r of next.requests)if(!prev.requests.some(p=>p.id===r.id))alertUser(t('Запрос ИИ · ','AI request · ')+r.server)
  for(const s of next.tabs){
    const old=prev.tabs.find(a=>a.id===s.id)
    if(!old)continue
    if(old.online&&!s.online)alertUser(s.name+t(' · отключён',' · disconnected'))
    if(parseFloat(s.metrics?.cpu)>=90&&!(parseFloat(old.metrics?.cpu)>=90))alertUser(s.name+' · CPU ≥ 90%')
  }
  for(const a of next.activity)if(a.status==='failed'&&!prev.activity.some(p=>p.id===a.id&&p.status==='failed'))alertUser(t('Ошибка · ','Error · ')+a.server)
  if(sheet.open&&$('approve')&&!next.requests.some(r=>String(r.id)===$('approve').dataset.id))sheet.close()
}
function render(){
  if(!state)return
  document.body.classList.toggle('offline',lastOffline)
  document.documentElement.lang=english?'en':'ru'
  nav.hidden=false
  set($('tools'),ib('events','bell',t('Уведомления','Notifications'),!seen&&alerts.length>0)+ib('settings','settings',t('Настройки','Settings')))
  set(nav,Object.entries(names()).map(([id,label])=>btn('go',icon(id,22)+label+
    (id==='ai'&&state.requests.length?'<span class="count">'+state.requests.length+'</span>':''),id===view?'active':'','data-view="'+id+'"'+(id===view?' aria-current="page"':''))).join(''))
  set(page,({home,terminal:term,folder:files,ai:agents,transfer:transfers,settings})[view]())
  if(view==='folder'&&!listed&&storage&&state.access.files&&available().length)browse(dir)
}
function go(name){
  if(name!=='settings'&&!Object.hasOwn(names(),name))return
  view=name;window.scrollTo(0,0);render()
  if(view==='terminal')screen().catch(e=>toast(errorMessage(e)))
  schedule(250)
}
function schedule(ms){
  clearTimeout(timer)
  if(key&&!document.hidden)timer=setTimeout(sync,ms)
}
let nextState=0
async function sync(){
  if(!key||document.hidden)return
  if(busy){schedule(350);return}
  const start=epoch
  busy=true
  try{
    if(lastOffline||!state||Date.now()>=nextState||view!=='terminal'){
      const data=await api('state')
      if(start!==epoch)return
      if(data.pending){showPair(data.pending);return}
      if(state)compare(state,data)
      state=data;english=data.english;lastOffline=false;nextState=Date.now()+4000
      render()
    }
    if(view==='terminal')await screen()
    retry=0
  }catch(e){
    if(start!==epoch)return
    if(!lastOffline)toast(errorMessage(e))
    if(!state){
      set(page,empty('link',t('Подключение прервано','Connection lost'),t('Повторяем попытку…','Trying again…'))+btn('logout',t('Завершить сеанс','Sign out'),'secondary wide'))
    }
    lastOffline=true;retry=Math.min(5,retry+1)
    if(state)render()
  }finally{
    busy=false
    if(start===epoch)schedule(retry?Math.min(30000,1000*2**retry):!state?1500:view==='terminal'&&$('screen')?1100:view==='transfer'||view==='ai'?2500:4500)
  }
}
async function action(b){
  const d=b.dataset
  if(d.a==='pair'){
    try{
      const pair=await api('pair')
      key=pair.token;sessionStorage.setItem('nexssh',key);epoch++
      showPair(pair.code);schedule(1000)
    }catch(e){
      if(e.status===409)return toast(t('На ПК уже есть запрос или активный сеанс. Отключите его в настройках Remote.','Revoke the existing session or request in PC settings first.'))
      throw e
    }
    return
  }
  if(d.a==='logout'){await api('logout');reset();return}
  if(d.a==='close'){sheet.close();return}
  if(!state)return
  if(lastOffline&&['allow','deny','transfer','connect','forward','tunnel'].includes(d.a))return toast(t('Дождитесь восстановления связи','Wait for reconnection'))
  switch(d.a){
    case 'settings':go('settings');break
    case 'go-home':go('home');break
    case 'tunnel':
      await api('tunnel',{text:d.op})
      schedule(350);break
    case 'change-port':{
      const port=Number($('forward-port').value)
      if(!Number.isInteger(port)||port<1024||port>65535)return $('forward-port').reportValidity()
      const request=sheet.forward
      sheet.close()
      await api('forward',{...request,port})
      schedule(250);break
    }
    case 'forward':{
      const session=state.tunnel?.sessions.find(s=>s.tab===d.tab)
      const f=session?.[d.op==='start'?'inactive':'active'][+d.i]
      if(!f)return
      const request={tab:d.tab,id:f.id||0,text:d.op,rule:f.spec}
      if(d.op==='port'){
        sheet.forward=request
        dialog(t('Изменить порт','Change port'),'<p>'+esc(f.description)+'</p><p>'+
          t('Только для текущего сеанса SSH. Сохранённое правило останется прежним.','This SSH session only. The saved rule stays unchanged.')+
          '</p><input required type="number" inputmode="numeric" id="forward-port" min="1024" max="65535" value="'+Number(f.spec.bindPort)+'"><div class="end">'+btn('change-port',t('Применить','Apply'),'primary')+'</div>')
        break
      }
      await api('forward',request)
      schedule(250);break
    }
    case 'connect':{
      const s=tab(d.tab)
      if(!s?.profile)return
      sheet.close()
      await api('connect',{tab:s.id,profile:s.profile,text:d.bucket||''})
      category='all';nextState=0
      toast(t('Подключение… Если потребуется подтверждение, проверьте ПК.','Connecting… Check the PC for any prompts.'))
      schedule(300);break
    }
    case 'go': go(d.view);break
    case 'filter': category=d.filter;render();break
    case 'device':device();break
    case 'events':events();break
    case 'notify':await Notification.requestPermission();events();break
    case 'server': {
      const s=tab(d.tab), m=s.metrics
      const connect=(label,bucket='')=>btn('connect',esc(label),'secondary wide','data-tab="'+esc(s.id)+'" data-bucket="'+esc(bucket)+'"')
      dialog(esc(s.name),'<p>'+s.type+' · '+(s.online?t('В сети','Online'):t('Отключён','Offline'))+'</p>'+stats(m)+
        (m?'<p>RAM · '+esc(m.memory?.[0])+'<br>'+t('Диск','Disk')+' · '+esc(m.disk?.[0])+'<br>'+esc(m.network)+'</p>':'')+
        (s.online?'<div class="end">'+(s.type==='SSH'&&state.access.terminal?btn('open-terminal',names().terminal,'secondary','data-tab="'+s.id+'"'):'')+
        (state.access.files?btn('open-files',names().folder,'primary','data-tab="'+s.id+'"'):'')+'</div>':
          s.connecting?t('Подключение…','Connecting…'):!s.profile?denied('connect'):
          s.buckets?.length?'<div class="stack">'+s.buckets.map(n=>connect(n,n)).join('')+'</div>':
          connect(s.saved?t('Подключить','Connect'):t('Подключить повторно','Reconnect'))))
      break
    }
    case 'open-terminal':sheet.close();terminal=d.tab;go('terminal');break
    case 'select-term':terminal='';go('terminal');break
    case 'open-files':sheet.close();chooseStorage(d.tab);go('folder');break
    case 'interrupt':await send('\x03');break
    case 'item':{const f=list.items[+d.i]; if(f.folder)await browse(f.path);else confirmFile(f,false);break}
    case 'reload':if(tab(storage)?.online)await browse(dir);break
    case 'more':await browse(dir,true);break
    case 'parent':await browse(dir.split('/').slice(0,-1).join('/')||(tab(storage).type==='SSH'?'/':''));break
    case 'upload':$('upload').click();break
    case 'transfer':await transfer();break
    case 'review':{
      const r=state.requests.find(x=>String(x.id)===d.id)
      if(!r)return
      dialog(t('Разрешить один раз?','Allow once?'),'<p>'+esc(r.agent)+' → '+esc(r.server)+esc(r.tab)+'</p><strong>'+esc(r.tool)+'</strong><pre>'+esc(r.detail)+'</pre>'+
        (r.preview?'<pre>'+esc(r.preview)+'</pre>':'')+'<div class="end">'+btn('close',t('Отмена','Cancel'))+btn('allow',t('Разрешить один раз','Allow once'),'primary','id="approve" data-id="'+r.id+'"')+'</div>')
      break
    }
    case 'deny':case 'allow':
      sheet.close()
      await api(d.a,{id:Number(d.id)})
      toast(d.a==='allow'?t('Разрешено один раз','Allowed once'):t('Отклонено','Denied'))
      schedule(80);break
  }
}
document.addEventListener('click',async event=>{
  const button=event.target.closest('button[data-a]')
  if(!button||button.disabled)return
  button.disabled=true
  try{await action(button)}catch(e){toast(errorMessage(e))}
  finally{button.disabled=false}
})
document.addEventListener('change',e=>{
  if(e.target.id==='picker'){
    if(view==='terminal'){terminal=e.target.value;go('terminal')}
    else{chooseStorage(e.target.value);render()}
  }
  if(e.target.id==='upload'){
    const file=e.target.files[0]
    if(file)confirmFile(file,true)
    e.target.value=''
  }
})
document.addEventListener('submit',e=>{
  e.preventDefault()
  if(e.target.id==='send')send($('cmd').value).catch(e=>toast(errorMessage(e)))
})
document.addEventListener('visibilitychange',()=>{nextState=0;schedule(0)})
window.addEventListener('online',()=>schedule(0))
if(window.isSecureContext&&'serviceWorker' in navigator)navigator.serviceWorker.register('/sw.js').catch(()=>{})
if(key) sync()
else void resume()
