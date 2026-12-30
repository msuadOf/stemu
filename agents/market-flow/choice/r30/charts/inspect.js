"use strict";
const $ = id => document.getElementById(id);
const {variants,books,seeds,codes,dates,tapes,peaks,isolate,replays}=JSON.parse($("payload").textContent);
$("payload").remove();
const num=n=>n.toLocaleString("en-US");
const yuan=n=>n===null?"—":(n/100).toFixed(2);
const groupName=key=>key==="main"?"main":variants[key].title;
const priceName=p=>p==="200"?"200 元档":"原价";
const sig=n=>(n>0?"+":"")+num(n);
const selected=()=>Object.fromEntries(["group","price","seed","code","day"].map(k=>[k,$(k).value]));
function summary() {
    const {price,group,seed,code,day}=selected();
    return ["main",group].map(k=>books[price][k].sample[seed].stocks[code][day-1]);
}
function time(i) {
    const m=i<120?570+i:780+i-120;
    return String(Math.floor(m/60)).padStart(2,"0")+":"+String(m%60).padStart(2,"0");
}
const bundles = new Map(),pending = new Map();
window.quotePack=(slot,raw)=>{
    if(!pending.has(slot)) throw new Error("意外的报价包 "+slot);
    pending.get(slot)(raw);
};
function loadPack(group,key,price,seed){
    const slot=[key,price,seed].join("-");
    if(bundles.has(slot)) return bundles.get(slot);
    const path=group+"/quotes/"+slot+".js";
    const task=new Promise((resolve,reject)=>{
        const script=document.createElement("script");
        pending.set(slot,raw=>{
            pending.delete(slot);
            if(Object.keys(raw).length!==125) reject(new Error("股票日数不符 "+path));
            else resolve(raw);
        });
        const clear=()=>{
            script.remove();
            if(pending.delete(slot)) reject(new Error("无法读取报价包 "+path+"，请检查离线目录是否完整"));
        };
        script.onload=script.onerror=clear;
        script.src=path;
        document.head.append(script);
    });
    bundles.set(slot,task);
    // 保留最近的分组，防止跨种子查阅时长期持有全部压缩数据。
    for(const k of bundles.keys()){
        if(bundles.size<=6) break;
        if(!pending.has(k)) bundles.delete(k);
    }
    return task;
}
async function decode(raw){
    const bytes=Uint8Array.from(atob(raw),s=>s.charCodeAt(0));
    const stream=new Blob([bytes]).stream().pipeThrough(new DecompressionStream("gzip"));
    const ticks=await new Response(stream).json();
    if(ticks.length!==237) throw new Error("缺少连续竞价分钟");
    return ticks;
}
function totals() {
    const {group,price}=selected();
    $("totals").tBodies[0].innerHTML=["original","200"].flatMap(p=>
        ["main",...Object.keys(variants)].map(k=>{
            const r=books[p][k].summary;
            const zero=seeds.reduce((n,s)=>n+books[p][k].sample[s].stocks["600101"].filter(x=>x.no_trade).length,0);
            const data=[groupName(k),priceName(p),num(r.two),r.cv===null?"—":r.cv.toFixed(4),...[r.missing_bid,r.both_missing,r.frozen60,r.touch,r.no_trade,zero].map(num)];
            const cls=k==="main"?"root":k===group&&price===p?"selected":"";
            return '<tr class="'+cls+'">'+data.map(v=>"<td>"+v+"</td>").join("")+"</tr>";
        })
    ).join("");
}
function cases() {
    const {group,price,seed,code,day}=selected();
    const options=[];
    for(const s of seeds) for(let d=1;d<=25;d++){
        const [a,b]=["main",group].map(k=>books[price][k].sample[s].stocks["600101"][d-1]);
        if(!a.no_trade&&!b.no_trade)continue;
        const state=a.no_trade?(b.no_trade?"均无成交":"实验有成交"):"实验新增零成交";
        options.push(new Option("种子 "+s+"　"+dates[d-1]+"　"+state,s+"/"+d));
    }
    $("cases").replaceChildren(new Option(priceName(price)+" · 任一版零成交日 "+options.length,""),...options);
    if(code==="600101"&&options.some(r=>r.value===seed+"/"+day)) $("cases").value=seed+"/"+day;
    $("cases").disabled=!options.length;
}
function matrix() {
    const {group,price,seed,code,day}=selected(), field=$("metric").value;
    const compare=["main",group].map(k=>books[price][k].sample);
    $("seedTitle").textContent=priceName(price)+"　·　种子 "+seed+"　·　五股 25 日";
    const title=["代码与版本","合计","冻结","零量",...dates.map((_,i)=>i+1)];
    $("grid").tHead.innerHTML="<tr>"+title.map(t=>"<th>"+t+"</th>").join("")+"</tr>";
    const hue={two:185,one:256,missing_bid:338,both_missing:286}[field];
    $("grid").tBodies[0].innerHTML=codes.flatMap(c=>compare.map((sample,i)=>{
        const records=sample[seed].stocks[c],name=i?groupName(group):"main";
        const sum=f=>num(records.reduce((n,r)=>n+r[f],0));
        return "<tr><td>"+c+" · "+name+"</td><td>"+sum(field)+"</td><td>"+sum("frozen60")+"</td><td>"+sum("no_trade")+"</td>"+records.map((r,j)=>{
            const cls=[r.no_trade?"zero":"",r.frozen60?"frozen":"",r.touch?"touch":"",c===code&&j+1===Number(day)?"picked":""];
            const label=[c,name,dates[j],"双向 "+r.two,"缺买一 "+r.missing_bid,"双边空簿 "+r.both_missing,"一分 "+r.one,"全天 "+num(r.qty)+" 股"].join("　");
            const color=r[field]?"hsl("+hue+" 45% "+(16+Math.sqrt(r[field]/237)*25)+"%)":"transparent";
            return '<td class="cell '+cls.join(" ")+'" style="background:'+color+'"><button class="'+(r[field]?"":"blank")+'" data-code="'+c+'" data-day="'+(j+1)+'" title="'+label+'" aria-label="'+label+'">'+(r[field]||"·")+"</button></td>";
        }).join("")+"</tr>";
    })).join("");
    for(const [id,field,sign,caption] of [["fewer","missing_bid",-1,"缺买一最小变化"],["more","missing_bid",1,"缺买一最大变化"],["active","two",1,"双向最大变化"]]){
        const ranks=seeds.map(s=>[s,compare[1][s].summary[field]-compare[0][s].summary[field]]);
        ranks.sort((a,b)=>sign*(b[1]-a[1])||a[0]-b[0]);
        const [s,delta]=ranks[0];
        $(id).disabled=ranks.at(-1)[1]===delta;
        $(id).textContent=caption+" "+sig(delta)+" 分钟";
        $(id).onclick=()=>{
            const days=codes.flatMap(c=>dates.map((_,j)=>[c,j+1,compare[1][s].stocks[c][j][field]-compare[0][s].stocks[c][j][field]]));
            days.sort((a,b)=>sign*(b[2]-a[2]));
            choose({seed:s,code:days[0][0],day:days[0][1]});
        };
    }
}
const peakFields=["jump_max_bp","levels_max","spread_max_bp"];
function peakList(){
    const {group,price}=selected();
    return ["main",group].flatMap(key=>peakFields.map(field=>peaks[group].find(
        r=>r.price===price&&r.version===key&&r.field===field
    )));
}
function showPeaks(){
    const {group,price}=selected();
    const examples=peakList();
    $("peakTitle").textContent=priceName(price)+"　·　逐笔极值";
    $("peaks").tBodies[0].innerHTML=["main",group].map((k,i)=>{
        const cells=examples.slice(3*i,3*i+3).map((r,j)=>{
            const amount=r.field==="levels_max"?r.peak+" 档":r.peak.toFixed(2)+" bp";
            return '<td><button data-id="'+(i*3+j)+'"><b>'+amount+"</b>　"+r.code+" · "+r.date.slice(5)+" · 种子 "+r.seed+"</button></td>";
        });
        return "<tr><td>"+groupName(k)+"</td>"+cells.join("")+"</tr>";
    }).join("");
}
function selectPeak(r){
    const type={jump_max_bp:"相邻实成跳价",levels_max:"单笔跨档数",spread_max_bp:"单笔跨价跨度"}[r.field];
    const leg=prefix=>time(r[prefix+"_tick"]-16)+"　"+r[prefix+"_owner"]+" 号主动"+(r[prefix+"_side"]==="B"?"买":"卖")+"，"+yuan(r[prefix+"_price"])+" 元 × "+num(r[prefix+"_qty"])+" 股，委托 "+r[prefix+"_order"];
    $("cursor").value=r.last_tick-16;
    choose({seed:r.seed,code:r.code,day:r.day});
    $("caseNote").textContent=groupName(r.version)+" 的"+type+"　"+leg("first")+"　→　"+leg("last")+
        (r.active_qty?"。该主动单实成 "+num(r.active_qty)+" 股。":"。")+" 图上按分钟仅标最后一笔成交。";
    $("caseNote").hidden=false;
    $("stock").scrollIntoView({block:"start"});
}
const X=i=>76+i*2.4;
function graph(ticks){
    const prices=ticks.flatMap(([bid,ask,,last])=>[bid,ask,last]).filter(v=>v!==null);
    const lo=prices.length?Math.min(...prices)-1:0;
    const hi=prices.length?Math.max(...prices)+1:1;
    const y=p=>Math.round((12+116*(hi-p)/(hi-lo))*100)/100;
    const max=Math.max(...ticks.map(r=>r[2]));
    let svg='<svg class="chart" viewBox="0 0 660 236" aria-label="连续竞价报价和成交，时间与右侧图同步">';
    if(!prices.length) svg+='<text x="340" y="68" text-anchor="middle">无报价和成交</text>';
    if(prices.length) for(const v of [lo,Math.round((hi+lo)/2),hi]){
        svg+='<path d="M75 '+y(v)+' H644" stroke="#2b4153"/><text x="68" text-anchor="end" y="'+(y(v)+4)+'">'+yuan(v)+"</text>";
    }
    svg+='<text x="68" text-anchor="end" y="151">价差</text><text x="68" text-anchor="end" y="177">'+num(max)+'</text><text x="68" text-anchor="end" y="203">股</text>';
    let dots="";
    ticks.forEach(([b,a,q,last],i)=>{
        const color=!a||!b?"#d893ba":a-b===1?"#b099ff":"#2b4055";
        svg+='<rect x="'+(X(i)-1.2)+'" width="2.5" y="140" height="10" fill="'+color+'"/>';
        if(q){
            const h=Math.max(1,39*q/max);
            svg+='<rect x="'+(X(i)-1)+'" y="'+(205-h)+'" width="2.1" height="'+h+'" fill="#4bbf9e"/>';
            dots+='<circle cx="'+X(i)+'" cy="'+y(last)+'" r="1.8" fill="#f3f8ff"/>';
        }
    });
    for(const [k,color] of [[0,"#70cfff"],[1,"#f8ba71"]]){
        let path="",prior=false;
        ticks.forEach((r,i)=>{
            if(i===120)prior=false;
            if(r[k]===null){prior=false;return}
            const x=X(i)-1.2,yy=y(r[k]);
            path+=prior?"V"+yy:"M"+x+" "+yy;
            path+="h2.4";
            prior=true;
        });
        svg+='<path d="'+path+'" stroke="'+color+'" fill="none" stroke-width="1.7"/>';
    }
    svg+=dots+'<path d="M75 205H644 M362.8 6V205" stroke="#557088" stroke-dasharray="3 3"/>';
    for(const [i,label,anchor] of [[0,"09:30","start"],[60,"10:30","middle"],[120,"11:30 / 13:00","middle"],[180,"14:00","middle"],[236,"14:56","end"]])
        svg+='<text x="'+X(i)+'" y="226" text-anchor="'+anchor+'">'+label+"</text>";
    return svg+'<rect class="mark" x="76" y="4" width="2.4" height="206" fill="#ffffff40" stroke="#d5e2ef" stroke-width=".85"/></svg>';
}
let visible;
function track() {
    const i=Number($("cursor").value);
    $("clock").textContent=time(i);
    $("minuteLink").href="index.html?"+new URLSearchParams({...selected(),tick:i+16});
    if(!visible)return;
    document.querySelectorAll(".mark").forEach(el=>el.setAttribute("x",X(i)-1.2));
    document.querySelectorAll(".read").forEach((node,j)=>{
        const [bid,ask,q,last,buy,sell,b,s,bq,sq]=visible[j][i];
        const spread=bid&&ask?(ask-bid)+" 分　"+(20000*(ask-bid)/(ask+bid)).toFixed(3)+" bp":"无双边报价";
        const execution=q?"成交 "+num(q)+" 股，末价 "+yuan(last):"无成交";
        node.innerHTML='<div><span class="bid">买一 '+yuan(bid)+'</span><span class="ask">卖一 '+yuan(ask)+'</span><span>'+spread+'</span><span>'+execution+'</span></div><div><span>申买 '+b+" 笔 / "+num(bq)+" 股</span><span>申卖 "+s+" 笔 / "+num(sq)+" 股</span><span>主买 / 主卖 "+num(buy)+" / "+num(sell)+" 股</span></div>";
    });
}
function draw() {
    const {group}=selected();
    $("cards").innerHTML=summary().map((r,j)=>{
        const label=j?groupName(group):"main";
        return '<article><header class="row"><h3>'+label+'</h3><small>前收 '+yuan(r.prev)+'　收盘 '+yuan(r.close)+' 元</small></header><div class="stats">'+
          '<div><small>全天成交 · 股</small><b>'+num(r.qty)+'</b></div><div><small>双边齐备 · 分钟</small><b>'+r.both+'</b></div><div><small>价差一分 · 分钟</small><b>'+r.one+'</b></div></div>'+
          '<div class="flex below"><span>申买 / 申卖 '+num(r.b)+' / '+num(r.s)+' 笔</span><span>其中做 T '+num(r.tb)+' / '+num(r.ts)+' 笔</span><span>双向 '+r.two+' 分钟</span></div>'+
          graph(visible[j])+'<div class="read"></div></article>';
    }).join("");
    for(const el of document.querySelectorAll(".chart")) el.onpointermove=e=>{
        const rect=el.getBoundingClientRect();
        $("cursor").value=Math.round(((e.clientX-rect.left)*660/rect.width-76)/2.4);
        track();
    };
    track();
}
let sequence=0;
async function render() {
    const id=++sequence;
    const {group,price,seed,code,day}=selected();
    document.body.dataset.ready="loading";
    $("error").textContent="";
    visible=null;
    $("cards").textContent="读取离线报价与成交…";
    try {
        $("original").setAttribute("aria-pressed",String(price==="original"));
        $("high").setAttribute("aria-pressed",String(price==="200"));
        $("note").textContent=variants[group].note;
        $("stock").innerHTML=code+"　"+dates[day-1]+"<small>"+priceName(price)+"　/　种子 "+seed+"　/　第 "+day+" 日</small>";
        $("detail").href=group+"/index.html?"+new URLSearchParams({price,seed,code,day});
        $("caseNote").hidden=true;
        totals();cases();matrix();showEvidence();showPeaks();
        const charts=await Promise.all(["main",group].map(async side=>{
            const pack=await loadPack(group,side,price,seed);
            return decode(pack[code+"/"+day]);
        }));
        if(id!==sequence)return;
        visible=charts;
        draw();
        document.body.dataset.ready="yes";
    }catch(error){
        if(id!==sequence)return;
        $("cards").replaceChildren();
        $("error").textContent="无法显示 "+[group,price,seed,code,day].join("/")+"。"+error.message+"。请保留完整图廊目录，并用支持 DecompressionStream 的浏览器重试。";
        document.body.dataset.ready="error";
    }
}
function choose(values) {
    for(const [k,v] of Object.entries(values))$(k).value=v;
    render();
}
function init() {
    $("group").replaceChildren(...Object.entries(variants).map(([k,v])=>new Option(v.title,k)));
    for(const [key,list] of [["seed",seeds],["code",codes]]) $(key).replaceChildren(...list.map(v=>new Option(v,v)));
    $("day").replaceChildren(...dates.map((d,i)=>new Option((i+1)+" · "+d.slice(5),i+1)));
    for(const key of ["group","seed","code","day"])$(key).onchange=render;
    $("cursor").oninput=track;
    initEvidence();
    $("original").onclick=()=>choose({price:"original"});
    $("high").onclick=()=>choose({price:"200"});
    const high={price:"200",seed:503,code:"600101",day:11};
    $("highCase").onclick=()=>choose(high);
    $("lowCase").onclick=()=>choose({price:"original",seed:2001,code:"600101",day:24});
    $("metric").onchange=matrix;
    $("peaks").onclick=e=>{
        const button=e.target.closest("button");
        if(button)selectPeak(peakList()[Number(button.dataset.id)]);
    };
    $("cases").onchange=()=>{
        if(!$("cases").value)return;
        const [seed,day]=$("cases").value.split("/");
        choose({seed,code:"600101",day});
    };
    $("grid").onclick=e=>{
        const el=e.target.closest("button");
        if(el){
            choose(el.dataset);
            $("stock").scrollIntoView({block:"start"});
        }
    };
    const params=new URLSearchParams(location.search);
    const view={...high};
    const allowed={group:Object.keys(variants),price:["original","200"],seed:seeds.map(String),code:codes,day:dates.map((_,i)=>String(i+1))};
    for(const [k,value] of params){
        if(k==="tick" && /^\d+$/.test(value) && +value>=16 && +value<=252) $("cursor").value=Number(value)-16;
        else if(Object.hasOwn(allowed,k)&&allowed[k].includes(value))view[k]=value;
        else {
            $("error").textContent="无效的离线图廊定位参数 "+k+"。请从 index.html 重新选择实验。";
            document.body.dataset.ready="error";
            return;
        }
    }
    choose(view);
}
init();
