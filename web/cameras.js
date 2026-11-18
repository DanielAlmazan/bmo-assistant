// Camera selection shared by /live and /review.
// `?camera=<id>` picks the camera (absent = the main one); when the server
// lists more than one camera, a switcher is drawn into `#cams`.
(function(){
  const id=new URLSearchParams(location.search).get('camera')||'main';
  const esc=v=>String(v).replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
  window.bmoCamera={
    id,
    // Query suffix for the camera-aware API endpoints.
    query:(sep)=>id==='main'?'':(sep||'?')+'camera='+encodeURIComponent(id),
    livePlaylist:()=>id==='main'?'/api/live/index.m3u8':'/api/cameras/'+encodeURIComponent(id)+'/live/index.m3u8',
    drawSwitcher(){
      const box=document.querySelector('#cams');
      if(!box)return;
      fetch('/api/cameras').then(r=>r.ok?r.json():[]).then(list=>{
        if(list.length<2)return;
        box.innerHTML=list.map(c=>'<a class="button small" href="'+location.pathname+(c.id==='main'?'':'?camera='+encodeURIComponent(c.id))+'"'+(c.id===id?' aria-current="page"':'')+'>📷 '+esc(c.name)+'</a>').join('');
        box.hidden=false;
        const current=list.find(c=>c.id===id);
        if(current)document.title=document.title+' · '+current.name;
      }).catch(()=>{});
    }
  };
})();
