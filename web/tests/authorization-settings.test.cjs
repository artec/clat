const {test}=require('node:test'),assert=require('node:assert/strict'),fs=require('node:fs'),vm=require('node:vm');

function node(tag){
  return {
    tag,className:'',hidden:false,children:[],dataset:{},attributes:{},
    append(...kids){this.children.push(...kids);},
    replaceChildren(...kids){this.children=kids;},
    setAttribute(name,value){this.attributes[name]=value;},
    querySelector(selector){
      const walk=list=>{
        for(const child of list){
          if(child.tag===selector||child.className?.split(' ').includes(selector))return child;
          const found=walk(child.children||[]);
          if(found)return found;
        }
        return null;
      };
      return walk(this.children);
    },
    addEventListener(){},focus(){},reset(){},remove(){},
  };
}
function el(tag,cls){const element=node(tag);if(cls)element.className=cls;return element;}
function walk(root,visit){visit(root);for(const child of root.children||[])walk(child,visit);}

test('authorization settings paint each saved key form without a shared credential',()=>{
  const panel=node('section');
  const page=node('dialog');
  page.querySelector=selector=>selector==='[data-settings-panel=authorizations]'?panel:null;
  const scope={
    console,CLATI18n:{msg:key=>key,bind(){},attribute(){},locale:'en'},
    el,svgIcon:()=>node('svg'),
    dom:{'settings-dialog':page},
    context:{isActive:()=>false},
    pageIsOpen:()=>false,
    matchMedia:()=>({matches:false}),
    MutationObserver:class{observe(){}},
    openSettings(){},rpc(){return Promise.resolve({});},openMarkdownUrl(){},
    CLATDialog:{confirm:async()=>false},
    window:{addEventListener(){}},
  };
  vm.createContext(scope);
  vm.runInContext(fs.readFileSync('web/authorization-settings.js','utf8'),scope,{filename:'authorization-settings.js'});
  const settings=scope.installAuthorizationSettings();
  assert.equal(typeof settings.open,'function');
  const forms=[];
  walk(panel,element=>{if(element.className==='authorization-credentials')forms.push(element);});
  assert.equal(forms.length,2);
  for(const form of forms){
    const actions=form.children.find(child=>child.className==='settings-row-actions');
    assert.ok(actions);
    for(const button of actions.children)assert.equal(button.disabled,false);
  }
});
