// Recording timeline for /review: a canvas with the recorded spans, the cat
// events and a cursor fixed in the middle. Dragging slides the time under
// the cursor (like camera apps); a tap jumps to the tapped time; pinch,
// the mouse wheel or the +/− buttons zoom (2 min to 24 h on screen).
//
//   const t=new BmoTimeline(canvas,{onSeek:ms=>…,onScrub:ms=>…});
//   t.setData({spans:[[startMs,endMs]…],events:[[startMs,endMs]…],now,oldest});
//   t.setCursor(ms);  // follow playback (ignored while the user drags)
(function(){
  const MIN_SPAN=2*60e3,MAX_SPAN=24*3600e3,TAP_SLOP=6;
  const STEPS=[60e3,120e3,300e3,600e3,900e3,1800e3,3600e3,7200e3,10800e3,21600e3];
  const css=name=>getComputedStyle(document.documentElement).getPropertyValue(name).trim();
  const hm=ms=>new Date(ms).toLocaleTimeString('es-ES',{hour:'2-digit',minute:'2-digit'});
  const hms=ms=>new Date(ms).toLocaleTimeString('es-ES',{hour:'2-digit',minute:'2-digit',second:'2-digit'});
  const day=ms=>new Date(ms).toLocaleDateString('es-ES',{weekday:'short',day:'numeric'});

  class BmoTimeline{
    constructor(canvas,handlers){
      this.canvas=canvas;this.ctx=canvas.getContext('2d');this.handlers=handlers||{};
      this.span=3*3600e3;this.now=Date.now();this.oldest=this.now-24*3600e3;
      this.center=this.now;this.spans=[];this.events=[];
      this.pointers=new Map();this.gesture=null;
      canvas.style.touchAction='none';
      canvas.addEventListener('pointerdown',e=>this.down(e));
      canvas.addEventListener('pointermove',e=>this.move(e));
      canvas.addEventListener('pointerup',e=>this.up(e));
      canvas.addEventListener('pointercancel',e=>this.up(e,true));
      canvas.addEventListener('wheel',e=>this.wheel(e),{passive:false});
      new ResizeObserver(()=>this.draw()).observe(canvas);
    }
    get interacting(){return this.gesture!==null}
    setData({spans,events,now,oldest}){
      this.spans=spans;this.events=events;this.now=now;this.oldest=Math.min(oldest,now-MIN_SPAN);
      this.center=this.clamp(this.center);this.draw();
    }
    setCursor(ms){if(this.interacting)return;this.center=this.clamp(ms);this.draw()}
    zoom(factor,anchor){
      const at=anchor??this.center,before=this.span;
      this.span=Math.max(MIN_SPAN,Math.min(MAX_SPAN,this.span*factor));
      // Keep the time under the anchor in place; the cursor stays centred.
      if(anchor!=null)this.center=this.clamp(at-(at-this.center)*this.span/before);
      this.draw();
    }
    clamp(ms){return Math.max(this.oldest,Math.min(this.now,ms))}
    width(){return this.canvas.clientWidth||1}
    timeAt(x){return this.center+(x-this.width()/2)/this.width()*this.span}
    xOf(ms){return this.width()/2+(ms-this.center)/this.span*this.width()}
    localX(e){return e.clientX-this.canvas.getBoundingClientRect().left}

    down(e){
      this.canvas.setPointerCapture(e.pointerId);
      this.pointers.set(e.pointerId,this.localX(e));
      if(this.pointers.size===1)this.gesture={kind:'pan',x0:this.localX(e),center0:this.center,moved:false};
      else if(this.pointers.size===2){
        const [a,b]=[...this.pointers.values()];
        this.gesture={kind:'pinch',d0:Math.max(20,Math.abs(a-b)),span0:this.span,mid:this.timeAt((a+b)/2),moved:true};
      }
    }
    move(e){
      if(!this.pointers.has(e.pointerId)||!this.gesture)return;
      this.pointers.set(e.pointerId,this.localX(e));
      const g=this.gesture;
      if(g.kind==='pan'){
        const dx=this.localX(e)-g.x0;
        if(Math.abs(dx)>TAP_SLOP)g.moved=true;
        if(!g.moved)return;
        this.center=this.clamp(g.center0-dx/this.width()*this.span);
        this.handlers.onScrub?.(this.center);
      }else if(this.pointers.size===2){
        const [a,b]=[...this.pointers.values()];
        this.span=Math.max(MIN_SPAN,Math.min(MAX_SPAN,g.span0*g.d0/Math.max(20,Math.abs(a-b))));
      }
      this.draw();
    }
    up(e,cancelled){
      if(!this.pointers.delete(e.pointerId))return;
      const g=this.gesture;
      if(this.pointers.size>0){
        // Pinch ended with one finger left: carry on as a pan from here.
        const x=[...this.pointers.values()][0];
        this.gesture={kind:'pan',x0:x,center0:this.center,moved:true};
        return;
      }
      this.gesture=null;
      if(!g||cancelled){this.draw();return}
      if(g.kind==='pan'&&!g.moved)this.center=this.clamp(this.timeAt(this.localX(e)));
      this.draw();
      this.handlers.onSeek?.(this.center);
    }
    wheel(e){
      e.preventDefault();
      if(Math.abs(e.deltaX)>Math.abs(e.deltaY)){
        this.center=this.clamp(this.center+e.deltaX/this.width()*this.span);
        this.draw();
        clearTimeout(this.wheelSeek);
        this.wheelSeek=setTimeout(()=>this.handlers.onSeek?.(this.center),300);
      }else{
        this.zoom(Math.exp(e.deltaY*.002),this.timeAt(this.localX(e)));
      }
    }

    draw(){
      const c=this.canvas,ctx=this.ctx,dpr=window.devicePixelRatio||1;
      const w=c.clientWidth,h=c.clientHeight;
      if(!w||!h)return;
      if(c.width!==Math.round(w*dpr)||c.height!==Math.round(h*dpr)){c.width=Math.round(w*dpr);c.height=Math.round(h*dpr)}
      ctx.setTransform(dpr,0,0,dpr,0,0);
      ctx.clearRect(0,0,w,h);
      const top=22,bottom=h-6,trackH=bottom-top;
      const t0=this.timeAt(0),t1=this.timeAt(w);
      // Track, then the parts outside the archive (future, too old) dimmed.
      ctx.fillStyle=css('--bmo-surface-2');ctx.fillRect(0,top,w,trackH);
      ctx.fillStyle='rgba(0,0,0,.28)';
      if(this.now<t1)ctx.fillRect(this.xOf(this.now),top,w-this.xOf(this.now),trackH);
      if(this.oldest>t0)ctx.fillRect(0,top,this.xOf(this.oldest),trackH);
      // Recorded spans.
      ctx.fillStyle=css('--bmo-teal-strong');
      for(const [s,e] of this.spans){
        if(e<t0||s>t1)continue;
        const x=this.xOf(s);ctx.fillRect(x,top+trackH*.35,Math.max(1,this.xOf(e)-x),trackH*.65);
      }
      // Cat events: a yellow band over the track with a tick above it.
      ctx.fillStyle=css('--bmo-yellow');
      for(const [s,e] of this.events){
        if(e<t0||s>t1)continue;
        const x=this.xOf(s),width=Math.max(4,this.xOf(e)-x);
        ctx.fillRect(x,top,width,trackH*.3);
        ctx.fillRect(x,top-4,2,4);
      }
      // Ticks: the smallest step that leaves room for a label.
      const step=STEPS.find(s=>s/this.span*w>=72)||STEPS[STEPS.length-1];
      ctx.font='12px '+css('--bmo-font');ctx.textBaseline='top';
      const offset=new Date().getTimezoneOffset()*60e3;
      for(let t=Math.ceil((t0-offset)/step)*step+offset;t<=t1;t+=step){
        const x=Math.round(this.xOf(t))+.5,midnight=new Date(t).getHours()===0&&new Date(t).getMinutes()===0;
        ctx.fillStyle=css('--bmo-line');ctx.fillRect(x,top,1,trackH*.35);
        ctx.fillStyle=css(midnight?'--bmo-text':'--bmo-muted');
        const label=midnight?day(t):hm(t);
        ctx.fillText(label,Math.min(w-ctx.measureText(label).width-2,Math.max(2,x-ctx.measureText(label).width/2)),2);
      }
      // Cursor with its time.
      const cx=Math.round(w/2)+.5;
      ctx.fillStyle=css('--bmo-red');ctx.fillRect(cx-1,top-6,2,trackH+8);
      const label=hms(this.center),lw=ctx.measureText(label).width+10;
      ctx.fillStyle=css('--bmo-red');ctx.beginPath();
      ctx.roundRect?ctx.roundRect(cx-lw/2,0,lw,18,6):ctx.rect(cx-lw/2,0,lw,18);ctx.fill();
      ctx.fillStyle='#fff';ctx.fillText(label,cx-lw/2+5,3);
    }
  }
  window.BmoTimeline=BmoTimeline;
})();
