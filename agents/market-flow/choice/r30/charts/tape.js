"use strict";
const priceGap=r=>r.phase==="Continuous"&&r.bid!==null&&r.ask!==null&&r.ask-r.bid===1;
function dayOrders(key){
    const {code,price,seed,day}=selected();
    if(code!=="600101")return;
    return tapes[[price,key,seed,day].join("/")];
}
function tapeCounts(){
    return ["main",selected().group].map(k=>{
        const rows=dayOrders(k).filter(r=>r.phase==="Continuous");
        const one=rows.filter(priceGap);
        return [rows.length,one.length,one.filter(r=>r.marketable===1).length,
                rows.filter(r=>r.marketable===1).length,
                ["Buy","Sell"].map(side=>num(rows.reduce((n,r)=>n+(r.side===side?r.aggressive:0),0))).join(" / "),
                rows.filter(r=>r.rejection).length,rows.filter(r=>r.reason==="DayEnd").length];
    });
}
function showEvidence(){
    const group=selected().group, keys=["main",group];
    $("evidence").hidden=dayOrders("main")===undefined;
    if($("evidence").hidden)return;
    $("single").hidden=!(selected().price==="200"&&selected().seed==="503"&&selected().day==="11");
    $("filterGroup").replaceChildren(...keys.map(k=>new Option(groupName(k),k)));
    $("tapeStats").tBodies[0].innerHTML=tapeCounts().map((row,i)=>
        "<tr><td>"+groupName(keys[i])+"</td>"+row.map(v=>"<td>"+num(v)+"</td>").join("")+"</tr>").join("");
    resetOrders();
}
function resetOrders(){
    $("filterSide").value="both";
    $("filterOrder").value="continuous";
    $("filterSource").value="all";
    renderOrders();
}
function renderOrders(){
    const phase=$("filterOrder").value, source=$("filterSource").value, side=$("filterSide").value;
    const cancel=new Set(["Voluntary","Reprice","RetailReview"]);
    const keep={
        continuous:r=>r.phase==="Continuous",gap:priceGap,touch:r=>r.marketable===1,
        miss:r=>priceGap(r)&&r.marketable===0,filled:r=>r.reason==="Filled",
        cancel:r=>cancel.has(r.reason),end:r=>r.reason==="DayEnd",reject:r=>Boolean(r.rejection),all:()=>true
    }[phase];
    const selectedRows=dayOrders($("filterGroup").value).filter(r=>keep(r)&&(side==="both"||side===r.side)&&(source==="all"||source===r.source));
    const org={T:"做 T",P:"方向计划",R:"散户",H:"游资"};
    const reason={DayEnd:"日终失效",Filled:"全部成交",Voluntary:"主动撤回",Reprice:"改价撤单",RetailReview:"散户复核撤回",Expired:"到期",MarketRemainder:"市价余量",SelfCross:"自成交冲突",Aborted:"拒单"};
    const phaseLabel={CallAuction:"开盘集合",PreOpen:"盘前",ClosingAuction:"收盘集合"};
    const stamp=k=>16<=k&&k<=252?time(k-16):"第 "+k+" 拍";
    const text=v=>String(v).replaceAll("&","&amp;").replaceAll("<","&lt;").replaceAll(">","&gt;");
    $("count").textContent="匹配 "+num(selectedRows.length)+" 笔";
    $("emptyOrders").hidden=selectedRows.length>0;
    $("orders").tBodies[0].innerHTML=selectedRows.map(r=>{
        const when=r.phase==="Continuous"?'<button data-index="'+(r.tick-16)+'">'+stamp(r.tick)+"</button>":phaseLabel[r.phase]+" "+stamp(r.tick);
        const end=(reason[r.reason]||text(r.reason))+(r.rejection?" · "+text(r.rejection):r.review?" · "+text(r.review):"");
        const hit=r.marketable===null?"—":r.marketable?"是":"否";
        const label=r.side==="Buy"?'<span class="bid">买</span>':'<span class="ask">卖</span>';
        const rest=[when,r.account,org[r.source],label,yuan(r.price),yuan(r.bid),yuan(r.ask),hit,num(r.qty),[r.aggressive,r.passive,r.auction].map(num).join(" / "),end,stamp(r.closed_at),num(r.remaining),r.order];
        return '<tr class="'+(r.marketable?"hit":"")+'">'+rest.map(v=>"<td>"+v+"</td>").join("")+"</tr>";
    }).join("");
    $("orders").parentNode.scrollTop=0;
}
function initEvidence(){
    const stamp=k=>16<=k&&k<=252?time(k-16):"第 "+k+" 拍";
    const reasons={DayEnd:"日终失效",Voluntary:"主动撤回",Reprice:"改价撤单",Filled:"全部成交",Expired:"到期",Aborted:"被拒"};
    $("oneReview").tBodies[0].innerHTML=Object.entries(isolate).flatMap(([key,info])=>info.children.map(r=>{
        const reason=reasons[r.reason];
        if(!reason)throw new Error("未识别的单次复核终止原因");
        const text=[key==="main"?"main":"单次复核",stamp(r.tick),r.order,r.side==="Buy"?"买":"卖",yuan(r.price),yuan(r.bid)+" / "+yuan(r.ask),num(r.qty),[r.aggressive,r.passive,r.auction].map(num).join(" / "),stamp(r.closed_at),reason,num(r.remaining)];
        return "<tr>"+text.map(v=>"<td>"+v+"</td>").join("")+"</tr>";
    })).join("");
    const trials=replays["200"].trials;
    const single=trials.find(r=>r.seed==="503"&&r.day==="11");
    $("singleResult").textContent="600101 的全天成交量从 main 的 "+num(isolate.main.qty)+" 股变为单次复核的 "+num(isolate.review.qty)+" 股。同一方向计划后续成交 "+num(+single.same_plan_qty)+" 股，全日双向 "+single.two+" 分钟。";
    $("replayNote").textContent="原价 "+replays.original.count+" 个零成交日中没有符合条件的委托，未进行单次干预。200 元档 "+replays["200"].count+" 个零成交日中有 "+trials.length+" 个符合条件。下表仅列高价档的独立重放。";
    $("replays").tBodies[0].innerHTML=trials.map((r,i)=>{
        const date='<button data-index="'+i+'">'+r.date+' · '+r.seed+'</button>';
        const cells=[date,r.account+" / "+r.plan,stamp(+r.tick),yuan(+r.price)+" × "+num(+r.qty),
            stamp(+r.new_tick),yuan(+r.new_price)+" × "+num(+r.new_qty),stamp(+r.first_trade),
            num(+r.same_plan_qty),num(+r.same_plan_aggressive),num(+r.volume),r.two];
        return "<tr>"+cells.map(v=>"<td>"+v+"</td>").join("")+"</tr>";
    }).join("");
    $("replays").onclick=e=>{
        const button=e.target.closest("button");
        if(!button)return;
        const r=trials[button.dataset.index];
        $("cursor").value=Number(r.tick)-16;
        choose({price:"200",seed:r.seed,code:"600101",day:r.day});
        $("caseNote").hidden=false;
        $("caseNote").textContent="已对准单次复核的 "+stamp(+r.tick)+"。上方选项与下方两幅图仍对比整局路径，单次复核的独立结果见下方表格。";
        $("stock").scrollIntoView({block:"start"});
    };
    for(const id of ["filterGroup","filterSource","filterSide","filterOrder"])$(id).onchange=renderOrders;
    $("clearOrder").onclick=resetOrders;
    $("orders").onclick=e=>{
        const button=e.target.closest("button");
        if(button){
            $("cursor").value=button.dataset.index;
            track();
            $("cards").scrollIntoView({block:"center"});
        }
    };
}
