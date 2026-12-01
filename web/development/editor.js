/* Project document tabs keep their own CodeMirror states and undo histories. */
function createDevelopmentEditor(){
  const docs=new Map();
  let selected=null,view=null,active=false,openEpoch=0,stopPreview=null;
  let previewScroll=null,previewFind=null,previewToc=null,splitTimer=null,lastReadingStats=null;
  let outlinePreference=null;
  const ui=createEditorLayout({
    create:directory=>createFile(directory),
    refresh:()=>refresh(),
    collapse:()=>tree.collapse(),
    recover:()=>drafts.recover(true),
    save:()=>save(selected),
    saveAll,
    canSave:()=>Boolean(selected?.dirty&&!selected.readonly&&!selected.saving),
    canSaveAll:()=>[...docs.values()].some(doc=>doc.dirty&&!doc.readonly&&!doc.saving),
    canFind:()=>Boolean(view||previewFind),
    find:()=>openFind(),
    setMarkdownMode:mode=>setMarkdownMode(mode),
    toggleOutline:()=>toggleOutline(),
    menu:()=>fileMenu(selected ? false : tree.directory(),selected?.path),
  });
  const {node,status,list,toolbar,mount,tabs,breadcrumb,footer,syncMarkdownToolbar}=ui;
  const controller={node,docs,get selected(){return selected;},openFile,save,saveAll,refresh,createFile,selection:()=>view?view.view.state.selection.main:null,flush:()=>drafts.flush()};
  const drafts=createDevelopmentDrafts({docs,status,activate});const queueDraft=drafts.queue,recover=drafts.recover;
  const tree=installEditorTree(ui,{active:()=>active&&devAvailable(),recheck,openFile,menu:(entry,source,x,y)=>{tree.select(entry.path,Boolean(entry.directory));editorMenu(fileMenu(Boolean(entry.directory)),source,x,y);}});

  function currentMode(doc){
    if(!doc||!isMarkdownFile(doc.path))return 'source';
    return ['reading','split','source'].includes(doc.viewMode)?doc.viewMode:'reading';
  }
  function isOutlineOpen(headingsCount=0){
    if(outlinePreference!==null)return outlinePreference;
    return (mount.clientWidth||0)>=1080&&headingsCount>=2;
  }
  function syncToolbar(headingsCount=0){
    const isMd=Boolean(selected&&isMarkdownFile(selected.path));
    syncMarkdownToolbar({visible:isMd,mode:currentMode(selected),outlineOpen:isMd&&isOutlineOpen(headingsCount)});
  }
  function openFind(){
    if(view){view.search();return true;}
    if(previewFind){previewFind.open();return true;}
    return false;
  }
  function openPreviewFind(){
    if(view||!previewFind)return false;
    previewFind.open();
    return true;
  }
  function setMarkdownMode(mode){
    if(!selected||!isMarkdownFile(selected.path))return;
    if(!['reading','split','source'].includes(mode))return;
    if(currentMode(selected)===mode)return;
    selected.viewMode=mode;
    renderDocument(selected,true);
  }
  function toggleMarkdownMode(){
    if(!selected||!isMarkdownFile(selected.path))return false;
    const next=currentMode(selected)==='source'?'reading':'source';
    setMarkdownMode(next);
    return true;
  }
  function toggleOutline(){
    if(!selected||!isMarkdownFile(selected.path)||currentMode(selected)==='source')return;
    const open=previewToc?!previewToc.element.classList.contains('hidden'):false;
    outlinePreference=!open;
    if(previewToc)previewToc.element.classList.toggle('hidden',!outlinePreference);
    syncToolbar();
  }
  function fileMenu(directory,menuPath=tree.path()){return [
    {key:'new_file',icon:'file-plus',run:()=>createFile(false)},
    {key:'new_folder',icon:'folder-plus',run:()=>createFile(true)},
    {key:'rename',icon:'edit',disabled:!tree.path(),run:rename},
    {key:'delete',icon:'trash',disabled:!tree.path(),run:remove},
    {key:'quote',icon:'chat',disabled:directory||!tree.path(),run:async()=>{if(tree.path()!==selected?.path)await openFile(tree.path(),{fixed:true});if(selected?.path===tree.path())await quote();}},
    ...(!directory && isMarkdownFile(menuPath) ? [{key:'markdown_preview',icon:'vision',run:async()=>{if(menuPath!==selected?.path)await openFile(menuPath,{fixed:true,mode:'reading'});else if(selected)setMarkdownMode('reading');}}] : []),
    {key:'terminal_here',icon:'terminal',run:terminalHere},
    {key:'copy_path',icon:'copy',disabled:!tree.path(),run:()=>navigator.clipboard.writeText(tree.path())},
  ];}
  function stash(){
    clearTimeout(splitTimer);splitTimer=null;
    if(selected&&previewScroll)selected.previewTop=previewScroll.scrollTop;
    stopPreview?.();stopPreview=null;
    previewToc?.destroy();previewToc=null;
    previewFind?.destroy();previewFind=null;
    previewScroll=null;
    lastReadingStats=null;
    if(selected&&view){selected.state=view.state();selected.top=view.view.scrollDOM.scrollTop;selected.left=view.view.scrollDOM.scrollLeft;}
    view?.destroy();view=null;
  }
  function mountMarkdownPreview(targetHost,doc,{withFind=true,withToc=true}={}){
    const shell=el('div','md-reader-shell');
    const scroller=el('div','md-reader-scroll');
    const preview=el('article','editor-markdown-preview rich-text');
    scroller.append(preview);
    shell.append(scroller);
    targetHost.append(shell);
    previewScroll=scroller;
    if(withFind)previewFind=createMarkdownFindController(preview,shell);
    let renderedHeadings=[];
    stopPreview=renderEditorMarkdown(preview,doc,{
      openFile:path=>openFile(path,{fixed:true}),
      reportError:error=>devReport(status,error),
      onRendered:({headings,stats})=>{
        renderedHeadings=headings||[];
        lastReadingStats=stats;
        if(withToc){
          previewToc=createMarkdownToc(renderedHeadings,scroller);
          previewToc.element.classList.toggle('hidden',!isOutlineOpen(renderedHeadings.length));
          shell.append(previewToc.element);
        }
        syncToolbar(renderedHeadings.length);
        if(!view)renderMarkdownReadingFooter(footer,doc,stats);
      },
    });
    if(Number.isFinite(doc.previewTop)&&doc.previewTop>0)scroller.scrollTop=doc.previewTop;
    return {shell,scroller,preview};
  }
  function renderTabs(){
    refreshViewContext();
    renderEditorTabs({tabs,docs,selected,activate,closeDoc,render:renderTabs});editorBreadcrumb(breadcrumb,selected,tree.reveal);
    if(!selected){footer.replaceChildren();syncToolbar();editorEmpty(mount);}
  }
  function updateStatus(){
    if(!selected)return;
    if(view){
      selected.indentTab=view.indent()==='\t';
      editorStatus(footer,selected,view,mode=>{selected.mode=mode;view.setLanguage(mode||globalThis.CLATDevelopmentWidgets.formatFor(selected.path,selected.text).id);});
    }else if(isMarkdownFile(selected.path)){
      renderMarkdownReadingFooter(footer,selected,lastReadingStats);
    }
    refreshViewContext();
  }
  function updatePosition(){if(!selected||!view||!footer.firstChild)return;const selection=view.view.state.selection.main,line=view.view.state.doc.lineAt(selection.head);CLATI18n.bind(footer.firstChild,'textContent',()=>devText('cursor_position',{line:line.number,column:selection.head-line.from+1}));}
  function mountSourceEditor(targetHost,doc,onTextChanged){
    view=globalThis.CLATDevelopmentWidgets.editor(targetHost,{
      text:doc.text,path:doc.path,readonly:doc.readonly,mode:doc.mode,state:doc.state,phrases:devEditorPhrases(),
      onChange:text=>{doc.text=text;doc.dirty=text!==doc.baseText;doc.pinned=true;renderTabs();queueDraft(doc);onTextChanged?.(text);},
      onSelection:updatePosition,
      onSave:()=>void save(doc),
    });
    updateStatus();
    view.view.scrollDOM.scrollTop=doc.top||0;
    view.view.scrollDOM.scrollLeft=doc.left||0;
  }
  function renderDocument(doc,force=false){
    tree.select(doc.path);
    const mode=currentMode(doc);
    if(!force&&selected===doc&&((mode==='source'&&view&&!previewScroll)||(mode==='reading'&&!view&&previewScroll)||(mode==='split'&&view&&previewScroll))){
      renderTabs();syncToolbar();return;
    }
    controller.clearConflict?.();stash();selected=doc;mount.replaceChildren();node.dataset.detail='true';
    status.classList.remove('error');if(doc.readonly&&doc.reason)devStatus(status,doc.reason);else status.textContent='';
    if(mode==='reading'){
      mountMarkdownPreview(mount,doc,{withFind:true,withToc:true});
    }else if(mode==='split'){
      const split=el('div','md-split-pane'),left=el('div','md-split-source'),right=el('div','md-split-preview');
      split.append(left,right);mount.append(split);
      mountMarkdownPreview(right,doc,{withFind:false,withToc:true});
      mountSourceEditor(left,doc,()=>{
        clearTimeout(splitTimer);
        splitTimer=setTimeout(()=>{
          if(selected!==doc||currentMode(doc)!=='split')return;
          const scrollTop=previewScroll?.scrollTop||0;
          stopPreview?.();stopPreview=null;
          previewToc?.destroy();previewToc=null;
          right.replaceChildren();
          doc.previewTop=scrollTop;
          mountMarkdownPreview(right,doc,{withFind:false,withToc:true});
        },180);
      });
    }else{
      mountSourceEditor(mount,doc);
      syncToolbar();
    }
    renderTabs();
    if(doc.conflict)showConflict(doc);
  }
  function activate(doc){renderDocument(doc,false);}
  function revealLine(line){
    if(!view||!Number.isSafeInteger(line)||line<1)return;
    const doc=view.view.state.doc;
    const row=doc.line(Math.min(line,doc.lines));
    view.view.dispatch({selection:{anchor:row.from},scrollIntoView:true});
    view.focus();
  }
  async function openFile(path,{fixed=false,line,mode}={}){
    if(!devAvailable()){devUnavailable(status);return;}
    const request=++openEpoch;
    if(docs.has(path)){
      const doc=docs.get(path);doc.pinned||=fixed;
      if(isMarkdownFile(doc.path)){
        if(mode)doc.viewMode=mode;
        else if(Number.isSafeInteger(line)&&line>=1)doc.viewMode='source';
      }
      renderDocument(doc,false);revealLine(line);return;
    }
    try{
      const result=await rpc('editor.open',{path});if(request!==openEpoch)return;
      for(const [key,doc]of docs){if(!doc.pinned&&!doc.dirty){if(doc===selected)stash();docs.delete(key);}}
      const doc={...result,text:result.text,baseText:result.text,dirty:false,pinned:fixed,readonly:!result.editable};
      doc.viewMode=mode||defaultMarkdownMode(doc,{line});
      docs.set(path,doc);renderDocument(doc,false);revealLine(line);
    }catch(error){devReport(status,error);}
  }
  async function refresh(){if(!devAvailable()){devUnavailable(status);return;}return tree.refresh();}
  async function recheck(currentOnly=false){
    for(const doc of currentOnly?(selected?[selected]:[]):docs.values()){
      if(doc.saving)continue;const version=doc.version;
      let disk;try{disk=await rpc('editor.open',{path:doc.path});}catch(error){if(docs.get(doc.path)!==doc||doc.version!==version||doc.saving)continue;doc.conflict=true;if(error.technical==='file_missing')doc.disk={version:'missing',text:''};if(doc===selected)showConflict(doc);continue;}
      if(docs.get(doc.path)!==doc||doc.version!==version||doc.saving)continue;
      if(disk.version===doc.version)continue;
      if(doc.dirty){doc.conflict=true;doc.disk=disk;if(doc===selected)showConflict(doc);}
      else{Object.assign(doc,disk,{baseText:disk.text,readonly:!disk.editable,conflict:false,state:null});if(doc===selected)renderDocument(doc,true);}
    }
  }
  async function save(doc,overwrite=false){
    if(!doc||doc.readonly||!doc.dirty)return true;
    if(doc.saving)return false;doc.saving=true;refreshViewContext();
    try{
      if(doc.conflict&&!overwrite){showConflict(doc);return false;}
      const version=overwrite?(doc.disk?.version==='missing'?'missing':(await rpc('editor.open',{path:doc.path})).version):doc.version;
      const text=doc.text;const result=await rpc('editor.save',{operationId:devId(),path:doc.path,version,text,bom:doc.bom,newline:doc.newline});
      doc.version=result.version;doc.baseText=text;doc.dirty=doc.text!==text;doc.conflict=false;if(doc===selected){controller.clearConflict?.();if(!view&&currentMode(doc)==='source')renderDocument(doc,true);}renderTabs();queueDraft(doc);devStatus(status,'saved');
      if(['failed','reported'].includes(result.rust_support?.status)){
        CLATI18n.bind(status,'textContent',()=>CLATI18n.present(result.rust_support.presentation));
      }
      CLATI18n.attribute(status,'title',()=>result.rust_support?.status==='failed'?result.rust_support.error||'':result.rust_support?.changed_keys?.join('\n')||'');
      return true;
    }catch(error){devReport(status,error);doc.conflict=true;if(doc===selected)showConflict(doc);return false;}finally{doc.saving=false;refreshViewContext();}
  }
  async function saveAll(){for(const doc of docs.values())if(!await save(doc))return false;return true;}
  async function closeDoc(doc){
    if(doc.dirty){const answer=await devChoice(devText('unsaved_file',{path:doc.path}),['save','discard','cancel']);if(answer==='cancel'||answer==='save'&&(!await save(doc)||doc.dirty))return;}
    if(doc===selected){controller.clearConflict?.();stash();selected=null;breadcrumb.replaceChildren();mount.replaceChildren();}docs.delete(doc.path);queueDraft({...doc,dirty:false});renderTabs();if(!selected&&docs.size)activate([...docs.values()].at(-1));
  }
  installDevelopmentFileActions(controller,{status,list,toolbar,activate,stash,renderTabs,queueDraft,selectedPath:()=>tree.path()||selected?.path,selectedDirectory:tree.directory,setPath:(path,directory=tree.directory())=>{tree.select(path,directory);},reveal:tree.reveal,refreshDocument:()=>{if(selected)renderDocument(selected,true);},clearSelection:()=>{controller.clearConflict?.();stash();selected=null;tree.select('');syncToolbar();mount.replaceChildren();}});
  async function createFile(directory){return controller.create(directory);}
  async function rename(){return controller.rename();}async function remove(){return controller.remove();}async function quote(){return controller.quote();}async function terminalHere(){return controller.terminalHere();}
  function showConflict(doc){controller.showConflict(doc,save);}
  editorEmpty(mount);
  installEditorLifecycle({node,status,tabs,docs,activate,selected:()=>selected,view:()=>view,refresh,recheck,recover,updateStatus,save,saveAll,toggleMarkdownMode,openPreviewFind,enter:()=>{active=true;},leave:()=>{active=false;openEpoch++;tree.suspend();},active:()=>active});
  return {element:node,open:()=>openWorkbenchTool(node),controller};
}
