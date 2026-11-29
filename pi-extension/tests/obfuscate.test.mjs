import assert from 'node:assert/strict';
import obfuscate, { createObfuscator } from '../extensions/obfuscate.ts';

// 纯函数：识别与还原
const ob = createObfuscator();
const raw = [
  '手机 13812345678，身份证 11010519491231002X，假号 110105194912310021',
  'key=sk-abcdefghijklmnopqrstuvwx AKIAIOSFODNN7EXAMPLE',
  'password: "Hunter2Hunter2" 订单 202411110000000000',
].join('\n');
const { text, added } = ob.mask(raw);
assert.ok(!text.includes('13812345678'));
assert.ok(!text.includes('11010519491231002X'));
assert.ok(text.includes('110105194912310021'), '校验位错误的 18 位数字不应被当作身份证');
assert.ok(!text.includes('sk-abcdefghijklmnopqrstuvwx'));
assert.ok(!text.includes('AKIAIOSFODNN7EXAMPLE'));
assert.ok(!text.includes('Hunter2Hunter2'));
assert.ok(text.includes('202411110000000000'));
assert.equal(added.length, 5);
assert.equal(ob.unmask(text), raw);

// 服务器地址:端口 用户名/密码按字段混淆，保留结构供模型重组 ssh 等命令
const serverRaw = '连接 nas.example.com:22323 root/Test_Pass]123';
const serverMasked = ob.mask(serverRaw);
assert.equal(serverMasked.text, '连接 {{HOST_1}}:{{PORT_1}} {{USERNAME_1}}/{{PASSWORD_1}}');
assert.equal(serverMasked.added.length, 4);
assert.equal(ob.unmask(serverMasked.text), serverRaw);
assert.equal(
  ob.mask('备用 192.0.2.10:22 admin/Another&Pass9').text,
  '备用 {{HOST_2}}:{{PORT_2}} {{USERNAME_2}}/{{PASSWORD_2}}',
);
assert.equal(
  ob.mask('短密码 short.example.com:2200 ops/p1').text,
  '短密码 {{HOST_3}}:{{PORT_3}} {{USERNAME_3}}/{{PASSWORD_3}}',
  '凭据格式不应因密码较短而漏掉',
);
assert.equal(ob.mask('错误 example.com:70000 nobody/Invalid&Pass8').text, '错误 example.com:70000 nobody/Invalid&Pass8');
// 同值复用同一占位符，不重复登记
assert.equal(ob.mask('再次 13812345678').text, '再次 {{PHONE_1}}');
assert.equal(ob.mask('13812345678').added.length, 0);

// 扩展生命周期：input 混淆 → tool_call 还原 → tool_result 混淆 → 会话恢复
const events = new Map();
const entries = [];
obfuscate({
  on: (name, h) => events.set(name, h),
  registerCommand: () => {},
  appendEntry: (customType, data) => entries.push({ type: 'custom', customType, data }),
});
const ctx = { hasUI: false, sessionManager: { getEntries: () => entries } };
events.get('session_start')({}, ctx);

const r = events.get('input')({ text: '给 13900001111 发短信' }, ctx);
assert.deepEqual(r, { action: 'transform', text: '给 {{PHONE_1}} 发短信', images: undefined });
assert.equal(events.get('input')({ text: '你好' }, ctx).action, 'continue');

// 手动标记：去掉 ! 并混淆；普通感叹号、!!、含空格的不处理
assert.equal(events.get('input')({ text: '密码是 !Abc@123! 库名 !db1!' }, ctx).text, '密码是 {{MANUAL_1}} 库名 {{MANUAL_2}}');
assert.equal(events.get('input')({ text: '好! 不错! !!x!! !a b!' }, ctx).action, 'continue');
const tr0 = events.get('tool_result')({ toolName: 'read', content: [{ type: 'text', text: 'pwd Abc@123' }] }, ctx);
assert.equal(tr0.content[0].text, 'pwd {{MANUAL_1}}', '手动标记过的值在工具输出里也混淆');
assert.equal(createObfuscator().mask('!secret!').text, '!secret!', '工具输出不识别手动标记');

const input = { command: 'sms {{PHONE_1}}', nested: { list: ['{{PHONE_1}}', '{{PHONE_9}}'] } };
events.get('tool_call')({ toolName: 'bash', input }, ctx);
assert.equal(input.command, 'sms 13900001111');
assert.deepEqual(input.nested.list, ['13900001111', '{{PHONE_9}}'], '未知占位符保持原样');

const tr = events.get('tool_result')({
  toolName: 'read',
  content: [{ type: 'text', text: 'OPENAI_API_KEY=sk-zzzzzzzzzzzzzzzzzzzzzzzz\ntel 13900001111' }],
}, ctx);
assert.equal(tr.content[0].text, 'OPENAI_API_KEY={{SK_1}}\ntel {{PHONE_1}}');
assert.equal(events.get('tool_result')({ toolName: 'read', content: [{ type: 'text', text: 'ok' }] }, ctx), undefined);

// reload 后从会话条目恢复映射，编号继续递增
events.get('session_start')({}, ctx);
const input2 = { path: '{{SK_1}}' };
events.get('tool_call')({ toolName: 'x', input: input2 }, ctx);
assert.equal(input2.path, 'sk-zzzzzzzzzzzzzzzzzzzzzzzz');
assert.equal(events.get('input')({ text: '13700002222' }, ctx).text, '{{PHONE_2}}');

console.log('obfuscate OK');
