// 仅固定候选的一次隔离路径；不录 trace、截图、请求正文或密码。
import { chromium, expect } from '@playwright/test'
import assert from 'node:assert/strict'
import { execFileSync, spawn } from 'node:child_process'
import { performance } from 'node:perf_hooks'
const origin='http://127.0.0.1:8080'
const secret=process.env.M2_FIXTURE_PASSWORD
const workerPid=Number(process.env.M2_WORKER_PID)
assert.ok(secret && workerPid>0)
let stage='启动'
let browser,context,page
const evidence=[]
function proved(label){evidence.push(label);console.log(`通过：${label}`)}
function approvalProof(){return JSON.parse(execFileSync('target/debug/m2-seed',['approval-proof'],{encoding:'utf8',stdio:['ignore','pipe','ignore'],timeout:5000}))}
async function deniedWrite(path,data,status){const response=await context.request.post(`${origin}/api/v1/${path}`,{data,headers:{Origin:origin}});assert.equal(response.status(),status)}
function seed(mode){execFileSync('target/debug/m2-seed',[mode],{stdio:'ignore',timeout:5000})}
// seed-budget:begin 仅财务合成种子使用；expire / revoke / approval-proof 仍是上面的 5 秒同步合同。
// 预算以进程内单调时钟 performance.now()（自 Node 进程启动）计；外层 timeout 55s 才是硬限，这里不放宽。
const TOTAL_BUDGET_MS=55000,SEED_RUN_MS=35000,SEED_MIN_RUN_MS=22000,SEED_TERM_GRACE_MS=2000,SEED_KILL_WAIT_MS=1000,SEED_TAIL_RESERVE_MS=10000
// 外部运行预算减去 2s 给种子内部的注销与关闭池，得到传给种子的内部预算（规范十进制 20000..=33000）。
const SEED_INTERNAL_MARGIN_MS=2000,SEED_INTERNAL_MIN_MS=20000,SEED_INTERNAL_MAX_MS=33000,SEED_SIGNAL_WAIT_MS=1500
const SEED_BUDGET_ENV='M2_FINANCE_LOSS_SEED_BUDGET_MS'
let seedChild=null
// 外层 timeout 的 SIGTERM 到达时只回收自己的种子：先 SIGKILL，再有界等待 close 确认；确认或超时后才退出，不在发信号后同步退出。
process.once('SIGTERM',()=>{
  const child=seedChild
  const finish=()=>process.exit(143)
  if(!child||child.exitCode!==null||child.signalCode!==null)return finish()
  const waitTimer=setTimeout(finish,SEED_SIGNAL_WAIT_MS)
  child.once('close',()=>{clearTimeout(waitTimer);finish()})
  try{child.kill('SIGKILL')}catch{}
})
// 剩余时间扣除后续浏览器阶段与原清理的余量、TERM/KILL 回收宽限后，给种子的外部运行预算（取整）；不足 22 秒返回 0（固定失败且不启动）。
function seedRunBudget(elapsedMs){
  const usable=TOTAL_BUDGET_MS-elapsedMs-SEED_TAIL_RESERVE_MS-SEED_TERM_GRACE_MS-SEED_KILL_WAIT_MS
  const run=Math.floor(Math.min(SEED_RUN_MS,usable))
  return run>=SEED_MIN_RUN_MS?run:0
}
// 内部预算 = 外部运行预算 - 2000；超出 20000..=33000 或非整数返回 null，不启动。
function seedInternalBudget(runMs){
  if(!Number.isInteger(runMs))return null
  const internal=runMs-SEED_INTERNAL_MARGIN_MS
  return internal>=SEED_INTERNAL_MIN_MS&&internal<=SEED_INTERNAL_MAX_MS?String(internal):null
}
// 单次真实子进程；不重试。返回固定类别 ok / exit / timeout / spawn / unreaped / budget，不携带任何输出。
// 预算环境变量只放进该子进程的 env 副本，不改父进程 process.env，也不输出环境内容。
function runSeedOnce(mode,runMs,spawnImpl=spawn,baseEnv=process.env){
  return new Promise(resolve=>{
    const internal=seedInternalBudget(runMs)
    if(internal===null)return resolve('budget')
    let settled=false,timedOut=false,runTimer,killTimer,reapTimer
    // unreaped 时子进程仍未确认关闭：保留引用，供 finally 与外部 SIGTERM 继续回收。
    const done=kind=>{if(settled)return;settled=true;for(const t of [runTimer,killTimer,reapTimer])clearTimeout(t);if(kind!=='unreaped')seedChild=null;resolve(kind)}
    let child
    try{child=spawnImpl('target/debug/m2-seed',[mode],{stdio:'ignore',env:{...baseEnv,[SEED_BUDGET_ENV]:internal}})}catch{return done('spawn')}
    seedChild=child
    child.once('error',()=>{if(!timedOut)done('spawn')})
    child.once('close',(code,signal)=>{if(seedChild===child)seedChild=null;done(timedOut?'timeout':code===0&&signal===null?'ok':'exit')})
    runTimer=setTimeout(()=>{
      timedOut=true
      try{child.kill('SIGTERM')}catch{}
      killTimer=setTimeout(()=>{
        try{child.kill('SIGKILL')}catch{}
        reapTimer=setTimeout(()=>done('unreaped'),SEED_KILL_WAIT_MS)
      },SEED_TERM_GRACE_MS)
    },runMs)
  })
}
// seed-budget:end
async function api(path,data,method=data===undefined?'GET':'POST') {
  const r=await context.request.fetch(`${origin}/api/v1/${path}`,{method,data,headers:{Origin:origin}})
  assert.ok(r.ok(),`固定 API 状态 ${r.status()}`)
  return r.status()===204?null:r.json()
}
async function eventually(read,predicate){let value;await expect.poll(async()=>{value=await read();return predicate(value)},{timeout:8000,intervals:[100,200,400]}).toBe(true);return value}
// 服务端十进制等价表示（4 与 4.00）视为同一值；只做字符串规范化，不转浮点。
function decimalText(value){
  assert.equal(typeof value,'string','金额必须是十进制字符串')
  const match=/^(-?)(\d+)(?:\.(\d+))?$/.exec(value)
  assert.ok(match,'金额必须是十进制字符串')
  const fraction=(match[3]??'').replace(/0+$/,'')
  const integer=match[2].replace(/^0+(?=\d)/,'')
  return `${match[1]==='-'&&(integer!=='0'||fraction!=='')?'-':''}${integer}${fraction?`.${fraction}`:''}`
}
function assertDecimal(actual,expected,label){assert.equal(decimalText(actual),decimalText(expected),label)}

async function login(account){
  await page.goto(origin)
  await expect(page.locator('#login-account')).toBeVisible()
  await page.locator('#login-account').fill(account)
  await page.locator('#login-secret').fill(secret)
  await page.getByRole('button',{name:'登录',exact:true}).click()
  await expect(page.getByRole('button',{name:'渠道与分组',exact:true})).toBeVisible()
}
async function enqueue(){
  await page.getByRole('button',{name:'入队',exact:true}).click()
  const reply=page.waitForResponse(r=>r.url().endsWith('/enqueue')&&r.request().method()==='POST')
  await page.getByRole('button',{name:'确认入队',exact:true}).click()
  const response=await reply;assert.equal(response.status(),202)
  const body=await response.json()
  await expect(page.getByRole('region',{name:/规则执行/})).toBeVisible()
  await expect(page.locator('#execution-title')).toBeFocused()
  return body.execution
}
try {
  browser=await chromium.launch();context=await browser.newContext({viewport:{width:1280,height:900}});page=await context.newPage();page.setDefaultTimeout(5000)
  let dialogs=0;let jsErrors=0;let externalRequests=0;const origins=new Set()
  await context.route('**/*',route=>{if(new URL(route.request().url()).origin!==origin){externalRequests++;return route.abort()}return route.continue()})
  page.on('dialog',async d=>{dialogs++;await d.dismiss()});page.on('pageerror',()=>jsErrors++)
  page.on('request',r=>{const u=new URL(r.url());if(u.pathname.startsWith('/api/'))origins.add(u.origin)})
  stage='同源正式登录';await login('m2_admin')
  const cookies=await context.cookies();assert.ok(cookies.some(c=>c.httpOnly&&c.sameSite==='Strict'&&c.name==='api_manger_local_session'))
  const noSession=await browser.newContext();assert.equal((await noSession.request.get(`${origin}/api/v1/catalog/sites`,{headers:{Authorization:'Bearer invalid-static-token'}})).status(),401);await noSession.close()
  for(const path of ['/api/v1/missing','/.env','/src/main.ts','/assets/config.env'])assert.equal((await context.request.get(origin+path)).status(),404)
  proved('同源登录、HttpOnly Cookie、无会话/Bearer 拒绝及静态路径边界')
  stage='目录折算与焦点'
  await page.keyboard.press('Tab')
  const nav=page.getByRole('button',{name:'渠道与分组',exact:true})
  for(let n=0;n<18;n++){if(await nav.evaluate(el=>el===document.activeElement))break;await page.keyboard.press('Tab')}
  await expect(nav).toBeFocused();assert.ok(await nav.evaluate(el=>{const s=getComputedStyle(el);return el.matches(':focus-visible')&&(parseFloat(s.outlineWidth)>0||s.boxShadow!=='none')}));await page.keyboard.press('Enter')
  await page.getByRole('tab',{name:'模型',exact:true}).click()
  await expect(page.getByRole('row').filter({hasText:'首模型通过'})).toContainText('0.2×')
  const lines=(await api('catalog/lines')).items;const passLine=lines.find(l=>l.model_key==='simulation/pass')
  const eligibility=await api(`catalog/lines/${passLine.id}/eligibility?max_multiplier=0.25`)
  assert.equal(eligibility.eligible,true);assert.equal(eligibility.quote.effective_multiplier,'0.2');proved('键盘焦点、目录 2× 按 1/10 折算 0.20× 且资格一致')
  stage='设置可逆实例操作'
  await page.getByRole('button',{name:'设置',exact:true}).click()
  await expect(page.getByRole('heading',{name:'安装设置',exact:true})).toBeVisible()
  const setupBefore=await api('access/setup');const fixtureInstance=setupBefore.instances.find(i=>i.display_name==='隔离模拟实例')
  assert.ok(fixtureInstance&&fixtureInstance.enabled)
  await page.getByRole('button',{name:`停用实例 ID ${fixtureInstance.id}`,exact:true}).click()
  const setupDialog=page.getByRole('dialog',{name:'停用这个实例？',exact:true});await expect(setupDialog).toBeVisible()
  const disableReply=page.waitForResponse(r=>r.url().endsWith('/setup/commands')&&r.request().method()==='POST')
  await setupDialog.getByRole('button',{name:'停用实例',exact:true}).click()
  const disabledResponse=await disableReply;assert.equal(disabledResponse.status(),200)
  const disabledReceipt=await disabledResponse.json();assert.equal(disabledReceipt.object_id,fixtureInstance.id);assert.equal(disabledReceipt.version,fixtureInstance.version+1)
  const disabled=(await api('access/setup')).instances.find(i=>i.id===fixtureInstance.id);assert.equal(disabled.enabled,false)
  const enableButton=page.getByRole('button',{name:`启用实例 ID ${fixtureInstance.id}`,exact:true});await expect(enableButton).toBeEnabled()
  const enableReply=page.waitForResponse(r=>r.url().endsWith('/setup/commands')&&r.request().method()==='POST');await enableButton.click()
  const enabledResponse=await enableReply;assert.equal(enabledResponse.status(),200)
  const enabledReceipt=await enabledResponse.json();assert.equal(enabledReceipt.object_id,fixtureInstance.id);assert.equal(enabledReceipt.version,fixtureInstance.version+2)
  const setupRestored=await api('access/setup');const restored=setupRestored.instances.find(i=>i.id===fixtureInstance.id);assert.equal(restored.enabled,true);assert.equal(restored.version,enabledReceipt.version);assert.deepEqual(setupRestored.grants,setupBefore.grants)
  await expect(page.getByRole('button',{name:`停用实例 ID ${fixtureInstance.id}`,exact:true})).toBeEnabled()
  proved('settings.reversible_instance_ui_readback')
  stage='财务精确目标只读'
  // 财务核对是“线上运营”区内的次级入口：先进入线上运营，再点次级项。
  await page.getByRole('button',{name:'线上运营',exact:true}).click()
  const financeTargetsReply=page.waitForResponse(r=>new URL(r.url()).pathname==='/api/v1/finance/targets')
  await page.getByRole('button',{name:'财务核对',exact:true}).click()
  const financeTargetsResponse=await financeTargetsReply;assert.equal(financeTargetsResponse.status(),200)
  const financeTargets=await financeTargetsResponse.json();assert.equal(financeTargets.items.length,1)
  assert.equal(financeTargets.items[0].selector,'m2-fixture');assert.equal(financeTargets.items[0].requested_model_label,'simulation/pass')
  await expect(page.getByTestId('finance-select-prompt')).toBeVisible()
  const financeDetailReply=page.waitForResponse(r=>new URL(r.url()).pathname==='/api/v1/finance/targets/m2-fixture')
  await page.getByTestId('target-list').getByRole('checkbox').click()
  const financeResponse=await financeDetailReply;assert.equal(financeResponse.status(),200);assert.equal(financeResponse.headers()['cache-control'],'no-store')
  const finance=await financeResponse.json();assert.equal(finance.target,'m2-fixture');assert.equal(finance.state,'NoRecords');assert.equal(finance.scope_complete,false);assert.equal(finance.report,null)
  await expect(page.getByTestId('finance-no-records')).toBeVisible()
  proved('finance.selected_exact_scope_no_records_not_zero')
  stage='流量精确目标未观测'
  const trafficTargetsReply=page.waitForResponse(r=>new URL(r.url()).pathname==='/api/v1/traffic/targets')
  await page.getByRole('button',{name:'流量历史',exact:true}).click()
  const trafficTargetsResponse=await trafficTargetsReply;assert.equal(trafficTargetsResponse.status(),200)
  const trafficTargets=await trafficTargetsResponse.json();assert.equal(trafficTargets.items.length,1)
  assert.equal(trafficTargets.items[0].target,'m2-fixture');assert.equal(trafficTargets.items[0].instance.id,String(fixtureInstance.id));assert.equal(trafficTargets.items[0].requested_model,'simulation/pass')
  await expect(page.locator('[data-state="no-selection"]')).toBeVisible()
  const historyReply=page.waitForResponse(r=>new URL(r.url()).pathname==='/api/v1/traffic/targets/m2-fixture/history')
  await page.locator('button[data-target="m2-fixture"]').click()
  const historyResponse=await historyReply;assert.equal(historyResponse.status(),200);assert.equal(historyResponse.headers()['cache-control'],'no-store')
  const history=await historyResponse.json();assert.equal(history.state,'NeverObserved');assert.deepEqual(history.items,[]);assert.equal(history.complete,false);assert.equal(history.suitability,'AggregateOnly')
  await expect(page.locator('[data-state="empty-history"]')).toContainText('这不是零流量，也不是健康证据')
  proved('traffic.selected_exact_scope_unobserved_not_healthy')
  stage='只读规则预览';await page.getByRole('button',{name:'渠道入库',exact:true}).click()
  const before=await api('intake/jobs');const beforeRules=await api('intake/rules')
  const previewReply=page.waitForResponse(r=>r.url().includes('/preview'))
  await page.getByRole('button',{name:'预览',exact:true}).click()
  const preview=await (await previewReply).json();assert.equal(preview.eligible_models,2);assert.equal(preview.blocked_models,1)
  await expect(page.getByRole('dialog')).toContainText('multiplier_exceeded')
  assert.equal((await api('intake/jobs')).total,before.total);assert.deepEqual(await api('intake/rules'),beforeRules)
  await page.getByRole('dialog').getByRole('button',{name:'关闭',exact:true}).click();proved('预览匹配 2/排除 1、任务与规则配置无变化')
  stage='202 到规则执行终态';const execution=await enqueue()
  await eventually(()=>api(`intake/executions/${execution.id}`),x=>x.status==='completed')
  const jobs=await eventually(()=>api('intake/jobs'),x=>x.items.length===2&&x.items.every(j=>['failed','passed_pending_confirmation'].includes(j.status)))
  const passed=jobs.items.find(j=>j.candidate.model_key==='simulation/pass');const failed=jobs.items.find(j=>j.candidate.model_key==='simulation/fail')
  assert.equal(passed.candidate.group_id,failed.candidate.group_id);assert.equal(passed.status,'passed_pending_confirmation');assert.equal(passed.completed_rounds,3);assert.equal(failed.status,'failed');assert.equal(failed.completed_rounds,2)
  assert.ok(jobs.items.every(j=>j.simulated&&j.evidence.every(e=>e.simulated)))
  await expect(page.getByRole('region',{name:/规则执行/})).toContainText('范围已遍历')
  await page.getByRole('button',{name:'刷新',exact:true}).click()
  await page.getByRole('button',{name:/展开.*simulation\/pass.*逐轮结果/}).click();await expect(page.getByText('第 3 轮',{exact:true})).toBeVisible()
  await expect(page.getByText(/未绑定、未同步到任何下游实例/)).toBeVisible()
  await page.getByRole('button',{name:/展开.*simulation\/fail.*逐轮结果/}).click();await expect(page.getByText('simulation_expected_failure',{exact:true}).first()).toBeVisible()
  proved('真实 202、规则执行区域焦点与终态、同组通过第三轮/失败第二轮，只有通过者待确认')
  let homeFinanceGets=0
  const watchHomeFinance=r=>{const u=new URL(r.url());if(r.method()==='GET'&&u.origin===origin&&u.pathname.startsWith('/api/v1/finance/'))homeFinanceGets++}
  page.on('request',watchHomeFinance)
  stage='运营首页页面/打开菜单页';await page.getByRole('button',{name:'首页',exact:true}).click()
  await expect(page.getByTestId('operations-home')).toBeVisible()
  // 首页默认自动读取首个精确范围，范围列表收起为一行摘要；不再有常驻选择列表或“请选择范围”提示。
  stage='运营首页页面/默认精确范围与收起摘要';const scopeList=page.getByTestId('ops-scope')
  const scopeSummary=scopeList.getByTestId('ops-scope-summary');await expect(scopeSummary).toBeVisible()
  await expect(scopeSummary).toHaveAttribute('aria-expanded','false')
  await expect(scopeList.locator('ul[aria-label="可选范围"]')).toHaveCount(0)
  await expect(page.getByTestId('ops-pending')).toBeVisible()
  stage='运营首页页面/显式切换到精确范围'
  const isHomeGet=r=>{const u=new URL(r.url());const q=u.searchParams;return r.request().method()==='GET'&&u.origin===origin&&u.pathname==='/api/v1/operations/home'&&[...q.keys()].length===2&&q.getAll('category_key').length===1&&q.get('category_key')==='codex'&&q.getAll('model_key').length===1&&q.get('model_key')==='simulation/pass'}
  const passChoice=scopeList.locator('button[data-category="codex"][data-model="simulation/pass"]')
  await scopeSummary.click();await expect(passChoice).toBeVisible()
  const homeReply=page.waitForResponse(isHomeGet)
  await passChoice.click()
  const homeResponse=await homeReply
  // 显式切换后列表重新收起，摘要显示当前精确范围。
  await expect(scopeSummary).toContainText('simulation/pass');await expect(scopeSummary).toHaveAttribute('aria-expanded','false')
  stage='运营首页页面/同源 GET 响应契约'
  assert.equal(homeResponse.status(),200);assert.equal(homeResponse.headers()['cache-control'],'no-store')
  const home=await homeResponse.json();assert.equal(home.schema_version,'operations.home.v1')
  assert.equal(home.recent_listing.state,'unavailable');assert.equal(home.recent_listing.reason,'verified_first_publication_source_missing');assert.equal(home.recent_listing.historic_coverage,'unknown')
  assert.equal(home.saved_site_groups.minimum_comparable.line_id,passLine.id);assert.equal(home.saved_site_groups.minimum_comparable.effective_multiplier,'0.2')
  assert.ok(home.pending_approvals.items.some(j=>j.job_id===passed.id))
  proved('operations_home.page_get_exact_scope_http_contract')
  stage='运营首页页面/DOM 三项独立事实'
  const pendingPanel=page.getByTestId('ops-pending');await expect(pendingPanel).toBeVisible()
  const pendingJob=pendingPanel.locator(`button[data-job-id="${passed.id}"]`);await expect(pendingJob).toBeVisible()
  await expect(pendingJob).toContainText('试测通过待审')
  const pricePanel=page.getByTestId('ops-price')
  const groupQuote=home.saved_site_groups.group_quotes.items.find(item=>item.minimum_comparable?.line_id===passLine.id)
  assert.ok(groupQuote);assert.equal(groupQuote.minimum_comparable.effective_multiplier,'0.2')
  const priceCard=pricePanel.locator('article').filter({hasText:`${groupQuote.site_name} · ${groupQuote.group_name}`})
  await expect(priceCard.getByText('0.2×',{exact:true})).toBeVisible()
  await expect(priceCard.getByText('最低可比倍率',{exact:true})).toBeVisible()
  const recentPanel=page.getByTestId('ops-recent');await expect(recentPanel.locator('[data-state=unavailable]')).toBeVisible()
  await expect(recentPanel).toContainText('服务端还没有可验证的来源，历史覆盖未知');await expect(recentPanel).toContainText('原因 verified_first_publication_source_missing')
  await expect(recentPanel.getByTestId('ops-recent-items')).toHaveCount(0);await expect(recentPanel.getByTestId('ops-recent-classification')).toHaveCount(0)
  proved('operations_home.dom_synthetic_pending_catalog_quote_real_listing_unverified')
  stage='运营首页页面/无内嵌财务读取'
  const homePage=page.getByTestId('operations-home')
  await expect(homePage.getByTestId('ops-finance')).toHaveCount(0)
  await expect(homePage.getByRole('checkbox')).toHaveCount(0)
  assert.equal(homeFinanceGets,0);page.off('request',watchHomeFinance)
  proved('operations_home.no_finance_target_prefetch')
  // 原独立财务页面的 m2-fixture 空记录读取已通过；此处才写入独立账本实例的合成账单证据。
  // 财务种子独立预算：单次执行、不重试；外部运行预算不足 22 秒时固定失败且不启动，也不放宽 55 秒硬限。
  stage='运营首页页面/财务种子/预算'
  const financeSeedMs=seedRunBudget(performance.now())
  if(financeSeedMs===0)throw new Error('finance_seed_budget')
  stage='运营首页页面/财务种子/执行'
  const financeSeedKind=await runSeedOnce('finance-loss-seed',financeSeedMs)
  if(financeSeedKind!=='ok'){
    stage=`运营首页页面/财务种子/${{exit:'非零退出',timeout:'超时已回收',spawn:'启动失败',unreaped:'超时未回收',budget:'预算无效'}[financeSeedKind]}`
    throw new Error('finance_seed_failed')
  }
  stage='独立财务核对/财务目标读取'
  let lossDetailGets=0
  page.on('request',r=>{if(new URL(r.url()).pathname==='/api/v1/finance/targets/m2-reconciled-loss')lossDetailGets++})
  const isFinanceTargets=r=>{const u=new URL(r.url());const q=u.searchParams;return r.request().method()==='GET'&&u.origin===origin&&u.pathname==='/api/v1/finance/targets'&&[...q.keys()].length===1&&q.getAll('limit').length===1&&q.get('limit')==='20'}
  await homePage.getByTestId('ops-open-finance').click()
  const financeBlock=page.getByTestId('finance-overview');await expect(financeBlock).toBeVisible()
  await financeBlock.getByRole('button',{name:'清除选择',exact:true}).click()
  await expect(financeBlock.getByTestId('finance-select-prompt')).toBeVisible()
  const opsTargetsReply=page.waitForResponse(isFinanceTargets)
  await financeBlock.getByTestId('finance-targets').getByRole('button',{name:'刷新',exact:true}).click()
  const opsTargetsResponse=await opsTargetsReply
  stage='独立财务核对/财务目标 GET 契约'
  assert.equal(opsTargetsResponse.status(),200);assert.equal(opsTargetsResponse.headers()['cache-control'],'no-store')
  const opsTargets=await opsTargetsResponse.json()
  assert.deepEqual(opsTargets.items.map(i=>i.selector),['m2-fixture','m2-reconciled-loss'])
  const lossChoice=opsTargets.items[1]
  assert.equal(lossChoice.instance_label,'隔离模拟实例');assert.equal(lossChoice.group_label,'no-downstream');assert.equal(lossChoice.requested_model_label,'simulation/pass')
  assert.equal(lossChoice.purpose,'chat');assert.equal(lossChoice.billing_unit,'million_tokens');assert.equal(lossChoice.currency,'CNY')
  assert.deepEqual(lossChoice.comparison_window,{start:100,end:200})
  await expect(financeBlock.getByTestId('finance-select-prompt')).toBeVisible();assert.equal(lossDetailGets,0)
  const lossChoiceRow=financeBlock.getByTestId('target-list').locator('li').filter({hasText:'m2-reconciled-loss'})
  await expect(lossChoiceRow).toHaveCount(1)
  for(const text of ['no-downstream','用途 chat','百万 Token','CNY','m2-reconciled-loss'])await expect(lossChoiceRow).toContainText(text)
  proved('operations_home.finance_targets_exact_loss_scope_without_detail_prefetch')
  stage='运营首页页面/财务账本目标详情'
  const isLossDetail=r=>{const u=new URL(r.url());return r.request().method()==='GET'&&u.origin===origin&&u.pathname==='/api/v1/finance/targets/m2-reconciled-loss'&&u.search===''}
  const lossReply=page.waitForResponse(isLossDetail)
  await lossChoiceRow.getByRole('checkbox').click()
  const lossResponse=await lossReply
  assert.equal(lossDetailGets,1)
  stage='运营首页页面/财务账本详情契约'
  assert.equal(lossResponse.status(),200);assert.equal(lossResponse.headers()['cache-control'],'no-store')
  const loss=await lossResponse.json()
  assert.equal(loss.target,'m2-reconciled-loss');assert.equal(loss.provenance,'synthetic')
  assert.equal(loss.scope_complete,true);assert.equal(loss.state,'Complete')
  assert.deepEqual(loss.basis.scope,{instance_id:'m2-loss-ledger',binding_generation:1,channel_id:'m2-loss-channel',group_id:'no-downstream',model:'simulation/pass',purpose:'chat',unit:'million_tokens',window:{start:100,end:200}})
  assert.equal(loss.basis.upstream_model,'simulation/pass');assert.equal(loss.basis.currency,'CNY')
  const lossReport=loss.report;assert.ok(lossReport)
  assert.equal(lossReport.provenance,'synthetic');assert.equal(lossReport.currency,'CNY');assert.deepEqual(lossReport.window,{start:100,end:200})
  assert.equal(lossReport.request_count,1);assert.equal(lossReport.attempt_count,2)
  assertDecimal(lossReport.revenue.total,'3');assertDecimal(lossReport.actual_cost.total,'4');assertDecimal(lossReport.reconciled_cost.total,'4')
  assertDecimal(lossReport.gross_profit,'-1')
  assert.equal(lossReport.multiplier.state,'Complete');assert.equal(lossReport.multiplier.currency,'CNY')
  assertDecimal(lossReport.multiplier.value,'4');assertDecimal(lossReport.multiplier.numerator,'4');assertDecimal(lossReport.multiplier.denominator,'1')
  assert.equal(lossReport.multiplier.included_requests,1);assert.equal(lossReport.multiplier.eligible_requests,1)
  assert.equal(lossReport.requests.length,1)
  const lossRequest=lossReport.requests[0]
  assert.equal(lossRequest.attempts,2);assert.equal(lossRequest.expected_attempts,2)
  assert.equal(lossRequest.coverage,'complete');assertDecimal(lossRequest.coverage_ratio,'1')
  assertDecimal(lossRequest.actual_components.cache_read,'1');assertDecimal(lossRequest.actual_components.cache_write,'0.5')
  assertDecimal(lossRequest.revenue,'3');assertDecimal(lossRequest.actual_cost,'4');assertDecimal(lossRequest.reconciled_cost,'4')
  assertDecimal(lossRequest.reference_cost,'1');assertDecimal(lossRequest.gross_profit,'-1')
  assert.deepEqual(lossRequest.bill_evidence.map(e=>e.record_id).sort(),['m2-loss-bill-failed','m2-loss-bill-success'])
  // 账单来自上游结算侧，尝试/请求/覆盖来自下游采集侧；两侧共用同一来源、实例与绑定代数。
  assert.ok(lossRequest.bill_evidence.every(e=>e.source==='m2-loss-fixture'&&e.instance_id==='m2-loss-ledger'&&e.binding_generation===1&&e.side==='upstream'))
  assert.ok(lossRequest.evidence.side==='downstream'&&lossRequest.evidence.source==='m2-loss-fixture'&&lossRequest.evidence.instance_id==='m2-loss-ledger'&&lossRequest.evidence.binding_generation===1)
  assert.ok(loss.evidence.every(e=>e.source==='m2-loss-fixture'&&e.instance_id==='m2-loss-ledger'&&e.binding_generation===1))
  const lossEvidenceByKey=new Map(loss.evidence.map(e=>[e.record_id,e]))
  for(const id of ['m2-loss-bill-failed','m2-loss-bill-success']){
    const entry=lossEvidenceByKey.get(id);assert.ok(entry,`证据必须包含账单键 ${id}`);assert.equal(entry.side,'upstream',`账单 ${id} 必须来自上游结算侧`)
  }
  for(const id of ['m2-loss-attempt-failed','m2-loss-attempt-success']){
    const entry=lossEvidenceByKey.get(id);assert.ok(entry,`证据必须包含尝试键 ${id}`);assert.equal(entry.side,'downstream',`尝试 ${id} 必须来自下游采集侧`)
  }
  assert.equal(lossReport.multiplier.real_coverage,null);assert.equal(lossReport.multiplier.provenance,'synthetic')
  assert.ok(loss.suggestions.some(s=>s.kind==='ReviewLoss'&&s.requires_human_review===true&&s.reason==='confirmed_cost_exceeds_final_revenue'))
  proved('operations_home.finance_detail_exact_loss_contract')
  stage='运营首页页面/财务完整封窗 DOM'
  const lossDetail=financeBlock.getByTestId('finance-detail');await expect(lossDetail).toBeVisible()
  await expect(lossDetail).toContainText('m2-reconciled-loss');await expect(lossDetail).toContainText('完整封窗')
  await expect(lossDetail).toContainText('证据完整（服务端封窗）');await expect(lossDetail).toContainText('合成数据')
  await expect(lossDetail.getByTestId('finance-partial')).toHaveCount(0);await expect(lossDetail).toContainText('m2-loss-ledger · m2-loss-channel · no-downstream')
  const lossTotals=lossDetail.getByTestId('finance-totals')
  const totalRow=label=>lossTotals.locator('div').filter({has:page.locator('dt',{hasText:label})})
  await expect(totalRow('收入（最终请求金额）')).toContainText(/完整总额 3(\.0+)?/)
  await expect(totalRow('实际成本')).toContainText(/完整总额 4(\.0+)?/)
  await expect(totalRow('已对账成本')).toContainText(/完整总额 4(\.0+)?/)
  await expect(totalRow('已对账成本')).not.toContainText('完整总额未知')
  const marginCard=lossDetail.locator('div').filter({has:page.locator('dt',{hasText:/^毛利$/})})
  await expect(marginCard).toContainText(/-1(\.0+)?/);await expect(marginCard).not.toContainText('未知（未封窗或证据不完整）')
  const multiplierPanel=lossDetail.getByTestId('finance-multiplier')
  await expect(multiplierPanel).toContainText('基准成本倍率（实际成本 / 基准成本）')
  await expect(multiplierPanel).toContainText(/4(\.0+)?\s*×\s*CNY/);await expect(multiplierPanel).toContainText(/4(\.0+)? \/ 1(\.0+)?/)
  // 合成样本没有真实覆盖：真实覆盖必须是“未知”口径，不能写成观测覆盖。
  const realCoverageCell=multiplierPanel.locator('div').filter({has:page.locator('dt',{hasText:'覆盖 / 真实覆盖'})})
  await expect(realCoverageCell).toHaveCount(1);await expect(realCoverageCell).toContainText(/1(\.0+)? \/ 合成数据无真实覆盖/)
  await expect(multiplierPanel).not.toContainText('0.2')
  const lossSuggestions=lossDetail.getByTestId('finance-suggestions')
  await expect(lossSuggestions).toContainText('确认亏损');await expect(lossSuggestions).toContainText('需人工复核')
  proved('operations_home.finance_sealed_loss_dom_separate_from_catalog_quote')
  stage='运营首页页面/财务账单证据'
  const requestsSection=lossDetail.locator('section[aria-labelledby="finance-requests-m2-reconciled-loss"]')
  await requestsSection.getByRole('button',{name:'展开',exact:true}).click()
  await expect(requestsSection.getByTestId('finance-request-row')).toHaveCount(1)
  for(const text of ['尝试覆盖完整','缓存读','缓存写','2 条'])await expect(requestsSection).toContainText(text)
  const evidenceSection=lossDetail.locator('section[aria-labelledby="finance-evidence-m2-reconciled-loss"]')
  await evidenceSection.getByRole('button',{name:'展开',exact:true}).click()
  // 每条证据按自身记录键唯一命中一行，再核对该行的来源侧、来源、实例与代数。
  const evidenceLine=id=>evidenceSection.getByRole('listitem').filter({hasText:id})
  for(const id of ['m2-loss-bill-failed','m2-loss-bill-success']){
    const line=evidenceLine(id);await expect(line).toHaveCount(1);await expect(line).toContainText(`upstream · m2-loss-fixture · m2-loss-ledger · g1 · ${id}`)
  }
  for(const id of ['m2-loss-attempt-failed','m2-loss-attempt-success']){
    const line=evidenceLine(id);await expect(line).toHaveCount(1);await expect(line).toContainText(`downstream · m2-loss-fixture · m2-loss-ledger · g1 · ${id}`)
  }
  assert.ok((await evidenceSection.locator('li').count())>=4)
  proved('operations_home.finance_bill_evidence_source_and_ids_visible')
  stage='运营首页页面/试测通过不冒充线上健康'
  await expect(lossDetail).toContainText('（合成样本，非生产损益）')
  await page.getByRole('button',{name:'首页',exact:true}).click()
  await expect(pendingJob).toBeVisible()
  await expect(priceCard.getByText('0.2×',{exact:true})).toBeVisible()
  proved('operations_home.trial_pass_coexists_with_synthetic_loss_not_online_health')
  stage='运营首页页面/前往渠道入库'
  await homePage.getByTestId('ops-open-intake').click()
  await expect(page.getByRole('heading',{level:1,name:'渠道入库',exact:true})).toBeVisible();await expect(page.getByTestId('job-approval')).toBeVisible()
  proved('operations_home.page_navigates_back_to_intake_trial_flow')
  stage='失败任务不可审批'
  const failedPanel=page.getByTestId('job-approval');await failedPanel.getByRole('button',{name:'查看审批记录',exact:true}).click();await expect(failedPanel.getByRole('button',{name:'刷新审批记录',exact:true})).toBeVisible()
  const failedApproval=await api(`intake/jobs/${failed.id}/approval`);const rejectionCounts=approvalProof()
  await expect(page.getByTestId('job-approval').getByRole('button',{name:'批准（模拟）',exact:true})).toHaveCount(0)
  await deniedWrite(`intake/jobs/${failed.id}/approval`,{expected_version:0,decision:'approve'},409)
  assert.deepEqual(await api(`intake/jobs/${failed.id}/approval`),failedApproval);assert.deepEqual(approvalProof(),rejectionCounts)
  proved('approval.failed_job_409_no_side_effect')
  stage='管理员显式批准同一任务版本'
  await page.getByRole('button',{name:/展开.*simulation\/pass.*逐轮结果/}).click()
  const panel=page.getByTestId('job-approval');await panel.getByRole('button',{name:'查看审批记录',exact:true}).click()
  const initialApproval=await api(`intake/jobs/${passed.id}/approval`);assert.equal(initialApproval.version,0);assert.equal(initialApproval.decision,null)
  await panel.getByRole('button',{name:'批准（模拟）',exact:true}).click()
  const confirmation=page.getByRole('dialog',{name:'确认批准（模拟）',exact:true});await expect(confirmation).toContainText(passed.id);await expect(confirmation).toContainText('m2-fixture');await expect(confirmation).toContainText('no-downstream')
  assert.deepEqual(approvalProof(),{tasks:0,versions:0,intents:0});assert.deepEqual(await api(`intake/jobs/${passed.id}/approval`),initialApproval)
  await expect(confirmation).toContainText('v0')
  // 暂停只为稳定观察接受回执；恢复后以只读轮询核对模拟 Worker，写入不自动重试。
  process.kill(workerPid,'SIGSTOP')
  const approvalReply=page.waitForResponse(r=>r.url().endsWith(`/jobs/${passed.id}/approval`)&&r.request().method()==='POST')
  await confirmation.getByRole('button',{name:'确认批准',exact:true}).click()
  const acceptedResponse=await approvalReply;assert.equal(acceptedResponse.status(),200)
  assert.deepEqual(acceptedResponse.request().postDataJSON(),{expected_version:0,decision:'approve'})
  const accepted=await acceptedResponse.json();assert.equal(accepted.job_id,passed.id);assert.equal(accepted.version,1);assert.equal(accepted.decision,'approve');assert.equal(accepted.task.status,'queued');assert.equal(accepted.task.approval_version,1);assert.equal(accepted.simulated,true)
  await expect(panel).toContainText('本次提交已确认：批准 · 审批版本 v1')
  assert.deepEqual(await api(`intake/jobs/${passed.id}/approval`),accepted)
  const counts=approvalProof();assert.deepEqual(counts,{tasks:1,versions:1,intents:0})
  const replay=await api(`intake/jobs/${passed.id}/approval`,{expected_version:0,decision:'approve'})
  assert.deepEqual(replay,accepted);assert.deepEqual(approvalProof(),counts)
  proved('approval.accepted_same_job_version_explicit_confirm_replay_single_task')
  process.kill(workerPid,'SIGCONT')
  const bound=await eventually(()=>api(`intake/jobs/${passed.id}/approval`),x=>x.task?.status==='succeeded')
  assert.equal(bound.job_id,passed.id);assert.equal(bound.version,1);assert.equal(bound.decision,'approve');assert.equal(bound.task.result.simulated,true)
  const approveAudits=bound.audit.filter(a=>a.event==='approve');assert.equal(approveAudits.length,1);assert.equal(approveAudits[0].details.actor_id,setupBefore.users.find(u=>u.login==='m2_admin').id);assert.equal(approveAudits[0].approval_version,1);assert.equal(approveAudits[0].instance_id,fixtureInstance.id)
  const committed=bound.binding_audit.find(a=>a.state==='confirmed');assert.ok(committed&&committed.simulated);assert.equal(committed.approval_version,1);assert.equal(committed.rule_version,passed.rule_version);assert.equal(committed.plan_version,passed.plan.version);assert.equal(committed.instance,'m2-fixture');assert.equal(committed.group,'no-downstream');assert.equal(committed.model,'simulation/pass')
  assert.deepEqual(approvalProof(),{tasks:1,versions:1,intents:1})
  await panel.getByRole('button',{name:'刷新当前审批状态',exact:true}).click();await expect(panel).toContainText('模拟写入完成')
  await panel.locator('summary').click();await expect(panel).toContainText('绑定审计 · confirmed')
  proved('approval.current_decision_simulated_worker_task_and_audit_only')
  stage='390px 手动入队';await page.setViewportSize({width:390,height:844})
  stage='390px 手动入队/返回目录';await page.getByRole('button',{name:'渠道与分组',exact:true}).click()
  // 当前目录是模型优先：先打开该模型的线路比较，手动入口在模型线路行里。
  stage='390px 手动入队/打开模型线路';await page.getByRole('button',{name:'打开 首模型通过 的线路比较',exact:true}).click()
  stage='390px 手动入队/定位手动入口';await page.getByRole('button',{name:'把 首模型通过 手动加入试测',exact:true}).click()
  const manual=page.getByRole('dialog',{name:'手动加入试测',exact:true})
  stage='390px 手动入队/等待资格文本';await expect(manual).toContainText('当前折算倍率 0.2×')
  stage='390px 手动入队/填写方案键';await manual.getByLabel('方案键',{exact:true}).fill('m2_manual_ci')
  const manualReply=page.waitForResponse(r=>r.url().endsWith('/jobs/manual')&&r.request().method()==='POST')
  stage='390px 手动入队/提交手动入队';await manual.getByRole('button',{name:'加入试测',exact:true}).click()
  stage='390px 手动入队/等待回执';const manualResponse=await manualReply
  stage='390px 手动入队/解析回执';const manualResult=await manualResponse.json()
  stage='390px 手动入队/回执条目数';assert.equal(manualResult.items.length,1)
  stage='390px 手动入队/回执排除数';assert.equal(manualResult.excluded.length,0)
  stage='390px 手动入队/成功文案';await expect(manual).toContainText('已为该模型创建独立任务')
  stage='390px 手动入队/对话框边界';const box=await manual.boundingBox();assert.ok(box&&box.x>=0&&box.x+box.width<=391)
  stage='390px 手动入队/页面横向滚动';assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth),'整页不得横向滚动')
  stage='390px 手动入队/任务终态';const manualJob=await eventually(()=>api(`intake/jobs/${manualResult.items[0].job.id}`),x=>x.status==='passed_pending_confirmation')
  stage='390px 手动入队/任务轮次';assert.equal(manualJob.completed_rounds,3)
  stage='390px 手动入队/任务来源';assert.equal(manualJob.source,'manual')
  stage='390px 手动入队/关闭对话框';await page.keyboard.press('Escape');proved('390px 无整页横滚，手动独立试测第三轮仅待确认')
  stage='手工任务不可审批'
  const manualCounts=approvalProof();await deniedWrite(`intake/jobs/${manualJob.id}/approval`,{expected_version:0,decision:'approve'},409)
  assert.deepEqual(await api(`intake/jobs/${manualJob.id}`),manualJob);assert.deepEqual(approvalProof(),manualCounts)
  proved('approval.manual_job_409_no_side_effect')
  stage='授权变化后 Worker 复核';process.kill(workerPid,'SIGSTOP')
  await page.getByRole('button',{name:'渠道入库',exact:true}).click();await page.getByRole('tab',{name:'规则与预览',exact:true}).click()
  const intercepted=await enqueue();seed('expire');process.kill(workerPid,'SIGCONT')
  await eventually(()=>api(`intake/executions/${intercepted.id}`),x=>x.status==='completed')
  const items=await api(`intake/executions/${intercepted.id}/items`);assert.equal(items.items.length,3);assert.ok(items.items.every(x=>x.outcome==='excluded'&&x.reasons.includes('site_unauthorized')))
  const expiredJobs=await api('intake/jobs');assert.equal(expiredJobs.items.length,3)
  assert.equal(expiredJobs.items.filter(j=>j.status==='passed_pending_confirmation').length,2)
  // 审批头独立于试测终态；旧已批准任务与手工任务仍待确认，不据此推断未审批。
  assert.deepEqual(await api(`intake/jobs/${passed.id}/approval`),bound);assert.deepEqual(approvalProof(),{tasks:1,versions:1,intents:1})
  proved('授权变化后逐模型排除，资格外任务没有晋级')
  stage='退出保护';await page.getByRole('button',{name:'退出登录',exact:true}).click();await expect(page.locator('#login-account')).toBeVisible();await expect(page.getByRole('button',{name:'渠道入库',exact:true})).toHaveCount(0)
  assert.equal((await context.request.get(`${origin}/api/v1/catalog/sites`)).status(),401);proved('退出后管理页面卸载且业务 API 拒绝')
  stage='读角色实际拒绝';await login('m2_reader');await page.getByRole('button',{name:'渠道入库',exact:true}).click()
  await expect(page.getByRole('button',{name:'设置',exact:true})).toHaveCount(0)
  assert.equal((await context.request.get(`${origin}/api/v1/access/setup`,{headers:{Origin:origin}})).status(),403)
  await deniedWrite('access/setup/commands',{command:'update_instance',expected_version:restored.version,instance_id:fixtureInstance.id,enabled:false},403)
  const readerCounts=approvalProof();const readerApproval=await api(`intake/jobs/${passed.id}/approval`)
  await deniedWrite(`intake/jobs/${passed.id}/approval`,{expected_version:1,decision:'reject'},403)
  assert.deepEqual(await api(`intake/jobs/${passed.id}/approval`),readerApproval);assert.deepEqual(approvalProof(),readerCounts)
  proved('reader.settings_hidden_commands_and_approval_403_no_effect')
  const readBefore=await api('intake/jobs');const denied=page.waitForResponse(r=>r.url().includes('/preview'))
  await page.getByRole('button',{name:'预览',exact:true}).click();assert.equal((await denied).status(),403)
  await expect(page.getByRole('dialog')).toContainText('没有执行这个操作的权限');assert.equal((await api('intake/jobs')).total,readBefore.total)
  await page.keyboard.press('Escape');await page.getByRole('button',{name:'退出登录',exact:true}).click();proved('读角色真实预览操作 403 且没有任务副作用')
  stage='撤权页面实际拒绝';await login('m2_admin');assert.deepEqual((await api('access/setup')).instances.find(i=>i.id===fixtureInstance.id),restored);seed('revoke')
  await page.getByRole('button',{name:'渠道入库',exact:true}).click();await expect(page.locator('#login-account')).toBeVisible()
  assert.equal((await context.request.get(`${origin}/api/v1/intake/jobs`)).status(),401);proved('撤权后真实页面清空，业务 API 不可访问')
  assert.equal(dialogs,0);assert.equal(jsErrors,0);assert.equal(externalRequests,0);assert.deepEqual([...origins],[origin]);proved('无原生弹窗、无脚本错误、API 始终同源')
} catch {
  console.error(`隔离路径失败阶段：${stage}；已通过 ${evidence.length} 项，停止且不重跑`)
  process.exitCode=1
} finally {
  try{process.kill(workerPid,'SIGCONT')}catch{}
  // 只回收本脚本自己启动且仍在运行的财务种子子进程；不触碰其它进程。
  try{seedChild?.kill('SIGKILL')}catch{}
  await context?.close();await browser?.close()
}
