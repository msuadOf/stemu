"use strict";
const $=id=>document.getElementById(id);
const meta=JSON.parse($("data").textContent);
const num=n=>n.toLocaleString("en-US");
const yuan=n=>n===null?"—":(n/100).toFixed(2);
const priceName=p=>p==="200"?"200 元档":"原价";
const title=k=>k.startsWith("matched-")?"估值同尺度 + "+meta.names[k.slice(8)]:meta.names[k];
const capture=()=>Object.fromEntries(["group","price","seed","code","day","cursor"].map(k=>[k,$(k).value]));
function stamp(i){
    if(i===0)return "09:25";
    if(i===238)return "15:00";
    const m=i<=120?569+i:659+i;
    return String(Math.floor(m/60)).padStart(2,"0")+":"+String(m%60).padStart(2,"0");
}
const cache=new Map(), waiting=new Map();
window.readSeed=(key,raw)=>{
    if(!waiting.has(key))throw new Error("收到未知分时包 "+key);
    waiting.get(key)(raw);
};
function load(key){
    if(cache.has(key))return cache.get(key);
    const p=new Promise((resolve,reject)=>{
        const el=document.createElement("script");
        waiting.set(key,raw=>{
            waiting.delete(key);
            if(Object.keys(raw).length!==125)reject(new Error("分时包缺股或缺日 "+key));
            else resolve(raw);
        });
        el.onload=el.onerror=()=>{
            el.remove();
            if(waiting.delete(key))reject(new Error("无法读取分时包 "+key));
        };
        el.src="packs/"+key+".js";
        document.head.append(el);
    });
    cache.set(key,p);
    for(const k of cache.keys()){
        if(cache.size<=4)break;
        if(!waiting.has(k))cache.delete(k);
    }
    return p;
}
async function decode(block){
    const bytes=Uint8Array.from(atob(block),c=>c.charCodeAt(0));
    const result=await new Response(new Blob([bytes]).stream().pipeThrough(new DecompressionStream("gzip"))).json();
    if(result.length!==239)throw new Error("分时时点缺失");
    return result;
}
let visible,serial=0;
const x=i=>77+i*2.4;
const value=(v,d)=>$("relative").checked?100*(v/d.prev-1):v;
function range(series){
    const prices=series.flatMap(r=>r.points.flatMap(t=>($("quotes").checked?[t[1],t[2],t[4],t[5]]:[t[1],t[2]]).filter(v=>v!==null).map(v=>value(v,r.day))));
    if(!prices.length)return null;
    const min=Math.min(...prices),max=Math.max(...prices);
    const gap=Math.max((max-min)*0.09,$("relative").checked?0.005:1);
    return [min-gap,max+gap];
}
function chart(r,bounds){
    const {day,points}=r;
    let svg='<svg class="chart" viewBox="0 0 666 258" aria-label="分时价格和成交量">';
    if(bounds){
        const [min,max]=bounds;
        const y=v=>12+135*(max-value(v,day))/(max-min);
        const labels=new Set();
        for(const f of [0,0.25,0.5,0.75,1]){
            const p=min+(max-min)*f, yy=147-135*f;
            const label=$("relative").checked?p.toFixed(3)+"%":yuan(Math.round(p));
            if(labels.has(label))continue;
            labels.add(label);
            svg+='<path stroke="#2b4153" d="M74 '+yy+'H650"/><text x="68" y="'+(yy+4)+'" text-anchor="end">'+label+'</text>';
        }
        const lines=$("quotes").checked?[[4,"#70cfff"],[5,"#f8ba71"]]:[];
        for(const [field,color] of [...lines,[2,"#74e2c8"],[1,"#f4f7ff"]]){
            let path="",start=true;
            for(const [i,t] of points.entries()){
                if(t[field]===null){start=true;continue;}
                const yy=y(t[field]).toFixed(2);
                path+=(start||i===121?"M":"L")+x(i).toFixed(1)+" "+yy;
                start=false;
            }
            svg+='<path d="'+path+'" stroke="'+color+'" stroke-width="'+(field>2?1.05:1.8)+'" fill="none"/>';
        }
        for(const [i,t] of points.entries())if(t[3])svg+='<circle cx="'+x(i)+'" cy="'+y(t[1])+'" r="1.8" fill="#f4f7ff"/>';
    }
    if(!day.qty)svg+='<text x="355" y="27" text-anchor="middle">全天无成交</text>';
    const maxVol=Math.max(...points.map(t=>t[3]));
    svg+='<text x="68" y="182" text-anchor="end">'+num(maxVol)+'</text><text x="68" y="220" text-anchor="end">股</text>';
    for(const [i,t] of points.entries()){
        if(!t[3])continue;
        const h=Math.max(1,50*t[3]/maxVol);
        svg+='<rect x="'+(x(i)-1)+'" y="'+(224-h)+'" width="2" height="'+h+'" fill="#4bbf9e"/>';
    }
    svg+='<path d="M74 224 H650 M366 6 V224" stroke="#476079" stroke-dasharray="3 3"/>';
    for(const [i,label,align] of [[0,"开盘","start"],[61,"10:30","middle"],[121,"11:30 / 13:00","middle"],[181,"14:00","middle"],[238,"收盘","end"]])
        svg+='<text x="'+x(i)+'" y="245" text-anchor="'+align+'">'+label+'</text>';
    return svg+'<rect class="mark" width="2.4" x="77" y="5" height="220" fill="#ffffff33" stroke="#e1e9f5" stroke-width=".65"/></svg>';
}
function point(){
    const i=+$("cursor").value;
    $("clock").textContent=stamp(i);
    $("link").href="index.html?"+new URLSearchParams(capture());
    if(!visible)return;
    document.querySelectorAll(".mark").forEach(mark=>mark.setAttribute("x",x(i)-1.2));
    document.querySelectorAll(".read").forEach((node,j)=>{
        const [t,last,avg,q,b,a,buy,sell]=visible[j].points[i];
        const info=q?"成交 "+num(q)+" 股":"当拍无成交";
        const book=t===10||t===255?"集合竞价":"买一 "+yuan(b)+"　卖一 "+yuan(a)+"　主买 / 主卖 "+num(buy)+" / "+num(sell)+" 股";
        node.textContent="最新 "+yuan(last)+"　均价 "+yuan(avg)+"　"+info;
        const div=document.createElement("div");div.textContent=book;node.append(div);
    });
}
function draw(){
    if(!visible)return;
    const shared=$("relative").checked;
    const limits=shared?range(visible):null;
    $("scale").textContent=(shared?"两图以各自前收为基准，共用涨跌幅轴":"两图各用独立价格轴")+"，成交量独立缩放";
    $("cards").innerHTML=visible.map(r=>{
        const d=r.day;
        return '<article><header class="row"><h3>'+title(r.name)+'</h3><small>前收 '+yuan(d.prev)+'　收盘 '+yuan(d.close)+' 元</small></header>'+
          '<div class="stats"><div><small>全天成交 · 股</small><b>'+num(d.qty)+'</b></div><div><small>双向 · 分钟</small><b>'+d.two+'</b></div><div><small>一分价差 · 分钟</small><b>'+d.one+'</b></div></div>'+
          '<div class="flex below">主买 / 主卖 '+num(d.active_buy)+' / '+num(d.active_sell)+' 股　缺买一 '+d.missing_bid+' 分钟</div>'+
          chart(r,shared?limits:range([r]))+'<div class="read"></div></article>';
    }).join("");
    for(const svg of document.querySelectorAll("#cards svg"))svg.onpointermove=e=>{
        const box=svg.getBoundingClientRect();
        $("cursor").value=Math.round(((e.clientX-box.left)*666/box.width-77)/2.4);
        point();
    };
    point();
}
function choose(values){
    for(const [k,v] of Object.entries(values))$(k).value=v;
    render();
}
function archive(p,paths){
    const keys=[...new Set([p+"-main",...Object.values(meta.groups).flatMap(g=>g[p].map(v=>p+"-"+v))])];
    $("totalTitle").textContent=priceName(p)+" · 全部路径";
    $("aggregate").tBodies[0].innerHTML=keys.map(k=>{
        const name=k.slice(p.length+1),index=paths.indexOf(name),s=meta.totals[k];
        const cells=[title(name),index===0?"对照":index===1?"实验":"—",...[s.two,s.missing_bid,s.both_missing,s.one,s.frozen60,s.lower,s.no_trade,s.zero101].map(num)];
        return '<tr class="'+(index===0?"base":index===1?"pick":"")+'">'+cells.map(c=>"<td>"+c+"</td>").join("")+"</tr>";
    }).join("");
}
function calendar(bags,code,day){
    let delta=-1,chosen=0;
    $("dots").replaceChildren(...meta.dates.map((date,i)=>{
        const pair=bags.map(b=>b[code+"/"+(i+1)][0]);
        const change=Math.abs(pair[0].two-pair[1].two);
        if(change>delta){delta=change;chosen=i+1}
        const label=date+"　"+pair.map(d=>num(d.qty)+" 股，双向 "+d.two+" 分钟").join("　/　");
        const button=document.createElement("button");
        button.title=label;button.setAttribute("aria-label",label);
        button.setAttribute("aria-pressed",String(Number(day)===i+1));
        button.innerHTML='<b>'+(i+1)+'</b>'+pair.map(d=>'<span class="'+(!d.qty?"empty":!d.two?"quiet":"normal")+'"></span>').join("");
        button.onclick=()=>choose({day:i+1});
        return button;
    }));
    $("diff").disabled=delta===0;
    $("diff").onclick=()=>choose({day:chosen});
}
async function render(){
    const id=++serial;
    document.body.dataset.ready="loading";
    $("error").textContent="";
    $("cards").textContent="读取本地分时…";
    $("dots").replaceChildren();visible=null;
    const {group,price,seed,code,day}=capture();
    try{
        const paths=meta.groups[group][price];
        for(const option of $("group").options){
            const k=option.value;
            if(k.startsWith("matched-")){
                option.textContent=meta.names[k.slice(8)]+(price==="200"?" · 同尺度对照":" · 原价复用");
            }else if(k==="edge"){
                option.textContent="基本面区间端点"+(price==="200"?" · 原尺度对照":" · 原价");
            }
        }
        archive(price,paths);
        const explanation=paths[0]==="value"?"在已换算个人估值的高价路径上，仅再改变右图所示一项判断。":
          price==="original"&&group.startsWith("matched-")?"原价沿用主线及相应的原价实验，与原价独立试验复用同一批数据。":
          group==="ask"?"R29 历史复核，保留当时的折价卖一判断。":"个人估值仍用原尺度，只改变基本面区间外的评分参照。";
        $("note").textContent="对照为"+title(paths[0])+"。"+explanation;
        $("stock").textContent=code+"　"+meta.dates[+day-1]+"　·　"+priceName(price);
        const bags=await Promise.all(paths.map(v=>load([price,v,seed].join("-"))));
        const result=await Promise.all(bags.map(async(b,j)=>{
            const [d,block]=b[code+"/"+day];
            return {name:paths[j],day:d,points:await decode(block)};
        }));
        if(id!==serial)return;
        visible=result;
        calendar(bags,code,day);
        draw();
        document.body.dataset.ready="yes";
    }catch(e){
        if(id!==serial)return;
        $("cards").replaceChildren();
        $("error").textContent="无法显示 "+[group,price,seed,code,day].join("/")+"。"+e.message+"。请保留完整离线目录并使用支持 DecompressionStream 的浏览器。";
        document.body.dataset.ready="error";
    }
}
function init(){
    $("group").replaceChildren(...Object.keys(meta.groups).map(k=>new Option(title(k),k)));
    for(const [k,keys] of [["seed",meta.seeds],["code",meta.codes]])$(k).replaceChildren(...keys.map(n=>new Option(n,n)));
    $("day").replaceChildren(...meta.dates.map((d,i)=>new Option((i+1)+" · "+d.slice(5),i+1)));
    for(const k of ["group","price","seed","code","day"])$(k).onchange=render;
    $("high").onclick=()=>choose({price:"200",seed:503,code:"600101",day:11});
    $("low").onclick=()=>choose({price:"original",seed:2001,code:"600101",day:24});
    $("relative").onchange=$("quotes").onchange=draw;
    $("cursor").oninput=point;
    const initial={group:"matched-edge",price:"200",seed:503,code:"600101",day:11,cursor:5};
    for(const [k,v] of new URLSearchParams(location.search)){
        if(!Object.hasOwn(initial,k)||(k==="cursor"?!/^\d+$/.test(v)||Number(v)>238:![...$(k).options].some(o=>o.value===v))){
            $("error").textContent="无法定位，参数 "+k+" 不在图廊范围内。请从补充分时入口重新选择。";
            document.body.dataset.ready="error";
            return;
        }
        initial[k]=v;
    }
    choose(initial);
}
init();
