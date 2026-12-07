// 仅固定候选的一次隔离路径；不录 trace、截图、请求正文或密码。
import { chromium, expect } from '@playwright/test'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
const origin='http://127.0.0.1:8080'
const secret=process.env.M2_FIXTURE_PASSWORD
const workerPid=Number(process.env.M2_WORKER_PID)
assert.ok(secret && workerPid>0)
let stage='启动'
let browser,context,page
const evidence=[]
function proved(label){evidence.push(label);console.log(`通过：${label}`)}
function seed(mode){execFileSync('target/debug/m2-seed',[mode],{stdio:'ignore',timeout:5000})}
async function api(path,data,method=data===undefined?'GET':'POST') {
  const r=await context.request.fetch(`${origin}/api/v1/${path}`,{method,data,headers:{Origin:origin}})
  assert.ok(r.ok(),`固定 API 状态 ${r.status()}`)
  return r.status()===204?null:r.json()
}
async function eventually(read,predicate){let value;await expect.poll(async()=>{value=await read();return predicate(value)},{timeout:8000,intervals:[100,200,400]}).toBe(true);return value}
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
  let dialogs=0;let jsErrors=0;const origins=new Set()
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
  stage='390px 手动入队';await page.setViewportSize({width:390,height:844});await page.getByRole('button',{name:'渠道与分组',exact:true}).click()
  await page.getByRole('button',{name:'把 首模型通过 手动加入试测',exact:true}).click()
  const manual=page.getByRole('dialog',{name:'手动加入试测',exact:true});await expect(manual).toContainText('当前折算倍率 0.2×')
  await manual.getByLabel('方案键',{exact:true}).fill('m2_manual_ci')
  const manualReply=page.waitForResponse(r=>r.url().endsWith('/jobs/manual')&&r.request().method()==='POST');await manual.getByRole('button',{name:'加入试测',exact:true}).click()
  const manualResult=await (await manualReply).json();assert.equal(manualResult.items.length,1);assert.equal(manualResult.excluded.length,0)
  await expect(manual).toContainText('已为该模型创建独立任务')
  const box=await manual.boundingBox();assert.ok(box&&box.x>=0&&box.x+box.width<=391)
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth),'整页不得横向滚动')
  const manualJob=await eventually(()=>api(`intake/jobs/${manualResult.items[0].job.id}`),x=>x.status==='passed_pending_confirmation');assert.equal(manualJob.completed_rounds,3);assert.equal(manualJob.source,'manual')
  await page.keyboard.press('Escape');proved('390px 无整页横滚，手动独立试测第三轮仅待确认')
  stage='授权变化后 Worker 复核';process.kill(workerPid,'SIGSTOP')
  await page.getByRole('button',{name:'渠道入库',exact:true}).click();await page.getByRole('tab',{name:'规则与预览',exact:true}).click()
  const intercepted=await enqueue();seed('expire');process.kill(workerPid,'SIGCONT')
  await eventually(()=>api(`intake/executions/${intercepted.id}`),x=>x.status==='completed')
  const items=await api(`intake/executions/${intercepted.id}/items`);assert.equal(items.items.length,3);assert.ok(items.items.every(x=>x.outcome==='excluded'&&x.reasons.includes('site_unauthorized')))
  assert.equal((await api('intake/jobs')).items.filter(j=>j.status==='passed_pending_confirmation').length,2)
  proved('授权变化后逐模型排除，资格外任务没有晋级')
  stage='退出保护';await page.getByRole('button',{name:'退出登录',exact:true}).click();await expect(page.locator('#login-account')).toBeVisible();await expect(page.getByRole('button',{name:'渠道入库',exact:true})).toHaveCount(0)
  assert.equal((await context.request.get(`${origin}/api/v1/catalog/sites`)).status(),401);proved('退出后管理页面卸载且业务 API 拒绝')
  stage='读角色实际拒绝';await login('m2_reader');await page.getByRole('button',{name:'渠道入库',exact:true}).click()
  const readBefore=await api('intake/jobs');const denied=page.waitForResponse(r=>r.url().includes('/preview'))
  await page.getByRole('button',{name:'预览',exact:true}).click();assert.equal((await denied).status(),403)
  await expect(page.getByRole('dialog')).toContainText('没有执行这个操作的权限');assert.equal((await api('intake/jobs')).total,readBefore.total)
  await page.keyboard.press('Escape');await page.getByRole('button',{name:'退出登录',exact:true}).click();proved('读角色真实预览操作 403 且没有任务副作用')
  stage='撤权页面实际拒绝';await login('m2_admin');seed('revoke')
  await page.getByRole('button',{name:'渠道入库',exact:true}).click();await expect(page.locator('#login-account')).toBeVisible()
  assert.equal((await context.request.get(`${origin}/api/v1/intake/jobs`)).status(),401);proved('撤权后真实页面清空，业务 API 不可访问')
  assert.equal(dialogs,0);assert.equal(jsErrors,0);assert.deepEqual([...origins],[origin]);proved('无原生弹窗、无脚本错误、API 始终同源')
} catch {
  console.error(`隔离路径失败阶段：${stage}；已通过 ${evidence.length} 项，停止且不重跑`)
  process.exitCode=1
} finally {
  try{process.kill(workerPid,'SIGCONT')}catch{}
  await context?.close();await browser?.close()
}
