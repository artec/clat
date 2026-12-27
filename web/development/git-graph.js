/* Graph geometry is presentation; every edge comes from a core parent ID. */
function createGitGraph(host,{call,open,current,report,showCommit,state={}}){
  const list=el('section'),more=devButton('more_history',()=>void load(true));
  host.append(list,more);let rows=state.rows||[],cursor=state.cursor||null,epoch=0,selected=state.selected||null;render();host.scrollTop=state.scroll||0;list.onscroll=()=>{state.scroll=host.scrollTop;};
  async function load(append=false){const scope=readGitGraphScope();if(scope!==state.scope){append=false;selected=null;state.selected=null;}const version=++epoch;more.disabled=true;try{const value=await call('git.history',append?{cursor}:{scope});if(version!==epoch||!current())return;rows=append?[...rows,...value.commits]:value.commits;cursor=value.nextCursor;more.hidden=!cursor;state.rows=rows;state.cursor=cursor;state.scope=scope;const top=host.scrollTop;render();if(selected){const button=[...list.querySelectorAll('button[data-commit]')].find(b=>b.dataset.commit===selected),row=rows.find(r=>r.id===selected);if(button&&row)void inspect(row,button);}host.scrollTop=top;}catch(error){if(version===epoch&&current())report(error);}finally{more.disabled=false;}}
  function render(){
    list.replaceChildren();let lanes=[];
    for(const row of rows){const before=[...lanes];let lane=lanes.indexOf(row.id);if(lane<0){lane=lanes.length;lanes.push(row.id);before.push(row.id);}lanes.splice(lane,1,...row.parents.filter(id=>!lanes.includes(id)));lanes=[...new Set(lanes)];
      const button=el('button','git-graph-row'),copy=el('span','git-graph-copy');button.type='button';button.dataset.commit=row.id;button.setAttribute('aria-current',String(selected===row.id));button.setAttribute('aria-expanded',String(selected===row.id));CLATI18n.attribute(button,'title',()=>row.subject+' · '+row.id+' · '+row.author+' · '+row.date);
      const drawing=gitGraphDrawing(before,lanes,row,lane);copy.append(el('strong','',row.subject));if(row.refs.length)copy.append(el('small','git-refs',row.refs.join(' · ')));button.append(drawing,copy);button.onclick=()=>{if(selected===row.id){epoch++;selected=null;state.selected=null;button.setAttribute('aria-current','false');button.setAttribute('aria-expanded','false');list.querySelector('.git-commit-files')?.remove();}else void inspect(row,button,true);};list.append(button);
    }
    if(!rows.length)list.append(el('p','settings-note',()=>devText('no_history')));
  }
  async function inspect(row,button,openDetail=false){
    selected=row.id;state.selected=row.id;for(const b of list.querySelectorAll('button[data-commit]')){b.setAttribute('aria-current',String(b===button));b.setAttribute('aria-expanded',String(b===button));}const version=++epoch;list.querySelector('.git-commit-files')?.remove();
    if(openDetail)void showCommit(row);
    const files=el('section','git-commit-files'),parents=el('select');CLATI18n.attribute(parents,'aria-label',()=>devText('compare_parent'));
    for(const id of row.parents){const option=el('option','',id.slice(0,8));option.value=id;parents.append(option);}if(state.parent&&row.parents.includes(state.parent))parents.value=state.parent;if(row.parents.length>1)files.append(parents);button.after(files);
    const refresh=async()=>{const parent=parents.value||undefined;state.parent=parent;try{const data=await call('git.commit.files',{commit:row.id,parent});if(!current()||version!==epoch||parent!==(parents.value||undefined))return;for(const n of [...files.children])if(n!==parents)n.remove();for(const file of data.files)files.append(gitFileRow(file,{open:()=>open({...file,commit:row.id,parent:data.parent},false),pin:()=>open({...file,commit:row.id,parent:data.parent},true)}));if(!data.files.length)files.append(el('p','settings-note',()=>devText('clean')));}catch(error){if(current()&&version===epoch)report(error);}};
    parents.onchange=()=>void refresh();await refresh();
  }
  return {load,invalidate(){epoch++;}};
}
function gitGraphDrawing(before,after,row,lane){
  const ns='http://www.w3.org/2000/svg',svg=document.createElementNS(ns,'svg'),width=Math.max(before.length,after.length,1)*12+8;
  svg.setAttribute('viewBox',`0 0 ${width} 30`);svg.style.width=width+'px';svg.setAttribute('aria-hidden','true');
  const x=i=>i*12+8,line=(a,b,c,d,color)=>{const p=document.createElementNS(ns,'path');p.setAttribute('d',`M${a} ${b}L${c} ${d}`);p.style.stroke=`var(--git-lane-${color%4})`;svg.append(p);};
  before.forEach((id,i)=>{if(id!==row.id&&after.includes(id))line(x(i),0,x(after.indexOf(id)),30,i);});
  if(before.includes(row.id))line(x(lane),0,x(lane),15,lane);
  for(const parent of row.parents)if(after.includes(parent))line(x(lane),15,x(after.indexOf(parent)),30,lane);
  const dot=document.createElementNS(ns,'circle');dot.setAttribute('cx',x(lane));dot.setAttribute('cy','15');dot.setAttribute('r','3');dot.style.stroke=`var(--git-lane-${lane%4})`;dot.style.fill='var(--surface)';svg.append(dot);return svg;
}

function gitCommitParts(text){
  const parts=[];let diff=false;
  for(const line of String(text??'').split('\n')){
    const file=line.startsWith('diff --git ')||line.startsWith('diff --cc ');
    if(file)diff=true;
    parts.push({kind:gitCommitLineKind(line,diff,file),text:line});
  }
  return parts;
}
function gitCommitLineKind(line,diff,file){
  if(file)return 'file';
  if(!diff){
    if(line.startsWith('commit '))return 'commit';
    if(/^(?:Author|AuthorDate|Commit|CommitDate|Merge|Date):/.test(line))return 'meta';
    return 'message';
  }
  if(line.startsWith('@@'))return 'hunk';
  if(line.startsWith('+++'))return 'new';
  if(line.startsWith('---'))return 'old';
  if(line.startsWith('+'))return 'add';
  if(line.startsWith('-'))return 'del';
  if(line.startsWith('\\'))return 'note';
  if(/^(?:index |old mode |new mode |deleted file mode |new file mode |similarity index |rename |copy |Binary files |GIT binary )/.test(line))return 'meta';
  return 'context';
}
function gitCommitView(text){
  const root=el('div','git-commit-text');
  for(const part of gitCommitParts(text)){
    const row=el('div','git-commit-line git-commit-'+part.kind);
    if(part.kind==='commit')row.append(el('span','git-commit-key','commit '),el('span','git-commit-hash',part.text.slice(7)));
    else if(part.kind==='meta'){const cut=part.text.indexOf(':');row.append(el('span','git-commit-key',part.text.slice(0,cut+1)),el('span','',part.text.slice(cut+1)));}
    else row.append(document.createTextNode(part.text));
    root.append(row);
  }
  return root;
}
function readGitGraphScope(){
  try{return localStorage.getItem('clat.git.graph.scope')==='current'?'current':'all';}catch(_){return 'all';}
}
