const http = require('http');
function getJSON(url){return new Promise((res,rej)=>{http.get(url,r=>{let d='';r.on('data',c=>d+=c);r.on('end',()=>{try{res(JSON.parse(d))}catch(e){rej(e)}})}).on('error',rej)})}
function send(ws,id,method,params){return new Promise((resolve)=>{const h=(ev)=>{const m=JSON.parse(ev.data||ev.toString());if(m.id===id){ws.removeEventListener('message',h);resolve(m)}};ws.addEventListener('message',h);ws.send(JSON.stringify({id,method,params}))})}
(async()=>{
  const targets=await getJSON('http://127.0.0.1:9252/json');
  const page=targets.find(t=>t.type==='page'&&t.url.includes('8080'));
  if(!page) throw new Error('无页面');
  const ws=new WebSocket(page.webSocketDebuggerUrl);
  await new Promise(r=>ws.addEventListener('open',r,{once:true}));
  let id=0;
  // 强制刷新以加载最新 CSS，然后等待渲染
  await send(ws,++id,'Page.reload',{ignoreCache:true});
  await new Promise(r=>setTimeout(r,2500));
  const expr=`JSON.stringify((function(){
    const q=s=>document.querySelector(s);
    const H=s=>{const e=q(s);return e?Math.round(e.getBoundingClientRect().height):null};
    const W=s=>{const e=q(s);return e?Math.round(e.getBoundingClientRect().width):null};
    const grid=q('.main-grid');
    return {
      viewW: window.innerWidth, viewH: window.innerHeight,
      gridH: Math.round(grid.getBoundingClientRect().height),
      gridCols: getComputedStyle(grid).gridTemplateColumns,
      town: {panel:H('.town-panel'), head:H('.town-panel .panel-head'), wrap:H('.town-wrap'), legend:H('.town-panel .legend')},
      market:{panel:H('.market-panel'), head:H('.market-panel .panel-head'), chart:H('#indexChart'), tabs:H('#indexTabs'), priceHead:H('.price-head'), priceTable:H('#priceTable'), subHead:H('.market-panel .panel-head.sub'), traderList:H('#traderList')},
      side:  {panel:H('.side-panel'), head:H('.side-panel .panel-head'), eventFeed:H('#eventFeed'), subHead:H('.side-panel .panel-head.sub'), chatFeed:H('#chatFeed'), chatInput:H('.chat-input')},
      rank:  {panel:H('.rank-panel')}
    };
  })())`;
  const r=await send(ws,++id,'Runtime.evaluate',{expression:expr,returnByValue:true});
  console.log(JSON.stringify(JSON.parse(r.result.result.value),null,2));
  ws.close();
})().catch(e=>{console.error('FAIL',e.stack||e);process.exit(1)});
