// 按已核验的实际追价量排序，两版同拍共用指针，不把同股同日当作同一盘口。
const sellEvents=/*EVENTS*/null;
let syncTick=null;
function isChase(r,order){
  return order.side==="S" && r.events[order.start]?.[0].includes(order.owner);
}
function listEvents(){
  const id=Number($("syncEdition").value);
  const items=[];
  for(const [key,pair] of Object.entries(sellEvents[$("price").value])){
    for(const [t,[ids,qty]] of Object.entries(pair[id])){
      items.push({key,t:Number(t),ids,qty});
    }
  }
  items.sort((a,b)=>b.qty-a.qty||a.key.localeCompare(b.key)||a.t-b.t);
  setOptions("syncEvent",[["","共 "+num(items.length)+" 次 · 按追价股数定位"],...items.map(({key,t,ids,qty})=>{
    const [seed,day,code]=key.split("/");
    return [key+"/"+t,code+"　种子 "+seed+"　第 "+day+" 日　"+time(t)+"　"+ids.length+" 户　"+num(qty)+" 股"];
  })]);
}
$("syncEdition").onchange=listEvents;
$("syncEvent").onchange=()=>{
  if(!$("syncEvent").value)return;
  const [seed,day,code,t]=$("syncEvent").value.split("/");
  $("seed").value=seed;
  $("day").value=day;
  $("code").value=code;
  $("account").value="";
  $("side").value="S";
  load(false,Number(t));
};
function wireEvents(seed,day,code,target){
  const key=[seed,day,code].join("/");
  const group=sellEvents[$("price").value][key];
  const ticks=[];
  for(const id of indices){
    const record=chart.charts[id];
    record.events=group?group[id]:{};
    ticks.push(...Object.keys(record.events).map(Number));
  }
  if(target!==null&&!ticks.includes(target))throw new Error("所选拍缺少同步杀跌记录");
  if(target===null)$("syncEvent").value="";
  syncTick=target!==null?target:ticks.length?Math.min(...ticks):null;
  $("sort").querySelector('[value="sync"]').disabled=syncTick===null;
  if(target!==null)$("sort").value="sync";
  if(syncTick===null&&$("sort").value==="sync")$("sort").value="delay";
}
function showEvent(t){
  const values=chart.charts.map((r,id)=>{
    const hit=r.events[t];
    return names[id]+" "+Object.keys(r.events).length+" 次"+(hit?"　<b>"+hit[0].join("、")+" 追卖 "+num(hit[1])+" 股</b>":"");
  });
  $("syncDetails").innerHTML="全天 · "+values.join("　/　")+"　当前 "+time(t);
}
function syncSpan(){
  const lo=syncTick<=135?16:136,hi=syncTick<=135?135:252;
  const start=Math.max(lo,Math.min(hi-20,syncTick-12));
  return [start,start+20,syncTick-6,syncTick];
}
