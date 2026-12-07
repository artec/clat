/* A compact link to the core-owned, versioned document and its shared review. */
function decoratePlanToolCard(card, name, argsText) {
  if (name !== 'exit_plan_mode' || card.classList.contains('plan-artifact')) return false;
  let args; try { args=JSON.parse(argsText); } catch (_) { return false; }
  if(typeof args?.plan!=='string'||!args.plan.trim())return false;
  card.classList.add('plan-artifact');card.open=true;
  const body=card.querySelector('.tool-body');
  const parameters=el('details','plan-parameters');parameters.append(el('summary','',()=>shellText('tool_parameters')));
  const raw=body.querySelector('.tool-args');if(raw)parameters.append(raw);
  const open=el('button','ghost',()=>workflowText('view_plan'));open.type='button';open.onclick=()=>void workflowController.plan(args.plan);
  body.prepend(el('p','plan-excerpt',()=>args.plan.slice(0,240)),open,parameters);
  const label=card.querySelector('summary span');CLATI18n.bind(label,'textContent',()=>shellText('proposed_plan'));
  return true;
}

function createPlanReviewCard(payload) {
  const doc=payload.plan_review,card=el('section','question-card plan-review-card');card.dataset.rpcId=payload.rpc_id;
  const actions=el('div','actions'), note=el('p','resolution');note.setAttribute('role','status');
  card.append(el('div','eyebrow',()=>workflowText('plans')),el('h3','',()=>doc.title),el('p','plan-excerpt',()=>doc.text.slice(0,200)));
  const form=el('form');
  const feedback=el('textarea');
  feedback.rows=2;
  CLATI18n.attribute(feedback,'aria-label',()=>workflowText('plan_feedback'));
  CLATI18n.attribute(feedback,'placeholder',()=>workflowText('plan_feedback'));
  const send=el('button','ghost',()=>workflowText('send_plan_feedback'));send.type='submit';
  form.append(feedback,send);
  form.onsubmit=event=>{
    event.preventDefault();
    if(feedback.value.trim()) void submitQuestionAnswer(card,{kind:'custom',value:feedback.value});
  };
  const approve=el('button','primary',()=>workflowText('approve_exit_plan'));approve.type='button';
  approve.onclick=()=>void submitQuestionAnswer(card,{kind:'selected',value:'Approve'});
  actions.append(form,approve);
  card.append(actions,note);
  const open=el('button','ghost',()=>workflowText('view_plan'));open.type='button';open.onclick=()=>void workflowController.plan(doc.text);actions.append(open);
  return card;
}
